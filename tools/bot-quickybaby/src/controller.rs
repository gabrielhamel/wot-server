use std::{
    collections::HashMap,
    f32::consts::{FRAC_PI_4, PI, TAU},
};

use glam::{EulerRot, Quat, Vec2, Vec3, Vec3Swizzles};
use wot_battles::contract::{BattleParameters, bots::BotMap};
use wot_bot_protocol::{
    Drive, DriveSpeed, Loadout, OwnVehicle, PitchLimit, Pose, Poses, RoundPhase, State, Steering,
    Throttle, Vector3, command::Action,
};

#[derive(Default)]
pub(crate) struct Controller {
    focus: Option<Focus>,
    deferred: Option<(u32, u32)>,
    patrol: u8,
    patrol_started: Option<u32>,
    progress: Option<(Vec2, u32)>,
    reverse_until: u32,
    detour_side: Option<f32>,
}

struct Focus {
    entity: u32,
    last_position: Vec2,
    closest: f32,
    last_progress: u32,
}

pub(crate) struct Decision {
    pub drive: Drive,
    pub aim: Option<Vector3>,
    pub fire: bool,
    pub target: Option<u32>,
    pub outcome: &'static str,
}

impl Decision {
    fn drive(drive: Drive, target: Option<u32>, outcome: &'static str) -> Self {
        Self {
            drive,
            aim: None,
            fire: false,
            target,
            outcome,
        }
    }

    pub fn into_actions(self, previous_drive: Option<Drive>) -> impl Iterator<Item = Action> {
        [
            (Some(self.drive) != previous_drive).then_some(Action::Drive(self.drive)),
            self.aim.map(Action::AimWorld),
            self.fire
                .then_some(Action::Fire(wot_bot_protocol::Empty {})),
        ]
        .into_iter()
        .flatten()
    }
}

pub(crate) struct Settings {
    probe: f32,
    max_grade: f32,
    waypoint: f32,
    stuck_ticks: u32,
    reverse_ticks: u32,
    focus_ticks: u32,
    progress: f32,
    steering: f32,
    alignment: f32,
    fire_speed: f32,
    fire_turn: f32,
}

impl Settings {
    pub fn from_parameters(values: &HashMap<String, f64>) -> Self {
        let get = |key| {
            BattleParameters::definitions()
                .iter()
                .find(|definition| definition.key == key)
                .map_or(0.0, |definition| {
                    values
                        .get(key)
                        .copied()
                        .filter(|value| (definition.min..=definition.max).contains(value))
                        .unwrap_or(definition.default)
                })
        };
        Self {
            probe: get("bot_probe_metres") as f32,
            max_grade: get("bot_max_grade") as f32,
            waypoint: get("bot_waypoint_metres") as f32,
            stuck_ticks: get("bot_stuck_ticks") as u32,
            reverse_ticks: get("bot_reverse_ticks") as u32,
            focus_ticks: get("bot_focus_ticks") as u32,
            progress: get("bot_progress_metres") as f32,
            steering: get("bot_steering_radians") as f32,
            alignment: get("bot_fire_alignment_radians") as f32,
            fire_speed: get("bot_fire_speed_mps") as f32,
            fire_turn: get("bot_fire_turn_radians_per_second") as f32,
        }
    }
}

pub(crate) struct Layout {
    pub bounds: [Vec2; 2],
    pub spawns: [Vec2; 2],
}

pub(crate) struct Environment<'a> {
    pub settings: &'a Settings,
    pub layout: &'a Layout,
    pub map: &'a dyn Geometry,
    pub loadout: &'a Loadout,
}

pub(crate) trait Geometry {
    fn path_clear(&self, start: Vec2, end: Vec2, max_grade: f32, half_width: f32) -> bool;
    fn shot_clear(&self, start: Vec3, end: Vec3) -> bool;
}

impl Geometry for BotMap {
    fn path_clear(&self, start: Vec2, end: Vec2, max_grade: f32, half_width: f32) -> bool {
        self.path_clear(start, end, max_grade, half_width)
    }

    fn shot_clear(&self, start: Vec3, end: Vec3) -> bool {
        self.shot_clear(start, end)
    }
}

struct Scene<'a> {
    env: &'a Environment<'a>,
    position: Vec2,
    yaw: f32,
    poses: &'a Poses,
}

