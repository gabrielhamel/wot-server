//! Estimates from the collision model a stock client can render for a visible vehicle.
use super::{Pose, ShellFamily, ShellRange, ShotOption};
use glam::{EulerRot, Quat, Vec3};
use wot_shared_kernel::{
    ArmorPlate, ArmorTriangle, Device, MAX_OBSTACLES_PIERCED, MountedArmor,
    ballistics::AimTrajectory,
    collision::{clip_ray, triangle_distance},
    shell_value_at_distance,
};

pub(crate) trait EstimateArmor: Send + Sync {
    fn estimate(
        &self,
        pose: &Pose,
        muzzle: Vec3,
        rounds: &[ShellRange],
        available: &[i32],
    ) -> Vec<ShotOption>;
}

const DIRECTIONS: [Vec3; 6] = [
    Vec3::X,
    Vec3::NEG_X,
    Vec3::Y,
    Vec3::NEG_Y,
    Vec3::Z,
    Vec3::NEG_Z,
];
// Four track quadrants, one hull and one turret. Indices address the mounted collision parts.
const SAMPLE_PARTS: [usize; 6] = [0, 0, 0, 0, 1, 2];
const GROUP_SIZE: usize = 32;

struct Part {
    armor: MountedArmor,
    bounds: Vec<[Vec3; 2]>,
}

#[derive(Clone, Copy)]
struct Sample {
    point: Vec3,
    thickness: f32,
    area: f32,
}

pub(crate) struct StockArmor {
    parts: [Option<Part>; 4],
    turret_pivot: Vec3,
    samples: [[Option<Sample>; 6]; 6],
}

#[derive(Clone, Copy)]
struct Surface {
    distance: f32,
    part: usize,
    material: u32,
    plate: ArmorPlate,
    cosine: f32,
}

fn track(plate: ArmorPlate) -> bool {
    plate.device.is_some_and(|d| {
        d.projectile_chance > 0.0
            && matches!(
                d.device,
                Device::TrackLeft | Device::TrackRight | Device::Wheel
            )
    })
}

impl StockArmor {
    pub fn new(armor: [Option<MountedArmor>; 4], turret_pivot: Vec3) -> Self {
        let mut samples = [[None::<Sample>; 6]; 6];
        let mut indexed = armor.into_iter().enumerate();
        let parts = std::array::from_fn(|_| {
            let (index, armor) = indexed.next()?;
            let armor = armor?;
            let [min, max] = armor.mesh.bounds;
            let center = (min + max) * 0.5;
            for triangle in &armor.mesh.triangles {
                let ArmorTriangle {
                    vertices: [a, b, c],
                    plate,
                    ..
                } = *triangle;
                let point = (a + b + c) / 3.0;
                let group = match index {
                    0 if track(plate) => {
                        2 * usize::from(point.x > center.x) + usize::from(point.z > center.z)
                    }
                    1 | 2 if plate.damage_factor > 0.0 => index + 3,
                    _ => continue,
                };
                let normal = (b - a).cross(c - a);
                let area = normal.length();
                if area <= f32::EPSILON {
                    continue;
                }
                let outward = if normal.dot(point - center) < 0.0 {
                    -normal
                } else {
                    normal
                };
                let Some((sector, _)) = DIRECTIONS
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| outward.dot(**a).total_cmp(&outward.dot(**b)))
                else {
                    continue;
                };
                let sample = &mut samples[group][sector];
                if sample.is_none_or(|s| {
                    plate.thickness_mm < s.thickness
                        || (plate.thickness_mm == s.thickness && area > s.area)
                }) {
                    *sample = Some(Sample {
                        point,
                        thickness: plate.thickness_mm,
                        area,
                    });
                }
            }
            let bounds = armor
                .mesh
                .triangles
                .chunks(GROUP_SIZE)
                .map(|group| {
                    group.iter().flat_map(|t| t.vertices).fold(
                        [Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)],
                        |[min, max], v| [min.min(v), max.max(v)],
                    )
                })
                .collect();
            Some(Part { armor, bounds })
        });
        Self {
            parts,
            turret_pivot,
            samples,
        }
    }

    fn transforms(&self, pose: &Pose) -> Option<[(Vec3, Quat); 4]> {
        let position = pose.position?;
        let body = Quat::from_euler(EulerRot::YXZ, pose.yaw, pose.pitch, pose.roll);
        let turret = body * Quat::from_rotation_y(pose.gun_yaw);
        let pivot = position + body * self.turret_pivot;
        Some(std::array::from_fn(|index| {
            let offset = self.parts[index]
                .as_ref()
                .map_or(Vec3::ZERO, |p| p.armor.offset);
            match index {
                2 => (pivot + turret * offset, turret),
                3 => (
                    pivot + turret * offset,
                    turret * Quat::from_rotation_x(pose.gun_pitch),
                ),
                _ => (position + body * offset, body),
            }
        }))
    }

    pub fn apply_dimensions(&self, pose: &mut Pose) {
        let Some(transforms) = self.transforms(pose) else {
            return;
        };
        for i in [1, 2] {
            if let Some(part) = &self.parts[i] {
                let [min, max] = part.armor.mesh.bounds;
                let (offset, rotation) = transforms[i];
                pose.aim_points
                    .push(offset + rotation * ((min + max) * 0.5));
            }
        }
        if let Some(part) = &self.parts[0] {
            let [min, max] = part.armor.mesh.bounds;
            pose.track_half_width = (max.x - min.x) * 0.5;
        }
    }

    fn surfaces(
        &self,
        transforms: &[(Vec3, Quat); 4],
        start: Vec3,
        direction: Vec3,
    ) -> Vec<Surface> {
        let mut surfaces = Vec::new();
        for (index, part) in self.parts.iter().enumerate() {
            let Some(part) = part else { continue };
            let (origin, rotation) = transforms[index];
            let local = rotation.inverse() * (start - origin);
            let dir = rotation.inverse() * direction;
            if clip_ray(part.armor.mesh.bounds, local, dir).is_none() {
                continue;
            }
            for (bounds, group) in part
                .bounds
                .iter()
                .zip(part.armor.mesh.triangles.chunks(GROUP_SIZE))
            {
                if clip_ray(*bounds, local, dir).is_none() {
                    continue;
                }
                for triangle in group {
                    let [a, b, c] = triangle.vertices;
                    if let Some(distance) = triangle_distance(a, b, c, local, dir) {
                        let cosine = (b - a)
                            .cross(c - a)
                            .normalize_or_zero()
                            .dot(dir)
                            .abs()
                            .min(1.0);
                        surfaces.push(Surface {
                            distance,
                            part: index,
                            material: triangle.material,
                            plate: triangle.plate,
                            cosine,
                        });
                    }
                }
            }
        }
        surfaces.sort_unstable_by(|a, b| a.distance.total_cmp(&b.distance));
        surfaces
    }
}

