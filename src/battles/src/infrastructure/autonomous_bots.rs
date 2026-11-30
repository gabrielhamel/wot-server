use super::*;
use crate::{
    application::bots::{BotAction, DriveInput, DriveSpeed, Steering, Throttle},
    domain::vehicle::angle,
};
use glam::Vec3Swizzles;
use std::f32::consts::{FRAC_PI_4, PI};

#[derive(Default)]
pub(super) struct Controller {
    focus: Option<Focus>,
    deferred: Option<(u32, u32)>,
    patrol: u8,
    patrol_started: Option<u32>,
    progress: Option<(Vec2, u32)>,
    reverse_until: u32,
    detour_side: Option<f32>,
    drive: DriveInput,
    aim: Option<Vec3>,
}

struct Focus {
    entity: u32,
    last_position: Vec2,
    closest: f32,
    last_progress: u32,
}

#[derive(Default)]
struct Decision {
    target: Option<u32>,
    drive: DriveInput,
    aim: Option<Vec3>,
    fire: bool,
    aligned: bool,
    outcome: &'static str,
}

impl Battle {
    pub(super) fn advance_autonomous_bots(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        now: Instant,
    ) {
        if self.round.phase != RoundPhase::Battle {
            return;
        }
        let tick = self.ticks(now);
        let mut bots: Vec<_> = self
            .players
            .iter()
            .filter_map(|(&id, player)| {
                (player.autonomous_bot.is_some() && player.tank.health > 0)
                    .then_some((player.vehicle.entity_id, id))
            })
            .collect();
        bots.sort_unstable_by_key(|&(entity, _)| entity);
        for (entity, id) in bots {
            let Some(player) = self.players.get_mut(&id) else {
                continue;
            };
            let Some(mut controller) = player.autonomous_bot.take() else {
                continue;
            };
            let avatar = player.avatar_id;
            let Some(player) = self.players.get(&id) else {
                continue;
            };
            let span = tracing::info_span!(
                "battles.bot.decide",
                ddd.bounded_context.name = "battles",
                input.battle.id = battle_id,
                input.arena.tick = tick,
                input.entity_id = entity,
                input.bot.behavior = "quickybaby",
                output.target.entity_id = tracing::field::Empty,
                output.outcome = tracing::field::Empty,
                otel.status_code = tracing::field::Empty,
            );
            let decision = span.in_scope(|| controller.decide(self, id, player, tick, now));
            span.in_scope(|| {
                if let Some(target) = decision.target {
                    span.record("output.target.entity_id", target);
                }
                span.record("output.outcome", decision.outcome);
                let mut apply = |action: BotAction| {
                    action.vehicle_control(id, avatar).is_some_and(|command| {
                        self.control(delivery, wire, battle_id, command, now, &span) == "accepted"
                    })
                };
                if controller.drive != decision.drive && apply(BotAction::Drive(decision.drive)) {
                    controller.drive = decision.drive;
                }
                if let Some(point) = decision.aim
                    && controller.aim != Some(point)
                    && apply(BotAction::AimWorld(point.into()))
                {
                    controller.aim = Some(point);
                }
                if decision.fire {
                    apply(BotAction::Fire);
                }
            });
            if let Some(player) = self.players.get_mut(&id) {
                player.autonomous_bot = Some(controller);
            }
        }
    }

    fn bot_engagement(
        &self,
        id: ParticipantId,
        shooter: &Tank,
        target: &Participant,
        now: Instant,
    ) -> Option<Decision> {
        if shooter.is_tipped() {
            return None;
        }
        let origin = shooter.gun_ray().origin;
        let range = shooter.selected_shell_range()?;
        let armor = &target.tank.performance.as_ref()?.armor;
        [1, 2].into_iter().find_map(|part| {
            let mounted = armor.get(part)?.as_ref()?;
            let [min, max] = mounted.mesh.bounds;
            let (position, rotation) = target.tank.armor_pose(part, mounted.offset);
            let point = position + rotation * ((min + max) * 0.5);
            let ray = point - origin;
            let distance = ray.length();
            if !distance.is_finite() || distance <= f32::EPSILON || distance > range {
                return None;
            }
            let direction = ray / distance;
            if self
                .ground
                .shot_intersection(origin, direction, distance)
                .is_some()
                || self
                    .obstacles
                    .intersect(origin, direction, distance)
                    .is_some()
            {
                return None;
            }
            engagement(self, id, shooter, target.vehicle.entity_id, point, now)
        })
    }

