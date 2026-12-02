use std::collections::BTreeMap;
use std::f32::consts::{FRAC_PI_4, PI, TAU};

use glam::{EulerRot, Quat, Vec2, Vec3, Vec3Swizzles};
mod artillery;
mod drive;
pub(crate) use drive::{DriveInput, DriveSpeed, Steering, Throttle};

mod engagement;
use engagement::engage;
pub(crate) use engagement::{ShotChoice, ShotIntent};

mod observations;
mod settings;
mod teamwork;
pub(crate) use teamwork::TeamView;

pub(crate) use observations::*;
pub(crate) use settings::Settings;

#[derive(Default)]
pub(crate) struct Controller {
    focus: Option<Focus>,
    regrouping: bool,
    track_shots: std::collections::BTreeSet<u32>,
    deferred: BTreeMap<u32, u32>,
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

impl Focus {
    fn observed(entity: u32, position: Vec2, distance: f32, tick: u32) -> Self {
        Self {
            entity,
            last_position: position,
            closest: distance,
            last_progress: tick,
        }
    }

    fn update_progress(&mut self, distance: f32, tick: u32, settings: &Settings) {
        if distance + settings.progress < self.closest {
            self.closest = distance;
            self.last_progress = tick;
        }
    }

    fn stalled(&self, tick: u32, settings: &Settings) -> bool {
        tick.saturating_sub(self.last_progress) >= settings.focus_ticks
    }
}

pub(crate) struct Decision {
    pub drive: DriveInput,
    pub aim: Option<Vec3>,
    pub fire: bool,
    pub select_shell: Option<i32>,
    pub shot: Option<ShotChoice>,
    pub target: Option<u32>,
    pub outcome: &'static str,
}

impl Decision {
    fn drive(drive: DriveInput, target: Option<u32>, outcome: &'static str) -> Self {
        Self {
            drive,
            aim: None,
            fire: false,
            select_shell: None,
            shot: None,
            target,
            outcome,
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
    fn height_at(&self, position: Vec2) -> Option<f32>;
    fn path_clear(&self, start: Vec2, end: Vec2, max_grade: f32, half_width: f32) -> bool;
    fn shot_clear(&self, start: Vec3, end: Vec3) -> bool;
}

struct Scene<'a> {
    env: &'a Environment<'a>,
    position: Vec2,
    yaw: f32,
    poses: &'a Poses,
    allies: Vec<&'a Pose>,
}

impl Controller {
    pub(crate) fn target(&self) -> Option<u32> {
        self.focus.as_ref().map(|focus| focus.entity)
    }

    pub(crate) fn track_shot_fired(&mut self, target: u32) {
        self.track_shots.insert(target);
    }