impl EstimateArmor for StockArmor {
    fn estimate(
        &self,
        pose: &Pose,
        muzzle: Vec3,
        rounds: &[ShellRange],
        available: &[i32],
    ) -> Vec<ShotOption> {
        let mut options = Vec::new();
        let Some(transforms) = self.transforms(pose) else {
            return options;
        };
        let complete = self.parts.iter().all(Option::is_some);
        for round in rounds.iter().filter(|r| available.contains(&r.shell)) {
            let Some(center_arc) = AimTrajectory::to_point(
                transforms[1].0 - muzzle,
                round.speed_mps,
                round.gravity_mps2,
            ) else {
                continue;
            };
            let mut points = pose.aim_points.clone();
            for (group, samples) in self.samples.iter().enumerate() {
                let (origin, rotation) = transforms[SAMPLE_PARTS[group]];
                let toward = rotation.inverse() * -center_arc.impact_direction();
                let faces = samples.iter().zip(DIRECTIONS).filter_map(|(sample, axis)| {
                    Some((toward.dot(axis), origin + rotation * sample.as_ref()?.point))
                });
                if group < 4 {
                    if let Some((_, point)) = faces.max_by(|a, b| a.0.total_cmp(&b.0)) {
                        points.push(point)
                    }
                } else {
                    points.extend(
                        faces.filter_map(|(facing, point)| (facing > 0.0).then_some(point)),
                    );
                }
            }
            for point in points {
                let Some(arc) =
                    AimTrajectory::to_point(point - muzzle, round.speed_mps, round.gravity_mps2)
                else {
                    continue;
                };
                let distance = arc.travel_distance();
                if distance > round.metres {
                    continue;
                }
                let direction = arc.impact_direction();
                let surfaces = self.surfaces(&transforms, point - direction * distance, direction);
                if let Some(option) = estimate_path(&surfaces, round, point, distance, complete) {
                    options.push(option);
                }
            }
        }
        options
    }
}