    fn bot_heading_clear(&self, id: ParticipantId, tank: &Tank, heading: f32, probe: f32) -> bool {
        if probe == 0.0 {
            return true;
        }
        let (sin, cos) = heading.sin_cos();
        let offset = Vec2::new(sin, cos) * probe;
        let start = tank.position.xz();
        let Some(base) = self.ground.height_at(start) else {
            return false;
        };
        let mut previous = base;
        for fraction in [0.25, 0.5, 0.75, 1.0] {
            let point = start + offset * fraction;
            if !point.cmpge(self.map.bounds[0]).all() || !point.cmple(self.map.bounds[1]).all() {
                return false;
            }
            let Some(height) = self.ground.height_at(point) else {
                return false;
            };
            if (height - previous).abs() / (probe * 0.25) > self.parameters.bot_max_grade {
                return false;
            }
            previous = height;
        }
        self.physics.bot_path_clear(
            id,
            tank,
            heading,
            Vec3::new(offset.x, previous - base, offset.y),
        )
    }
}

impl Controller {
    fn decide(
        &mut self,
        battle: &Battle,
        id: ParticipantId,
        player: &Participant,
        tick: u32,
        now: Instant,
    ) -> Decision {
        let settings = &battle.parameters;
        let position = player.tank.position.xz();
        let (visible, minimap) = battle.project_visibility(player);
        let enemies = || {
            battle.players.values().filter(|other| {
                other.team != player.team && other.ready && !other.observer && other.tank.health > 0
            })
        };
        let location = |enemy: &Participant| {
            let entity = enemy.vehicle.entity_id;
            if visible.contains(&entity) {
                Some(enemy.tank.position.xz())
            } else {
                minimap.get(&entity).map(|contact| {
                    let [x, z] = contact.position;
                    Vec2::new(f32::from(x), f32::from(z))
                })
            }
        };
        let best_contact = || {
            enemies()
                .filter_map(|enemy| {
                    let entity = enemy.vehicle.entity_id;
                    let point = location(enemy)?;
                    let distance = point.distance(position);
                    Some((entity, point, distance))
                })
                .filter(|&(entity, _, _)| {
                    self.deferred
                        .is_none_or(|(deferred, until)| entity != deferred || tick >= until)
                })
                .min_by(|(left, _, a), (right, _, b)| a.total_cmp(b).then(left.cmp(right)))
        };
        let focus_enemy = self
            .focus
            .as_ref()
            .and_then(|focus| enemies().find(|enemy| enemy.vehicle.entity_id == focus.entity));
        if focus_enemy.is_none() {
            self.focus = best_contact().map(|(entity, last_position, closest)| Focus {
                entity,
                last_position,
                closest,
                last_progress: tick,
            });
        }

        if let Some(focus) = &mut self.focus
            && let Some(enemy) = enemies().find(|enemy| enemy.vehicle.entity_id == focus.entity)
        {
            let contact = location(enemy);
            if let Some(point) = contact {
                focus.last_position = point;
            }
            let stalled = tick.saturating_sub(focus.last_progress) >= settings.bot_focus_ticks;
            if visible.contains(&focus.entity)
                && let Some(decision) = battle.bot_engagement(id, &player.tank, enemy, now)
                && (!stalled || decision.aligned)
            {
                if decision.aligned {
                    focus.last_progress = tick;
                }
                self.progress = None;
                self.detour_side = None;
                self.reverse_until = 0;
                return decision;
            }
            let distance = focus.last_position.distance(position);
            if distance + settings.bot_progress_metres < focus.closest {
                focus.closest = distance;
                focus.last_progress = tick;
            }
            let lost = contact.is_none() && distance <= settings.bot_waypoint_metres;
            let stalled = tick.saturating_sub(focus.last_progress) >= settings.bot_focus_ticks;
            if !lost && !stalled {
                let entity = focus.entity;
                let goal = focus.last_position;
                self.patrol_started = None;
                return Decision {
                    target: Some(entity),
                    drive: self.navigate(battle, id, &player.tank, goal, tick),
                    outcome: "pursuing",
                    ..Decision::default()
                };
            }
            self.deferred = Some((focus.entity, tick.saturating_add(settings.bot_focus_ticks)));
            self.focus = None;
        }

        if enemies().next().is_none() {
            return Decision {
                drive: stop(),
                outcome: "no_enemies",
                ..Decision::default()
            };
        }
        let mut goal = patrol_point(&battle.map, player.team, self.patrol);
        let started = *self.patrol_started.get_or_insert(tick);
        if goal.distance(position) <= settings.bot_waypoint_metres
            || tick.saturating_sub(started) >= settings.bot_focus_ticks
        {
            self.patrol = (self.patrol + 1) % 10;
            self.patrol_started = Some(tick);
            goal = patrol_point(&battle.map, player.team, self.patrol);
        }
        Decision {
            drive: self.navigate(battle, id, &player.tank, goal, tick),
            outcome: "searching",
            ..Decision::default()
        }
    }