    pub fn decide(
        &mut self,
        env: &Environment<'_>,
        state: &State,
        poses: &Poses,
    ) -> Option<Decision> {
        let own = poses.own.as_ref()?;
        let vehicle = state.own.as_ref()?;
        if !state.active || vehicle.health <= 0 {
            return None;
        }
        let team = state.active_team(own.vehicle)?;
        let scene = Scene {
            env,
            position: own.position?.xz(),
            yaw: own.yaw,
            poses,
            allies: poses
                .visible
                .iter()
                .filter(|pose| state.active_team(pose.vehicle) == Some(team))
                .collect(),
        };
        let settings = env.settings;
        let tick = poses.tick;
        self.deferred.retain(|_, until| tick < *until);
        if state
            .roster
            .iter()
            .filter(|r| r.team != team && r.ready && !r.observer)
            .all(|r| state.destroyed(r.vehicle))
        {
            self.focus = None;
            return Some(Decision::drive(stop(), None, "no_enemies"));
        }
        let regroup_radius = if self.regrouping {
            settings.ally_distance * 0.5
        } else {
            settings.ally_distance
        };
        if !env.loadout.artillery
            && let Some(ally) = state.nearest_ally(poses, team, own.vehicle, scene.position)
            && ally.distance(scene.position) > regroup_radius
        {
            self.regrouping = true;
            self.focus = None;
            return Some(Decision::drive(
                self.navigate(&scene, ally),
                None,
                "regrouping",
            ));
        }
        self.regrouping = false;

        let targets = state.targets(poses, team, self.target());
        let mut remembered = self.focus.take().filter(|focus| {
            state
                .active_team(focus.entity)
                .is_some_and(|other| other != team)
                && !state.destroyed(focus.entity)
        });
        for target in targets {
            if self.deferred.contains_key(&target.entity) {
                continue;
            }
            let distance = target.position.distance(scene.position);
            let mut focus = remembered
                .take_if(|focus| focus.entity == target.entity)
                .unwrap_or_else(|| Focus::observed(target.entity, target.position, distance, tick));
            focus.last_position = target.position;
            focus.update_progress(distance, tick, settings);
            let stalled = focus.stalled(tick, settings);
            let minimap_pose = if env.loadout.artillery && target.visible.is_none() {
                artillery::minimap_target(env.map, target.entity, target.position)
            } else {
                None
            };
            let visible = target.visible;
            if let Some(pose) = visible.map(|(pose, _)| pose).or(minimap_pose.as_ref())
                && let Some((decision, aligned)) = engage(
                    &scene,
                    own,
                    vehicle,
                    pose,
                    visible.map(|(_, contact)| contact),
                    self.track_shots.contains(&target.entity),
                )
                && (!stalled || aligned)
            {
                if aligned {
                    focus.last_progress = tick;
                }
                self.focus = Some(focus);
                self.progress = None;
                self.detour_side = None;
                self.reverse_until = 0;
                return Some(decision);
            }
            if stalled {
                self.deferred
                    .insert(target.entity, tick.saturating_add(settings.focus_ticks));
                continue;
            }
            if !env.loadout.artillery
                && distance <= settings.pursuit
                && (visible.is_some() || distance > settings.waypoint)
            {
                self.focus = Some(focus);
                self.patrol_started = None;
                return Some(Decision::drive(
                    self.navigate(&scene, target.position),
                    Some(target.entity),
                    "pursuing",
                ));
            }
            if let Some((pose, _)) = visible
                && env.loadout.shell_ranges.iter().any(|round| {
                    vehicle.available_shells.contains(&round.shell) && distance <= round.metres
                })
            {
                if !pose.shot_options_evaluated {
                    self.focus = Some(focus);
                    return Some(Decision::drive(
                        stop(),
                        Some(target.entity),
                        "assessing_armor",
                    ));
                }
                // Rotate inspections after an obstructed assessment. A new viewpoint can expose the target again.
                const OBSTRUCTED_RECHECK_TICKS: u32 = 10;
                self.deferred
                    .insert(target.entity, tick.saturating_add(OBSTRUCTED_RECHECK_TICKS));
            }
        }
        if env.loadout.artillery {
            return Some(Decision::drive(stop(), None, "holding_artillery"));
        }
        if let Some(mut focus) = remembered {
            let distance = scene.position.distance(focus.last_position);
            focus.update_progress(distance, tick, settings);
            if distance > settings.waypoint
                && distance <= settings.pursuit
                && !focus.stalled(tick, settings)
            {
                let (entity, point) = (focus.entity, focus.last_position);
                self.focus = Some(focus);
                return Some(Decision::drive(
                    self.navigate(&scene, point),
                    Some(entity),
                    "pursuing",
                ));
            }
            self.deferred
                .insert(focus.entity, tick.saturating_add(settings.focus_ticks));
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

    fn navigate(&mut self, scene: &Scene<'_>, goal: Vec2) -> DriveInput {
        let settings = scene.env.settings;
        let tick = scene.poses.tick;
        let delta = goal - scene.position;
        let heading = delta.x.atan2(delta.y);
        let probe = settings.probe;
        let clear = |heading, distance| scene.heading_clear(heading, distance);
        let reverse = |side| {
            if clear(scene.yaw + PI, probe) {
                DriveInput {
                    throttle: Throttle::Reverse,
                    speed: DriveSpeed::Half,
                    ..DriveInput::default()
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
    fn shot_clear(&self, start: Vec3, end: Vec3) -> bool {
        let travel = end - start;
        let length_squared = travel.length_squared();
        if !length_squared.is_finite() || length_squared <= f32::EPSILON {
            return false;
        }
        let blocked = self.allies.iter().any(|ally| {
            let radius = ally.track_half_width;
            radius > 0.0
                && ally
                    .aim_points
                    .iter()
                    .chain(ally.position.as_ref())
                    .any(|&center| {
                        let fraction =
                            ((center - start).dot(travel) / length_squared).clamp(0.0, 1.0);
                        center.distance_squared(start + fraction * travel) <= radius * radius
                    })
        });
        !blocked && self.env.map.shot_clear(start, end)
    }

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
                    let offset = point.xz() - self.position;
                    let along = offset.dot(direction);
                    along > 0.0
                        && along < distance
                        && offset.perp_dot(direction).abs() < width * 2.0
                })
    }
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

fn steer(error: f32, tolerance: f32) -> DriveInput {
    let throttle = if error.abs() <= FRAC_PI_4 {
        Throttle::Forward
    } else {
        Throttle::Neutral
    };
    DriveInput {
        throttle,
        speed: DriveSpeed::Half,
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

fn angle(radians: f32) -> f32 {
    (radians + PI).rem_euclid(TAU) - PI
}

#[cfg(test)]
mod tests;
