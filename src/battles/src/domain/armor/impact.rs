use super::{Tank, Vec3, clip_ray, triangle_distance};
use glam::Quat;
use std::collections::BTreeMap;
use wot_shared_kernel::{Device, MountedArmor, VehiclePerformance};

const TRIANGLES_PER_GROUP: usize = 32;

pub(crate) struct ImpactArmor {
    part_bounds: [Vec<[Vec3; 2]>; 3],
    crew_centers: [BTreeMap<Device, (Vec3, u32)>; 3],
    blast_samples: [Vec<Vec3>; 4],
}

impl ImpactArmor {
    pub(crate) fn prepare(profile: Option<&VehiclePerformance>) -> Self {
        let part_bounds = std::array::from_fn(|index| {
            let Some(mounted) = profile.and_then(|p| p.armor[index].as_ref()) else {
                return Vec::new();
            };
            mounted
                .mesh
                .triangles
                .chunks(TRIANGLES_PER_GROUP)
                .map(|triangles| {
                    triangles
                        .iter()
                        .flat_map(|triangle| triangle.vertices)
                        .fold(
                            [Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)],
                            |[min, max], point| [min.min(point), max.max(point)],
                        )
                })
                .collect()
        });
        let crew_centers = std::array::from_fn(|index| {
            let mut centers = BTreeMap::new();
            if let Some(armor) = profile.and_then(|p| p.armor[index].as_ref()) {
                for triangle in &armor.mesh.triangles {
                    if let Some(crew) = triangle
                        .plate
                        .device
                        .filter(|d| matches!(d.device, Device::Crew(_)))
                    {
                        let (sum, count) = centers.entry(crew.device).or_insert((Vec3::ZERO, 0));
                        *sum += triangle.vertices.into_iter().sum::<Vec3>() / 3.0 + armor.offset;
                        *count += 1;
                    }
                }
            }
            centers
        });
        let blast_samples = std::array::from_fn(|index| {
            let mut bounds = BTreeMap::new();
            if let Some(part) = profile.and_then(|p| p.armor[index].as_ref()) {
                for triangle in &part.mesh.triangles {
                    if let Some(module) = triangle.plate.device {
                        let entry = bounds.entry(module.device).or_insert([
                            Vec3::splat(f32::INFINITY),
                            Vec3::splat(f32::NEG_INFINITY),
                        ]);
                        for vertex in triangle.vertices {
                            entry[0] = entry[0].min(vertex);
                            entry[1] = entry[1].max(vertex);
                        }
                    }
                }
            }
            bounds
                .into_values()
                .map(|[min, max]| (min + max) * 0.5)
                .collect()
        });
        Self {
            part_bounds,
            crew_centers,
            blast_samples,
        }
    }

    pub(crate) fn blast_sample_points<'a>(
        &'a self,
        tank: &'a Tank,
        poses: super::ArmorPoses,
    ) -> impl Iterator<Item = Vec3> + 'a {
        self.blast_samples.iter().zip(poses.0).enumerate().flat_map(
            move |(index, (points, (position, rotation)))| {
                let engine_center = tank.performance.as_ref().and_then(|profile| {
                    let part = profile.armor[index].as_ref()?;
                    let [min, max] = super::engine_bounds(
                        part.mesh.bounds,
                        part.mesh.engine_compartment?,
                        &tank.parameters,
                    )?;
                    Some((min + max) * 0.5)
                });
                points
                    .iter()
                    .copied()
                    .chain(engine_center)
                    .map(move |point| position + rotation * point)
            },
        )
    }

    pub(crate) fn nearest_crew(&self, tank: &Tank, point: Vec3, turret_yaw: f32) -> Option<Device> {
        let turret_local = Quat::from_rotation_y(-turret_yaw) * (point - tank.turret_pivot());
        self.crew_centers
            .iter()
            .zip([point, point, turret_local])
            .flat_map(|(centers, point)| {
                centers.iter().map(move |(&device, &(sum, count))| {
                    (device, (sum / count as f32).distance_squared(point))
                })
            })
            .filter(|(device, _)| !tank.condition.disabled(*device))
            .min_by(|(a, da), (b, db)| da.total_cmp(db).then(a.cmp(b)))
            .map(|(device, _)| device)
    }
}