impl Controller {
    pub fn decide(
        &mut self,
        env: &Environment<'_>,
        state: &State,
        poses: &Poses,
    ) -> Option<Decision> {
        let own = poses.own.as_ref()?;
        let vehicle = state.own.as_ref()?;
        if state.phase != RoundPhase::Active as i32 || vehicle.health <= 0 {
            return None;
        }
        let team = state
            .roster
            .iter()
            .find(|row| row.vehicle == own.vehicle)?
            .team;
        let scene = Scene {
            env,
            position: vec(own.position?).xz(),
            yaw: own.yaw,
            poses,
        };
        let settings = env.settings;
        let tick = poses.tick;
        let enemies = || {
            state
                .roster
                .iter()
                .filter(|row| row.team != team && row.ready && !row.observer)
        };
        let location = |entity| {
            if let Some(contact) = state
                .visible
                .iter()
                .find(|contact| contact.vehicle == entity)
            {
                if contact.health <= 0 {
                    return None;
                }
                if let Some(point) = poses
                    .visible
                    .iter()
                    .find(|pose| pose.vehicle == entity)
                    .and_then(|pose| pose.position)
                {
                    return Some(vec(point).xz());
                }
            }
            state
                .minimap
                .iter()
                .find(|contact| contact.vehicle == entity && contact.health > 0)
                .map(|contact| Vec2::new(contact.x_metres as f32, contact.z_metres as f32))
        };
        let destroyed = |entity| {
            state
                .visible
                .iter()
                .any(|contact| contact.vehicle == entity && contact.health <= 0)
                || state
                    .minimap
                    .iter()
                    .any(|contact| contact.vehicle == entity && contact.health <= 0)
        };
        if self.focus.as_ref().is_some_and(|focus| {
            destroyed(focus.entity) || !enemies().any(|row| row.vehicle == focus.entity)
        }) {
            self.focus = None;
        }
        if self.focus.is_none() {
            self.focus = enemies()
                .filter_map(|row| {
                    let last_position = location(row.vehicle)?;
                    let closest = last_position.distance(scene.position);
                    (!self
                        .deferred
                        .is_some_and(|(id, until)| id == row.vehicle && tick < until))
                    .then_some(Focus {
                        entity: row.vehicle,
                        last_position,
                        closest,
                        last_progress: tick,
                    })
                })
                .min_by(|a, b| {
                    a.closest
                        .total_cmp(&b.closest)
                        .then(a.entity.cmp(&b.entity))
                });
        }
        if let Some(focus) = &mut self.focus {
            let contact = location(focus.entity);
            if let Some(point) = contact {
                focus.last_position = point;
            }
            let stalled = tick.saturating_sub(focus.last_progress) >= settings.focus_ticks;
            if state
                .visible
                .iter()
                .any(|contact| contact.vehicle == focus.entity && contact.health > 0)
                && let Some(target) = poses
                    .visible
                    .iter()
                    .find(|pose| pose.vehicle == focus.entity)
                && let Some((decision, aligned)) = engage(&scene, own, vehicle, target)
                && (!stalled || aligned)
            {
                if aligned {
                    focus.last_progress = tick;
                }
                self.progress = None;
                self.detour_side = None;
                self.reverse_until = 0;
                return Some(decision);
            }
            let distance = focus.last_position.distance(scene.position);
            if distance + settings.progress < focus.closest {
                focus.closest = distance;
                focus.last_progress = tick;
            }
            let lost = contact.is_none() && distance <= settings.waypoint;
            let stalled = tick.saturating_sub(focus.last_progress) >= settings.focus_ticks;
            if !lost && !stalled {
                let (entity, goal) = (focus.entity, focus.last_position);
                self.patrol_started = None;
                return Some(Decision::drive(
                    self.navigate(&scene, goal),
                    Some(entity),
                    "pursuing",
                ));
            }
            self.deferred = Some((focus.entity, tick.saturating_add(settings.focus_ticks)));
            self.focus = None;
        }
        if enemies().all(|row| destroyed(row.vehicle)) {
            return Some(Decision::drive(stop(), None, "no_enemies"));
        }
        let mut goal = patrol_point(env.layout, team, self.patrol);
        let started = *self.patrol_started.get_or_insert(tick);
        if goal.distance(scene.position) <= settings.waypoint
            || tick.saturating_sub(started) >= settings.focus_ticks
        {
            self.patrol = (self.patrol + 1) % 10;
            self.patrol_started = Some(tick);
            goal = patrol_point(env.layout, team, self.patrol);
        }
        Some(Decision::drive(
            self.navigate(&scene, goal),
            None,
            "searching",
        ))
    }