fn estimate_path(
    surfaces: &[Surface],
    round: &ShellRange,
    point: Vec3,
    distance: f32,
    complete: bool,
) -> Option<ShotOption> {
    let nominal = shell_value_at_distance(round.penetration_mm, distance);
    let mut through_track = false;
    let mut screened = false;
    let mut thickness = 0.0;
    let mut hull = false;
    let mut seen = Vec::new();
    for hit in surfaces {
        let plate = hit.plate;
        if plate.once {
            if seen.contains(&(hit.part, hit.material)) {
                continue;
            }
            seen.push((hit.part, hit.material));
        }
        let cosine = if plate.angled { hit.cosine } else { 1.0 };
        if plate.ricochets
            && plate.thickness_mm > 0.0
            && matches!(round.family, ShellFamily::Ap | ShellFamily::Heat)
            && cosine <= round.ricochet_cos
        {
            break;
        }
        thickness += plate.effective_thickness_mm(cosine, 0.0);
        if plate.damage_factor > 0.0 {
            hull = !(screened && round.family == ShellFamily::He)
                && nominal > 0.0
                && nominal * (1.0 + round.penetration_spread.unwrap_or(0.0)) >= thickness;
            break;
        }
        if track(plate) && nominal >= thickness {
            through_track = true
        }
        screened = true;
    }
    if !through_track && !hull {
        return None;
    }
    let chance = |loss| {
        // Shield interactions differ by shell. Reserve HE confidence for an exposed HP-bearing plate.
        if !complete
            || round.family == ShellFamily::Unknown
            || (screened && matches!(round.family, ShellFamily::He | ShellFamily::Heat))
        {
            return None;
        }
        if !hull {
            return Some(0.0);
        }
        stock_roll_chance(nominal, thickness + loss, round)
    };
    let covered = if round.obstacle_penetration && round.obstacle_penetration_loss_mm > 0.0 {
        (1..=MAX_OBSTACLES_PIERCED)
            .map(|n| chance(f32::from(n) * round.obstacle_penetration_loss_mm))
            .collect()
    } else {
        Vec::new()
    };
    Some(ShotOption {
        point,
        shell: round.shell,
        hull,
        track: through_track,
        penetration_chance: chance(0.0),
        effective_armor_mm: thickness,
        covered_penetration_chance: covered,
    })
}

fn stock_roll_chance(nominal: f32, required: f32, round: &ShellRange) -> Option<f32> {
    let spread = round.penetration_spread?;
    let min = nominal * (1.0 - spread);
    let max = nominal * (1.0 + spread);
    if required <= min {
        Some(1.0)
    } else if required >= max {
        Some(0.0)
    } else if round.uniform_penetration {
        Some((max - required) / (max - min))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;
    use wot_shared_kernel::ArmorDevice;
    fn plate(thickness: f32, cosine: f32, is_track: bool) -> Surface {
        Surface {
            distance: 1.0,
            part: usize::from(!is_track),
            material: 1,
            plate: ArmorPlate {
                uses_spall_liner: true,
                thickness_mm: thickness,
                damage_factor: if is_track { 0.0 } else { 1.0 },
                angled: true,
                ricochets: true,
                caliber_ricochet: false,
                caliber_normalization: false,
                once: true,
                device: is_track.then_some(ArmorDevice {
                    device: Device::TrackLeft,
                    projectile_chance: 1.0,
                    explosion_chance: 0.0,
                    can_ignite_engine: false,
                    health: None,
                }),
            },
            cosine,
        }
    }

    #[test]
    fn stock_rolls_use_known_limits_and_uniform_probabilities_only() {
        let mut gunner = Actor::named("Gunner").who_can(ShellRange {
            shell: 1,
            family: ShellFamily::He,
            penetration_mm: [100.0; 2],
            penetration_spread: Some(0.25),
            obstacle_penetration: true,
            obstacle_penetration_loss_mm: 10.0,
            ..Default::default()
        });
        let estimate = |round: &ShellRange, path: &[Surface], complete| {
            estimate_path(path, round, Vec3::Z, 30.0, complete).unwrap()
        };
        let bare = [plate(60.0, 1.0, false)];
        let best = gunner.asks(|round| estimate(round, &bare, true));
        assert_eq!(best.penetration_chance, Some(1.0));
        assert_eq!(&best.covered_penetration_chance[..2], &[Some(1.0), None]);
        assert_eq!(
            gunner
                .asks(|round| estimate(round, &bare, false))
                .penetration_chance,
            None
        );
        let angled = [plate(60.0, 0.75, false)];
        assert_eq!(
            gunner
                .asks(|round| estimate(round, &angled, true))
                .penetration_chance,
            None
        );
        gunner.attempts_to(|round| round.uniform_penetration = true);
        let chance = gunner
            .asks(|round| estimate(round, &angled, true))
            .penetration_chance
            .unwrap();
        assert!((chance - 0.9).abs() < 0.0001);
        gunner.attempts_to(|round| round.penetration_spread = None);
        assert_eq!(
            gunner
                .asks(|round| estimate(round, &bare, true))
                .penetration_chance,
            None
        );
    }

    #[test]
    fn screen_before_hull_precludes_he_confidence_and_ap_can_hit_both() {
        let mut gunner = Actor::named("Gunner").who_can(ShellRange {
            family: ShellFamily::He,
            penetration_mm: [150.0; 2],
            penetration_spread: Some(0.25),
            ..Default::default()
        });
        let path = [plate(15.0, 1.0, true), plate(40.0, 1.0, false)];
        let he = gunner
            .asks(|round| estimate_path(&path, round, Vec3::X, 20.0, true))
            .unwrap();
        assert!(he.track && he.penetration_chance.is_none_or(|p| p == 0.0));
        gunner.attempts_to(|round| round.family = ShellFamily::Ap);
        let ap = gunner
            .asks(|round| estimate_path(&path, round, Vec3::X, 20.0, true))
            .unwrap();
        assert!(ap.track && ap.hull);
        assert_eq!(ap.penetration_chance, Some(1.0));
        assert_eq!(ap.effective_armor_mm, 55.0);
    }
}