    fn navigate(
        &mut self,
        battle: &Battle,
        id: ParticipantId,
        tank: &Tank,
        goal: Vec2,
        tick: u32,
    ) -> DriveInput {
        let settings = &battle.parameters;
        let position = tank.position.xz();
        let delta = goal - position;
        let heading = delta.x.atan2(delta.y);
        let probe = settings.bot_probe_metres;
        let clear = |heading, distance| battle.bot_heading_clear(id, tank, heading, distance);
        let reverse = |side| {
            if clear(tank.yaw + PI, probe) {
                DriveInput {
                    throttle: Throttle::Reverse,
                    speed: DriveSpeed::Half,
                    ..DriveInput::default()
                }
            } else {
                turn(side * FRAC_PI_4, settings.bot_steering_radians)
            }
        };
        if tick < self.reverse_until {
            return reverse(self.detour_side.unwrap_or(1.0));
        }
        let (previous, last_progress) = *self.progress.get_or_insert((position, tick));
        if previous.distance(position) >= settings.bot_progress_metres {
            self.progress = Some((position, tick));
        } else if tick.saturating_sub(last_progress) >= settings.bot_stuck_ticks {
            self.detour_side = Some(-self.detour_side.unwrap_or(1.0));
            self.reverse_until = tick.saturating_add(settings.bot_reverse_ticks);
            self.progress = Some((position, self.reverse_until));
            if tick < self.reverse_until {
                return reverse(self.detour_side.unwrap_or(1.0));
            }
        }
        let distance = probe.min(delta.length());
        if clear(heading, distance) {
            self.detour_side = None;
            return steer(angle(heading - tank.yaw), settings);
        }
        let first = self.detour_side.unwrap_or(1.0);
        for side in [first, -first] {
            for steps in [1.0, 2.0, 3.0] {
                let alternate = heading + side * steps * FRAC_PI_4;
                if clear(alternate, probe) {
                    self.detour_side = Some(side);
                    return steer(angle(alternate - tank.yaw), settings);
                }
            }
        }
        reverse(first)
    }
}

fn engagement(
    battle: &Battle,
    id: ParticipantId,
    tank: &Tank,
    target: u32,
    point: Vec3,
    now: Instant,
) -> Option<Decision> {
    let settings = &battle.parameters;
    let (yaw, pitch) = tank.target_angles(point)?;
    if let Some([min, max]) = tank.performance.as_ref()?.gun.yaw_limits {
        let center = (min + max) * 0.5;
        let error = angle(yaw - center);
        if error.abs() > (max - min) * 0.5 + settings.bot_fire_alignment_radians {
            return Some(Decision {
                target: Some(target),
                aim: Some(point),
                drive: turn(error, settings.bot_steering_radians.min((max - min) * 0.5)),
                outcome: "turning_to_aim",
                ..Decision::default()
            });
        }
    }
    let (min_pitch, max_pitch) = tank.gun_pitch_limits(yaw)?;
    if pitch < min_pitch - settings.bot_fire_alignment_radians
        || pitch > max_pitch + settings.bot_fire_alignment_radians
    {
        return None;
    }
    let [actual_yaw, actual_pitch] = tank.gun_angles();
    let aligned = angle(actual_yaw - yaw).abs() <= settings.bot_fire_alignment_radians
        && (actual_pitch - pitch).abs() <= settings.bot_fire_alignment_radians;
    let stopped = battle.physics.bot_motion(id).is_some_and(|(speed, turn)| {
        speed <= settings.bot_fire_speed_mps && turn <= settings.bot_fire_turn_radians_per_second
    });
    let shell = tank.shell_settings()[0];
    let (_, _, loaded) = tank
        .rounds()
        .find(|&(kind, stock, _)| kind == shell && stock > 0)?;
    Some(Decision {
        target: Some(target),
        drive: stop(),
        aim: Some(point),
        fire: aligned
            && stopped
            && loaded != 0
            && tank.reload_timers()[0].is_none_or(|timer| now >= timer.deadline),
        aligned,
        outcome: "engaging",
    })
}

fn stop() -> DriveInput {
    DriveInput {
        brake: true,
        ..DriveInput::default()
    }
}

fn turn(error: f32, tolerance: f32) -> DriveInput {
    let steering = if error > tolerance {
        Steering::Right
    } else if error < -tolerance {
        Steering::Left
    } else {
        Steering::Straight
    };
    DriveInput {
        steering,
        ..DriveInput::default()
    }
}

fn steer(error: f32, settings: &BattleParameters) -> DriveInput {
    let steering = turn(error, settings.bot_steering_radians).steering;
    let throttle = if error.abs() <= FRAC_PI_4 {
        Throttle::Forward
    } else {
        Throttle::Neutral
    };
    DriveInput {
        throttle,
        steering,
        speed: DriveSpeed::Half,
        ..DriveInput::default()
    }
}

fn patrol_point(map: &ArenaMap, team: u8, step: u8) -> Vec2 {
    if step == 0 {
        return if team == 1 {
            map.spawns[1]
        } else {
            map.spawns[0]
        };
    }
    let index = step - 1;
    let row = index / 3;
    let column = if row.is_multiple_of(2) {
        index % 3
    } else {
        2 - index % 3
    };
    let ratio = Vec2::new(f32::from(column + 1), f32::from(row + 1)) * 0.25;
    map.bounds[0] + (map.bounds[1] - map.bounds[0]) * ratio
}