    fn navigate(&mut self, scene: &Scene<'_>, goal: Vec2) -> Drive {
        let settings = scene.env.settings;
        let tick = scene.poses.tick;
        let delta = goal - scene.position;
        let heading = delta.x.atan2(delta.y);
        let probe = settings.probe;
        let clear = |heading, distance| scene.heading_clear(heading, distance);
        let reverse = |side| {
            if clear(scene.yaw + PI, probe) {
                Drive {
                    throttle: Throttle::Reverse.into(),
                    speed: DriveSpeed::Half.into(),
                    ..Drive::default()
                }
            } else {
                turn(side * FRAC_PI_4, settings.steering)
            }
        };
        if tick < self.reverse_until {
            return reverse(self.detour_side.unwrap_or(1.0));
        }
        let (previous, last_progress) = *self.progress.get_or_insert((scene.position, tick));
        if previous.distance(scene.position) >= settings.progress {
            self.progress = Some((scene.position, tick));
        } else if tick.saturating_sub(last_progress) >= settings.stuck_ticks {
            self.detour_side = Some(-self.detour_side.unwrap_or(1.0));
            self.reverse_until = tick.saturating_add(settings.reverse_ticks);
            self.progress = Some((scene.position, self.reverse_until));
            if tick < self.reverse_until {
                return reverse(self.detour_side.unwrap_or(1.0));
            }
        }
        if clear(heading, probe.min(delta.length())) {
            self.detour_side = None;
            return steer(angle(heading - scene.yaw), settings.steering);
        }
        let first = self.detour_side.unwrap_or(1.0);
        for side in [first, -first] {
            for steps in [1.0, 2.0, 3.0] {
                let alternate = heading + side * steps * FRAC_PI_4;
                if clear(alternate, probe) {
                    self.detour_side = Some(side);
                    return steer(angle(alternate - scene.yaw), settings.steering);
                }
            }
        }
        reverse(first)
    }
}

impl Scene<'_> {
    fn heading_clear(&self, heading: f32, distance: f32) -> bool {
        if distance <= f32::EPSILON {
            return true;
        }
        let (sin, cos) = heading.sin_cos();
        let direction = Vec2::new(sin, cos);
        let goal = self.position + direction * distance;
        let [min, max] = self.env.layout.bounds;
        let width = self.env.loadout.track_half_width;
        goal.cmpge(min).all()
            && goal.cmple(max).all()
            && self
                .env
                .map
                .path_clear(self.position, goal, self.env.settings.max_grade, width)
            && !self
                .poses
                .visible
                .iter()
                .filter_map(|pose| pose.position)
                .any(|point| {
                    let offset = vec(point).xz() - self.position;
                    let along = offset.dot(direction);
                    along > 0.0
                        && along < distance
                        && offset.perp_dot(direction).abs() < width * 2.0
                })
    }
}