#[derive(Default)]
struct ContactPlates {
    structural: Option<(f32, f32)>,
    screen: Option<(f32, f32)>,
}

impl ContactPlates {
    fn trace(&mut self, armor: &MountedArmor, groups: &[[Vec3; 2]], point: Vec3, outward: Vec3) {
        let [min, max] = armor.mesh.bounds;
        let center = (min + max) * 0.5;
        let reach = center.distance(point) + min.distance(max);
        let origin = point + outward * reach;
        if clip_ray([min, max], origin, -outward).is_none() {
            return;
        }
        let candidates = groups
            .iter()
            .zip(armor.mesh.triangles.chunks(TRIANGLES_PER_GROUP))
            .filter(|(bounds, _)| clip_ray(**bounds, origin, -outward).is_some())
            .flat_map(|(_, triangles)| triangles);
        for triangle in candidates {
            let plate = triangle.plate;
            if plate.thickness_mm <= 0.0
                || plate.device.is_some_and(|device| {
                    !matches!(
                        device.device,
                        Device::TrackLeft | Device::TrackRight | Device::Wheel
                    )
                })
            {
                continue;
            }
            let [a, b, c] = triangle.vertices;
            let Some(distance) = triangle_distance(a, b, c, origin, -outward) else {
                continue;
            };
            let depth = distance - reach;
            // A ray through a gap in the near side must not count the back of the tank.
            if depth > (point - center).dot(outward) {
                continue;
            }
            let nearest = if plate.damage_factor > 0.0 {
                &mut self.structural
            } else {
                &mut self.screen
            };
            if nearest.is_none_or(|(previous, _)| depth < previous) {
                *nearest = Some((depth, plate.thickness_mm));
            }
        }
    }

    fn thickness_mm(&self) -> Option<f32> {
        let (hull_depth, hull_mm) = self.structural.unwrap_or((f32::INFINITY, 0.0));
        let screen_mm = self
            .screen
            .filter(|(depth, _)| *depth < hull_depth)
            .map_or(0.0, |(_, thickness)| thickness);
        (self.structural.is_some() || self.screen.is_some()).then_some(hull_mm + screen_mm)
    }
}

impl ImpactArmor {
    pub(crate) fn thickness_mm(
        &self,
        tank: &Tank,
        point: Vec3,
        outward: Vec3,
        turret: bool,
        turret_yaw: f32,
    ) -> f32 {
        let Some(profile) = tank.performance.as_ref() else {
            return 0.0;
        };
        let Some(outward) = outward.try_normalize() else {
            return 0.0;
        };
        let (point, outward, parts) = if turret {
            let inverse = Quat::from_rotation_y(-turret_yaw);
            (
                inverse * (point - tank.turret_pivot()),
                inverse * outward,
                2..3,
            )
        } else {
            (point, outward, 0..2)
        };
        let measure = |point| {
            let mut plates = ContactPlates::default();
            for index in parts.clone() {
                if let Some(armor) = &profile.armor[index] {
                    plates.trace(
                        armor,
                        &self.part_bounds[index],
                        point - armor.offset,
                        outward,
                    );
                }
            }
            plates.thickness_mm()
        };
        measure(point)
            .or_else(|| {
                // The physics proxy can contact beyond the modeled plate, for example at a hull corner.
                let armor = profile.armor[parts.clone()].iter().rev().flatten().next()?;
                let [min, max] = armor.mesh.bounds;
                measure(armor.offset + (min + max) * 0.5)
            })
            .unwrap_or(0.0)
    }
}
