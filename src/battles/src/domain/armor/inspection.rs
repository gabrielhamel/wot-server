use super::{
    ArmorOutcome, ArmorPath, ArmorPoses, BattleParameters, DeviceRoll, ImpactArmor, Shot, TRACKS,
    Tank,
};
use glam::Vec3;
use wot_shared_kernel::{ArmorTriangle, Device, VehiclePerformance, ballistics::AimTrajectory};

// Six directions per sample group (two tracks split fore/aft, hull and turret).
const GROUPS: usize = 6;
const DIRECTIONS: [Vec3; 6] = [
    Vec3::X,
    Vec3::NEG_X,
    Vec3::Y,
    Vec3::NEG_Y,
    Vec3::Z,
    Vec3::NEG_Z,
];
const SAMPLE_PARTS: [usize; GROUPS] = [0, 0, 0, 0, 1, 2];
// Native ammunition requests allow up to sixteen shell types.
const MAX_SHELLS: usize = 16;

#[derive(Clone, Copy)]
struct Face {
    point: Vec3,
    thickness: f32,
    area: f32,
}

pub(super) struct AimSamples([[Option<Face>; 6]; GROUPS]);

impl AimSamples {
    pub(super) fn prepare(profile: Option<&VehiclePerformance>) -> Self {
        let mut samples = Self([[None; 6]; GROUPS]);
        let Some(profile) = profile else {
            return samples;
        };
        for (index, mounted) in profile.armor.iter().take(3).enumerate() {
            let Some(mounted) = mounted else { continue };
            let [min, max] = mounted.mesh.bounds;
            let center = (min + max) * 0.5;
            for triangle in &mounted.mesh.triangles {
                let ArmorTriangle {
                    vertices: [a, b, c],
                    plate,
                    ..
                } = *triangle;
                let point = (a + b + c) / 3.0;
                let group = match (index, plate.device.map(|entry| entry.device)) {
                    (0, Some(Device::TrackLeft)) => usize::from(point.z > center.z),
                    (0, Some(Device::TrackRight)) => 2 + usize::from(point.z > center.z),
                    (1 | 2, _) if plate.damage_factor > 0.0 => 3 + index,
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
                let slot = &mut samples.0[group][sector];
                if slot.is_none_or(|face| {
                    plate.thickness_mm < face.thickness
                        || (plate.thickness_mm == face.thickness && area > face.area)
                }) {
                    *slot = Some(Face {
                        point,
                        thickness: plate.thickness_mm,
                        area,
                    });
                }
            }
        }
        samples
    }

    fn points(&self, target: &Tank, pose: InspectionPose, approach: Vec3) -> Vec<Vec3> {
        let mut points = Vec::with_capacity(12);
        for (group, &part) in SAMPLE_PARTS.iter().enumerate() {
            let (origin, rotation) = pose.parts.0[part];
            let toward_shooter = rotation.inverse() * -approach;
            let faces = DIRECTIONS
                .iter()
                .zip(self.0[group])
                .filter_map(|(normal, face)| {
                    Some((toward_shooter.dot(*normal), origin + rotation * face?.point))
                });
            if part == 0 {
                if let Some((_, point)) = faces.max_by(|a, b| a.0.total_cmp(&b.0)) {
                    points.push(point);
                }
            } else {
                // An angled hull or turret can expose more than one face.
                points.extend(faces.filter_map(|(facing, point)| (facing > 0.0).then_some(point)));
            }
        }
        for part in [1, 2] {
            if let Some(mounted) = target.armor_component(part) {
                let [min, max] = mounted.mesh.bounds;
                let (origin, rotation) = pose.parts.0[part];
                points.push(origin + rotation * ((min + max) * 0.5));
            }
        }
        points
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct InspectionPose {
    origin: Vec3,
    parts: ArmorPoses,
}

impl InspectionPose {
    pub(crate) fn new(shooter: &Tank, target: &Tank) -> Self {
        Self {
            origin: shooter.gun_ray().origin,
            parts: ArmorPoses::of(target),
        }
    }
}

pub(crate) struct ArmorInspection {
    pub point: Vec3,
    pub shell: i32,
    pub penetration_chance: f32,
    pub covered_penetration_chance: Vec<f32>,
    pub track: bool,
    pub hull: bool,
}

impl ImpactArmor {
    pub(crate) fn inspect(
        &self,
        shooter: &Tank,
        target: &Tank,
        pose: InspectionPose,
    ) -> Vec<ArmorInspection> {
        let Some(profile) = &shooter.performance else {
            return Vec::new();
        };
        let mut options = Vec::new();
        // Stock is checked by the controller on each decision. Loadout definitions do not change during a seat.
        for (id, _, _) in shooter.rounds().take(MAX_SHELLS) {
            let gun = &profile.gun;
            let (Some(&ballistics), Some(&damage), Some(&range)) = (
                gun.shell_ballistics.get(&id),
                gun.shell_damage.get(&id),
                gun.shell_ranges.get(&id),
            ) else {
                continue;
            };
            let center = target.position - pose.origin;
            let approach = AimTrajectory::to_point(center, ballistics.speed, ballistics.gravity)
                .map_or_else(
                    || center.normalize_or_zero(),
                    AimTrajectory::impact_direction,
                );
            for point in self.aim_samples.points(target, pose, approach) {
                let Some(arc) = AimTrajectory::to_point(
                    point - pose.origin,
                    ballistics.speed,
                    ballistics.gravity,
                ) else {
                    continue;
                };
                let direction = arc.impact_direction();
                let distance = arc.travel_distance();
                if distance > range.min(ballistics.damage_limited_range) {
                    continue;
                }
                let shot = Shot {
                    // Start on the arrival tangent outside every vehicle part, leaving room for screens.
                    origin: point - direction * distance,
                    direction,
                    travelled: 0.0,
                    ballistics,
                    damage,
                    effects: Default::default(),
                    damage_roll: 1.0,
                    penetration_roll: 1.0,
                    ricocheted: false,
                    max_distance: range.min(ballistics.damage_limited_range),
                    penetration_loss: 0.0,
                    heat_jet_origin: None,
                };
                let Some(path) = shot.trace_armor(
                    target,
                    (pose.parts, pose.parts, 1.0),
                    shot.max_distance,
                    Some(self),
                ) else {
                    continue;
                };
                if let Some((penetration_chance, track, hull)) =
                    assess(shot, &path, &shooter.parameters)
                {
                    options.push(ArmorInspection {
                        point,
                        shell: id,
                        penetration_chance,
                        covered_penetration_chance: covered_chances(
                            shot,
                            &path,
                            &shooter.parameters,
                            penetration_chance,
                        ),
                        track,
                        hull,
                    });
                }
            }
        }
        options
    }
}

pub(super) fn covered_chances(
    shot: Shot,
    path: &ArmorPath,
    parameters: &BattleParameters,
    unobstructed: f32,
) -> Vec<f32> {
    let loss = shot.ballistics.obstacle_penetration_loss;
    if !shot.ballistics.penetrates_obstacles() || loss <= 0.0 || unobstructed == 0.0 {
        return Vec::new();
    }
    let mut chances = Vec::new();
    for count in 1..=wot_shared_kernel::MAX_OBSTACLES_PIERCED {
        let onward = Shot {
            penetration_loss: loss * f32::from(count),
            ..shot
        };
        let chance = assess(onward, path, parameters).map_or(0.0, |(chance, _, _)| chance);
        if chance == 0.0 {
            break;
        }
        chances.push(chance);
    }
    chances
}

pub(super) fn assess(
    shot: Shot,
    path: &ArmorPath,
    parameters: &BattleParameters,
) -> Option<(f32, bool, bool)> {
    let hit = |roll, devices| {
        Shot {
            penetration_roll: roll,
            ..shot
        }
        .resolve_surfaces_with_limit(
            &path.surfaces,
            parameters,
            path.external_limit,
            devices,
        )
    };
    let nominal = hit(1.0, DeviceRoll::Possible)?;
    let track = nominal
        .devices
        .iter()
        .flatten()
        .any(|strike| TRACKS.contains(&strike.device));
    let magnitude = shot.ballistics.penetration_randomization;
    if !parameters.combat_rng || magnitude <= 0.0 {
        return Some((
            f32::from(nominal.outcome == ArmorOutcome::Penetrated),
            track,
            nominal.damage > 0,
        ));
    }
    let high = hit(1.0 + magnitude, DeviceRoll::Skip)?;
    let hull = high.damage > 0 || nominal.damage > 0;
    if high.outcome != ArmorOutcome::Penetrated {
        return Some((0.0, track, hull));
    }
    let penetrates = |sample| {
        hit(1.0 + magnitude * sample, DeviceRoll::Skip)
            .is_some_and(|resolved| resolved.outcome == ArmorOutcome::Penetrated)
    };
    if penetrates(-1.0) {
        return Some((1.0, track, hull));
    }
    let nominal_penetrates = nominal.outcome == ArmorOutcome::Penetrated;
    let (mut low, mut high) = if nominal_penetrates {
        (-1.0, 0.0)
    } else {
        (0.0, 1.0)
    };
    for _ in 0..9 {
        let middle = (low + high) * 0.5;
        if penetrates(middle) {
            high = middle;
        } else {
            low = middle;
        }
    }
    let chance = if shot.ballistics.uniform_penetration {
        (1.0 - high) * 0.5
    } else {
        normal_roll_tail(high, nominal_penetrates, parameters)
    };
    Some((chance.clamp(0.0, 1.0), track, hull))
}

fn normal_roll_tail(threshold: f32, nominal: bool, parameters: &BattleParameters) -> f32 {
    let deviation = f64::from(parameters.normal_roll_standard_deviation);
    if deviation == 0.0 || parameters.normal_roll_max_samples == 0 {
        return f32::from(nominal);
    }
    let cdf_argument = std::f64::consts::FRAC_1_SQRT_2 / deviation;
    let accepted = libm::erf(cdf_argument);
    let fallback = (1.0 - accepted).powi(parameters.normal_roll_max_samples as i32);
    let tail = 0.5 * (accepted - libm::erf(f64::from(threshold) * cdf_argument)) / accepted;
    (tail * (1.0 - fallback) + f64::from(nominal) * fallback) as f32
}
