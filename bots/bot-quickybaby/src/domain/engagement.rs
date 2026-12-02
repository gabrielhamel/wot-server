use std::cmp::Ordering;

use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ShotIntent {
    TrackAndDamage,
    Track,
    Damage,
    Area,
}

impl ShotIntent {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::TrackAndDamage => "track_and_damage",
            Self::Track => "track",
            Self::Damage => "damage",
            Self::Area => "area",
        }
    }

    fn priority(self) -> u8 {
        match self {
            Self::TrackAndDamage => 3,
            Self::Track => 2,
            Self::Damage => 1,
            Self::Area => 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ShotChoice {
    pub shell: i32,
    pub intent: ShotIntent,
    pub penetration_chance: Option<f32>,
}

struct Candidate<'a> {
    point: Vec3,
    round: &'a ShellRange,
    shot: ShotChoice,
    ammo_priority: u8,
    penetration_mm: f32,
}

impl Candidate<'_> {
    fn preference(&self, other: &Self, selected_shell: i32) -> Ordering {
        let chance = |shot: ShotChoice| shot.penetration_chance.unwrap_or(0.0);
        self.shot
            .intent
            .priority()
            .cmp(&other.shot.intent.priority())
            .then(self.ammo_priority.cmp(&other.ammo_priority))
            .then_with(|| chance(self.shot).total_cmp(&chance(other.shot)))
            .then_with(|| self.penetration_mm.total_cmp(&other.penetration_mm))
            .then((self.round.shell == selected_shell).cmp(&(other.round.shell == selected_shell)))
            .then_with(|| other.round.shell.cmp(&self.round.shell))
    }
}

fn candidates<'a>(
    scene: &Scene<'a>,
    vehicle: &OwnVehicle,
    target: &Pose,
    contact: Option<&Contact>,
    attempted_track_shot: bool,
    origin: Vec3,
) -> Vec<Candidate<'a>> {
    let stocked = || {
        scene
            .env
            .loadout
            .shell_ranges
            .iter()
            .filter(|round| vehicle.available_shells.contains(&round.shell))
    };
    let only_he = stocked().all(|round| round.family == ShellFamily::He);
    let seek_track = contact.is_some_and(|contact| !contact.immobilized) && !attempted_track_shot;
    let mut plans = Vec::new();
    for round in stocked() {
        let mut add = |point: Vec3, chance: Option<f32>, intent: ShotIntent| {
            let distance = origin.distance(point);
            if !distance.is_finite() || distance > round.metres {
                return;
            }
            let ammo_priority = match round.family {
                ShellFamily::He
                    if chance.is_some_and(|p| p > scene.env.settings.he_penetration_chance) =>
                {
                    4
                }
                ShellFamily::Ap => 3,
                ShellFamily::Heat => 2,
                ShellFamily::Unknown => 1,
                ShellFamily::He if only_he => 0,
                ShellFamily::He => return,
            };
            plans.push(Candidate {
                point,
                round,
                shot: ShotChoice {
                    shell: round.shell,
                    intent,
                    penetration_chance: chance,
                },
                ammo_priority,
                penetration_mm: wot_shared_kernel::shell_value_at_distance(
                    round.penetration_mm,
                    distance,
                ),
            });
        };
        for option in target
            .shot_options
            .iter()
            .filter(|option| option.shell == round.shell)
        {
            let intent = if option.track && seek_track {
                if option.hull {
                    ShotIntent::TrackAndDamage
                } else {
                    ShotIntent::Track
                }
            } else if option.hull {
                ShotIntent::Damage
            } else {
                continue;
            };
            add(option.point, Some(option.penetration_chance), intent);
        }
        // Unassessed centres can still be aimed at when the mesh is unavailable
        // or every assessed shot is obstructed.
        for point in &target.aim_points {
            add(*point, None, ShotIntent::Area);
        }
    }
    plans.sort_by(|a, b| b.preference(a, vehicle.selected_shell));
    plans
}

pub(super) fn engage(
    scene: &Scene<'_>,
    own: &Pose,
    vehicle: &OwnVehicle,
    target: &Pose,
    contact: Option<&Contact>,
    attempted_track_shot: bool,
) -> Option<(Decision, bool)> {
    if scene.poses.own_tipped {
        return None;
    }
    let origin = scene.poses.own_shot_origin?;
    let loadout = scene.env.loadout;
    let settings = scene.env.settings;
    let own_position = own.position?;
    let hull = Quat::from_euler(EulerRot::YXZ, own.yaw, own.pitch, own.roll);
    let pivot = loadout.gun_pivot?;
    let shot_position = loadout.shot_position?;
    let assessing = contact.is_some() && !target.shot_options_evaluated;
    for candidate in candidates(
        scene,
        vehicle,
        target,
        contact,
        attempted_track_shot,
        origin,
    ) {
        let shell = candidate.round;
        let world = candidate.point;
        let (yaw, pitch) = wot_shared_kernel::ballistics::gun_aim_angles(
            world - own_position - hull * pivot,
            hull,
            shot_position,
            own.gun_yaw,
            shell.speed_mps,
            shell.gravity_mps2,
        );
        let clear = if loadout.artillery {
            let turret = Quat::from_rotation_y(yaw);
            let muzzle = own_position + hull * (pivot + turret * shot_position);
            let direction = hull * turret * Quat::from_rotation_x(pitch) * Vec3::Z;
            artillery::clear_path(
                |a, b| scene.shot_clear(a, b),
                muzzle,
                world,
                shell,
                direction,
            )
        } else {
            scene.shot_clear(origin, world)
        };
        if !clear {
            continue;
        }
        let mut decision = Decision {
            aim: Some(world),
            select_shell: (!assessing && vehicle.selected_shell != shell.shell)
                .then_some(shell.shell),
            shot: (!assessing).then_some(candidate.shot),
            ..Decision::drive(stop(), Some(target.vehicle), "engaging")
        };
        if let Some((min, max)) = loadout.gun_yaw_limits {
            let error = angle(yaw - (min + max) * 0.5);
            if error.abs() > (max - min) * 0.5 + settings.alignment {
                decision.drive = turn(error, settings.steering.min((max - min) * 0.5));
                decision.outcome = "turning_to_aim";
                return Some((decision, false));
            }
        }
        let revolution = yaw.rem_euclid(TAU) / TAU;
        let low = pitch_at(&loadout.gun_min_pitch, revolution);
        let high = pitch_at(&loadout.gun_max_pitch, revolution).max(low);
        if pitch < low - settings.alignment || pitch > high + settings.alignment {
            continue;
        }
        let aligned = angle(own.gun_yaw - yaw).abs() <= settings.alignment
            && (own.gun_pitch - pitch).abs() <= settings.alignment;
        let stopped = scene.poses.own_speed_mps <= settings.fire_speed
            && scene.poses.own_turn_radians_per_second <= settings.fire_turn;
        let loaded =
            vehicle.selected_shell == shell.shell && vehicle.loaded_shells.contains(&shell.shell);
        let ready = vehicle
            .reload_ends_at_ms
            .is_none_or(|deadline| u64::from(scene.poses.tick) * 100 >= deadline);
        decision.fire = !assessing && aligned && stopped && loaded && ready;
        if assessing {
            decision.outcome = "assessing_armor";
        }
        return Some((decision, aligned));
    }
    None
}
