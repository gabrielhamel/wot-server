use super::{Tank, Vec3, clip_ray, triangle_distance};
use glam::Quat;
use wot_shared_kernel::{Device, MountedArmor, VehiclePerformance};

const TRIANGLES_PER_GROUP: usize = 32;

pub(crate) struct RammingArmor {
    part_bounds: [Vec<[Vec3; 2]>; 3],
}

impl RammingArmor {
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
        Self { part_bounds }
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

impl RammingArmor {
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
