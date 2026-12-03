use std::cmp::Ordering;

use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ShotIntent {
    TrackAndDamage,
    Track,
    Damage,
    Area,
    ClearCover,
}

impl ShotIntent {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::TrackAndDamage => "track_and_damage",
            Self::Track => "track",
            Self::Damage => "damage",
            Self::Area => "area",
            Self::ClearCover => "clear_cover",
        }
    }

    fn priority(self) -> u8 {
        match self {
            Self::TrackAndDamage => 4,
            Self::Track => 3,
            Self::Damage => 2,
            Self::Area => 1,
            Self::ClearCover => 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ShotChoice {
    pub shell: i32,
    pub intent: ShotIntent,
    pub penetration_chance: Option<f32>,
    pub cover_count: u8,
}

struct Candidate<'a> {
    point: Vec3,
    round: &'a ShellRange,
    shot: ShotChoice,
    ammo_priority: u8,
    cover_damage_hp: u64,
    fallback_clear: bool,
    covered_chances: &'a [Option<f32>],
    only_he: bool,
    effective_armor_mm: f32,
    penetration_mm: f32,
}

impl Candidate<'_> {
    fn preference(&self, other: &Self, selected_shell: i32) -> Ordering {
        let chance = |shot: ShotChoice| shot.penetration_chance.unwrap_or(0.0);
        self.shot
            .intent
            .priority()
            .cmp(&other.shot.intent.priority())
            .then_with(|| other.fallback_clear.cmp(&self.fallback_clear))
            .then(self.cover_damage_hp.cmp(&other.cover_damage_hp))
            .then_with(|| {
                let ready = |plan: &Self| {
                    plan.shot.intent == ShotIntent::ClearCover && plan.round.shell == selected_shell
                };
                ready(self).cmp(&ready(other))
            })
            .then(self.ammo_priority.cmp(&other.ammo_priority))
            .then_with(|| {
                let ap_penetration = |plan: &Self| {
                    if plan.round.family == ShellFamily::Ap {
                        plan.penetration_mm
                    } else {
                        0.0
                    }
                };
                ap_penetration(self).total_cmp(&ap_penetration(other))
            })
            .then_with(|| chance(self.shot).total_cmp(&chance(other.shot)))
            .then_with(|| self.penetration_mm.total_cmp(&other.penetration_mm))
            .then_with(|| other.effective_armor_mm.total_cmp(&self.effective_armor_mm))
            .then_with(|| other.shot.cover_count.cmp(&self.shot.cover_count))
            .then((self.round.shell == selected_shell).cmp(&(other.round.shell == selected_shell)))
            .then_with(|| other.round.shell.cmp(&self.round.shell))
    }

    fn apply_cover(&mut self, cover: &cover::Cover, he_threshold: f32) -> bool {
        self.shot.cover_count = cover.count();
        let damage_hp = match cover.effect(self.round) {
            cover::Effect::Clear => return self.ammo_priority > 0 || self.only_he,
            cover::Effect::Pierced { damage_hp } => {
                if self.round.obstacle_penetration_loss_mm > 0.0 {
                    self.shot.penetration_chance = self
                        .covered_chances
                        .get(usize::from(cover.count() - 1))
                        .copied()
                        .flatten();
                }
                if self
                    .shot
                    .penetration_chance
                    .is_some_and(|p| p > he_threshold)
                {
                    return true;
                }
                self.ammo_priority = 0;
                if self.only_he {
                    return true;
                }
                // The HE shot can destroy the cover. Prefer a round that stops there
                // when this round fails the target penetration threshold.
                self.fallback_clear = true;
                damage_hp
            }
            cover::Effect::Stopped { damage_hp } => damage_hp,
        };
        self.cover_damage_hp = damage_hp;
        self.shot.intent = ShotIntent::ClearCover;
        self.shot.penetration_chance = None;
        self.ammo_priority = match self.round.family {
            ShellFamily::Ap => 3,
            ShellFamily::Heat => 2,
            ShellFamily::Unknown => 1,
            ShellFamily::He => 0,
        };
        damage_hp > 0
    }
}

fn candidates<'a>(
    scene: &Scene<'a>,
    vehicle: &OwnVehicle,
    target: &'a Pose,
    contact: Option<&Contact>,
    attempted_track_shot: bool,
    origin: Vec3,
    estimates: &'a [ShotOption],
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
    let target_distance = target
        .position
        .map_or(0.0, |position| origin.distance(position));
    for round in stocked() {
        let penetration_mm =
            wot_shared_kernel::shell_value_at_distance(round.penetration_mm, target_distance);
        let mut add = |point: Vec3,
                       chance: Option<f32>,
                       covered_chances: &'a [Option<f32>],
                       effective_armor_mm: f32,
                       intent: ShotIntent| {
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
                ShellFamily::He => 0,
            };
            plans.push(Candidate {
                point,
                round,
                shot: ShotChoice {
                    shell: round.shell,
                    intent,
                    penetration_chance: chance,
                    cover_count: 0,
                },
                ammo_priority,
                cover_damage_hp: 0,
                fallback_clear: false,
                covered_chances,
                only_he,
                effective_armor_mm,
                penetration_mm,
            });
        };
        for option in estimates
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
            add(
                option.point,
                option.penetration_chance,
                &option.covered_penetration_chance,
                option.effective_armor_mm,
                intent,
            );
        }
        // Unassessed centres can still be aimed at when the mesh is unavailable
        // or every assessed shot is obstructed.
        for point in &target.aim_points {
            add(*point, None, &[], f32::INFINITY, ShotIntent::Area);
        }
    }
    plans.sort_by(|a, b| b.preference(a, vehicle.selected_shell));
    plans
}