fn engage(
    scene: &Scene<'_>,
    own: &Pose,
    vehicle: &OwnVehicle,
    target: &Pose,
) -> Option<(Decision, bool)> {
    if scene.poses.own_tipped {
        return None;
    }
    let origin = vec(scene.poses.own_shot_origin?);
    let loadout = scene.env.loadout;
    let shell = loadout
        .shell_ranges
        .iter()
        .find(|shell| shell.shell == vehicle.selected_shell)?;
    let settings = scene.env.settings;
    let own_position = vec(own.position?);
    let hull = Quat::from_euler(EulerRot::YXZ, own.yaw, own.pitch, own.roll);
    let pivot = vec(loadout.gun_pivot?);
    let shot_position = vec(loadout.shot_position?);
    target.aim_points.iter().copied().find_map(|point| {
        let world = vec(point);
        if origin.distance(world) > shell.metres || !scene.env.map.shot_clear(origin, world) {
            return None;
        }
        let from_pivot = hull.inverse() * (world - own_position) - pivot;
        let horizontal = from_pivot.xz().length();
        let yaw = if horizontal > f32::EPSILON {
            angle(
                from_pivot.x.atan2(from_pivot.z)
                    - (shot_position.x / horizontal).clamp(-1.0, 1.0).asin(),
            )
        } else {
            own.gun_yaw
        };
        if let (Some(min), Some(max)) = (loadout.gun_yaw_min, loadout.gun_yaw_max) {
            let error = angle(yaw - (min + max) * 0.5);
            if error.abs() > (max - min) * 0.5 + settings.alignment {
                return Some((
                    Decision {
                        aim: Some(point),
                        ..Decision::drive(
                            turn(error, settings.steering.min((max - min) * 0.5)),
                            Some(target.vehicle),
                            "turning_to_aim",
                        )
                    },
                    false,
                ));
            }
        }
        let from_gun = Quat::from_rotation_y(-yaw) * from_pivot - shot_position;
        let pitch = -wot_shared_kernel::projectile_elevation(
            from_gun.z.max(0.0),
            from_gun.y,
            shell.speed_mps,
            shell.gravity_mps2,
        );
        let revolution = yaw.rem_euclid(TAU) / TAU;
        let low = pitch_at(&loadout.gun_min_pitch, revolution);
        let high = pitch_at(&loadout.gun_max_pitch, revolution).max(low);
        if pitch < low - settings.alignment || pitch > high + settings.alignment {
            return None;
        }
        let aligned = angle(own.gun_yaw - yaw).abs() <= settings.alignment
            && (own.gun_pitch - pitch).abs() <= settings.alignment;
        let stopped = scene.poses.own_speed_mps <= settings.fire_speed
            && scene.poses.own_turn_radians_per_second <= settings.fire_turn;
        let loaded = vehicle
            .shells
            .iter()
            .any(|round| round.shell == shell.shell && round.remaining > 0 && round.loaded > 0);
        let ready = vehicle
            .reload_timers
            .first()
            .and_then(|timer| timer.ends_at_ms)
            .is_none_or(|deadline| u64::from(scene.poses.tick) * 100 >= deadline);
        Some((
            Decision {
                drive: stop(),
                aim: Some(point),
                fire: aligned && stopped && loaded && ready,
                target: Some(target.vehicle),
                outcome: "engaging",
            },
            aligned,
        ))
    })
}

fn pitch_at(points: &[PitchLimit], yaw: f32) -> f32 {
    for pair in points.windows(2) {
        if let [start, end] = pair
            && yaw <= end.yaw_fraction
        {
            let weight = ((yaw - start.yaw_fraction) / (end.yaw_fraction - start.yaw_fraction))
                .clamp(0.0, 1.0);
            return start.radians + (end.radians - start.radians) * weight;
        }
    }
    points.last().map_or(0.0, |point| point.radians)
}

fn stop() -> Drive {
    Drive {
        brake: true,
        ..Drive::default()
    }
}

fn turn(error: f32, tolerance: f32) -> Drive {
    let steering = if error > tolerance {
        Steering::Right
    } else if error < -tolerance {
        Steering::Left
    } else {
        Steering::Straight
    };
    Drive {
        steering: steering.into(),
        ..Drive::default()
    }
}

fn steer(error: f32, tolerance: f32) -> Drive {
    let throttle = if error.abs() <= FRAC_PI_4 {
        Throttle::Forward
    } else {
        Throttle::Neutral
    };
    Drive {
        throttle: throttle.into(),
        speed: DriveSpeed::Half.into(),
        ..turn(error, tolerance)
    }
}

fn patrol_point(layout: &Layout, team: u32, step: u8) -> Vec2 {
    if step == 0 {
        let [first, second] = layout.spawns;
        return if team == 1 { second } else { first };
    }
    let index = step - 1;
    let row = index / 3;
    let column = if row.is_multiple_of(2) {
        index % 3
    } else {
        2 - index % 3
    };
    let ratio = Vec2::new(f32::from(column + 1), f32::from(row + 1)) * 0.25;
    let [min, max] = layout.bounds;
    min + (max - min) * ratio
}

pub(crate) fn vec(value: Vector3) -> Vec3 {
    Vec3::new(value.x, value.y, value.z)
}

fn angle(radians: f32) -> f32 {
    (radians + PI).rem_euclid(TAU) - PI
}

#[cfg(test)]
mod tests;