fn observed_angle_tolerances(loadout: &Loadout, alignment: f32) -> (f32, f32) {
    let min = loadout
        .gun_min_pitch
        .iter()
        .map(|limit| limit.radians)
        .reduce(f32::min)
        .unwrap_or(0.0);
    let max = loadout
        .gun_max_pitch
        .iter()
        .map(|limit| limit.radians)
        .reduce(f32::max)
        .unwrap_or(0.0);
    // Native gunAngles rounds yaw into 1024 periodic bins and pitch to 64 values including both limits.
    let rounding_error = f32::EPSILON * TAU;
    (
        alignment.max(TAU / (2.0 * 1024.0)) + rounding_error,
        alignment.max((max - min) / (2.0 * 63.0)) + rounding_error,
    )
}

pub(super) fn engage(
    scene: &Scene<'_>,
    own: &Pose,
    vehicle: &OwnVehicle,
    target: &Pose,
    contact: Option<&Contact>,
    attempted_track_shot: bool,
) -> Option<(Decision, bool)> {
    if own.overturned(vehicle) {
        return None;
    }
    let loadout = scene.env.loadout;
    let settings = scene.env.settings;
    let (yaw_tolerance, pitch_tolerance) = observed_angle_tolerances(loadout, settings.alignment);
    let own_position = own.position?;
    let hull = own.hull_rotation();
    let pivot = loadout.gun_pivot?;
    let shot_position = loadout.shot_position?;
    let origin = own.muzzle(pivot, shot_position, own.gun_yaw)?;
    let estimates = target
        .armor
        .as_ref()
        .map(|model| {
            model.estimate(
                target,
                origin,
                &loadout.shell_ranges,
                &vehicle.available_shells,
            )
        })
        .unwrap_or_default();
    let mut best: Option<(Candidate<'_>, Decision, bool)> = None;
    for mut candidate in candidates(
        scene,
        vehicle,
        target,
        contact,
        attempted_track_shot,
        origin,
        &estimates,
    ) {
        // Unobstructed scores bound the rest of the sorted candidates.
        if best.as_ref().is_some_and(|(best, _, _)| {
            candidate.preference(best, vehicle.selected_shell) != Ordering::Greater
        }) {
            break;
        }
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
        let turret = Quat::from_rotation_y(yaw);
        let muzzle = own.muzzle(pivot, shot_position, yaw)?;
        let direction = hull * turret * Quat::from_rotation_x(pitch) * Vec3::Z;
        let Some(cover) = cover::Cover::along(scene, muzzle, world, shell, direction) else {
            continue;
        };
        if !candidate.apply_cover(&cover, settings.he_penetration_chance)
            || best.as_ref().is_some_and(|(best, _, _)| {
                candidate.preference(best, vehicle.selected_shell) != Ordering::Greater
            })
        {
            continue;
        }
        let mut decision = Decision {
            aim: Some(world),
            select_shell: (vehicle.selected_shell != shell.shell).then_some(shell.shell),
            shot: Some(candidate.shot),
            ..Decision::drive(stop(), Some(target.vehicle), "engaging")
        };
        if let Some((min, max)) = loadout.gun_yaw_limits {
            let error = angle(yaw - (min + max) * 0.5);
            if error.abs() > (max - min) * 0.5 + settings.alignment {
                decision.drive = turn(error, settings.steering.min((max - min) * 0.5));
                decision.outcome = "turning_to_aim";
                best = Some((candidate, decision, false));
                continue;
            }
        }
        let revolution = yaw.rem_euclid(TAU) / TAU;
        let low = pitch_at(&loadout.gun_min_pitch, revolution);
        let high = pitch_at(&loadout.gun_max_pitch, revolution).max(low);
        if pitch < low - settings.alignment || pitch > high + settings.alignment {
            continue;
        }
        let aligned = angle(own.gun_yaw - yaw).abs() <= yaw_tolerance
            && (own.gun_pitch - pitch).abs() <= pitch_tolerance;
        let stopped = scene.poses.motion.as_ref().is_some_and(|motion| {
            motion.speed_mps <= settings.fire_speed
                && motion.turn_radians_per_second <= settings.fire_turn
        });
        let loaded =
            vehicle.selected_shell == shell.shell && vehicle.loaded_shells.contains(&shell.shell);
        let ready = vehicle
            .reload_ends_at_ms
            .is_none_or(|deadline| u64::from(scene.poses.tick) * 100 >= deadline);
        decision.fire = aligned && stopped && loaded && ready;
        best = Some((candidate, decision, aligned));
    }
    best.map(|(_, decision, aligned)| (decision, aligned))
}
