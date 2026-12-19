use std::time::{Duration, Instant};

use crate::domain::{DriveInput, ObservedMotion, ShotIntent};
use glam::{Quat, Vec3};

use crate::domain::{Controller, Environment, Geometry, Layout, Loadout, Poses, Settings, State};

mod teamwork;
pub(crate) use teamwork::team_view;

mod metrics;
pub(crate) use metrics::Metrics;

pub(crate) struct Assignment {
    pub map_id: i32,
    pub layout: Layout,
    pub loadout: Loadout,
    pub state: State,
}

const GUN_FEEDBACK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub(crate) enum Action {
    SelectShell(i32),
    Drive(DriveInput),
    Aim(Vec3),
    AimStrategic { point: Vec3, relay_camera: bool },
    BindCamera(Option<u32>),
    MoveCamera(Vec3),
    ArcadeCamera(Vec3),
    Fire,
}

impl Action {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::SelectShell(_) => "select_shell",
            Self::Drive(_) => "drive",
            Self::Aim(_) => "aim_world",
            Self::AimStrategic { .. } => "aim_strategic",
            Self::BindCamera(_) => "bind_camera",
            Self::MoveCamera(_) => "move_camera",
            Self::ArcadeCamera(_) => "arcade_camera",
            Self::Fire => "fire",
        }
    }
}

pub(crate) struct Command {
    pub battle: u32,
    pub bot: u32,
    pub request: u64,
    pub action: Action,
}

struct PendingGunCommand {
    sent: Instant,
    waiting_for: GunFeedback,
}

enum GunFeedback {
    Shell(i32),
    Shot { track_target: Option<u32> },
}

#[derive(Clone, Copy)]
struct HullSample {
    tick: u32,
    position: Vec3,
    rotation: Quat,
}

impl HullSample {
    fn motion_since(self, previous: Self) -> Option<ObservedMotion> {
        let ticks = self
            .tick
            .checked_sub(previous.tick)
            .filter(|&ticks| ticks > 0)?;
        let seconds = ticks as f32 * 0.1;
        Some(ObservedMotion {
            speed_mps: self.position.distance(previous.position) / seconds,
            turn_radians_per_second: self.rotation.angle_between(previous.rotation) / seconds,
        })
    }
}

pub(crate) struct Bot {
    pending_gun: Option<PendingGunCommand>,
    pub assignment: Assignment,
    controller: Controller,
    last_hull: Option<HullSample>,
    previous_drive: Option<DriveInput>,
    previous_aim: Option<Vec3>,
    camera_detached: bool,
    previous_arcade: Option<Vec3>,
    request_id: u64,
}

impl Bot {
    pub(crate) fn new(assignment: Assignment) -> Self {
        Self {
            assignment,
            controller: Controller::default(),
            pending_gun: None,
            last_hull: None,
            previous_drive: None,
            previous_aim: None,
            camera_detached: false,
            previous_arcade: None,
            request_id: 0,
        }
    }

    pub(crate) fn observe_hull(&mut self, bot: u32, poses: &mut Poses) {
        let own_pose = poses.own.as_ref().filter(|own| own.vehicle == bot);
        if poses.aim_fixed {
            self.previous_aim = None;
        }
        let current = own_pose.and_then(|own| {
            let position = own.position?;
            let rotation = own.hull_rotation();
            (position.is_finite() && rotation.is_finite()).then_some(HullSample {
                tick: poses.tick,
                position,
                rotation,
            })
        });
        poses.motion = current
            .zip(self.last_hull)
            .and_then(|(current, previous)| current.motion_since(previous));
        if current
            .zip(self.last_hull)
            .is_none_or(|(current, last)| current.tick > last.tick)
        {
            self.last_hull = current;
        }
    }

    pub(crate) fn update(
        &mut self,
        (battle, bot): (u32, u32),
        map: &dyn Geometry,
        mut poses: Poses,
        settings: &Settings,
        metrics: &Metrics,
        mut send: impl FnMut(Command) -> bool,
    ) {
        self.observe_hull(bot, &mut poses);
        let started = Instant::now();
        let span = tracing::debug_span!(
            "bot.decide",
            ddd.bounded_context.name = "bot_controller",
            input.battle.id = battle,
            input.entity_id = bot,
            input.arena.tick = poses.tick,
            input.bot.teammates = poses.teammates.members,
            input.bot.artillery = self.assignment.loadout.artillery,
            input.bot.aim_fixed = poses.aim_fixed,
            input.bot.gun_locked = self.assignment.state.own.as_ref().map(|own| own.gun_locked),
            output.bot.crushing_scenery = tracing::field::Empty,
            output.bot.shot_intent = tracing::field::Empty,
            output.bot.cover_fragments = tracing::field::Empty,
            output.shell.compact_descr = tracing::field::Empty,
            output.bot.penetration_chance = tracing::field::Empty,
            output.target.entity_id = tracing::field::Empty,
            output.bot.focused_teammates = tracing::field::Empty,
            output.outcome = tracing::field::Empty
        );
        span.in_scope(|| {
            let env = Environment {
                settings,
                layout: &self.assignment.layout,
                map,
                loadout: &self.assignment.loadout,
            };
            let decision = self.controller.decide(&env, &self.assignment.state, &poses);
            metrics.decision(started.elapsed());
            span.record(
                "output.bot.crushing_scenery",
                decision.is_some() && self.controller.crushing_scenery(),
            );
            let Some(decision) = decision else {
                span.record("output.outcome", "idle");
                return;
            };
            span.record("output.target.entity_id", decision.target);
            if let Some(target) = decision.target {
                span.record(
                    "output.bot.focused_teammates",
                    poses.teammates.targets.get(&target).copied().unwrap_or(0),
                );
            }
            span.record("output.outcome", decision.outcome);
            if let Some(shot) = &decision.shot {
                span.record("output.bot.shot_intent", shot.intent.name());
                span.record("output.bot.cover_fragments", shot.cover_count);
                span.record("output.shell.compact_descr", shot.shell);
                span.record(
                    "output.bot.penetration_chance",
                    shot.penetration_chance.map(f64::from),
                );
            }
            let gun_ready = self
                .pending_gun
                .as_ref()
                .is_none_or(|command| started.duration_since(command.sent) >= GUN_FEEDBACK_TIMEOUT);
            let artillery = self.assignment.loadout.artillery;
            let relay_camera = self
                .assignment
                .state
                .roster
                .iter()
                .any(|entry| entry.observer);
            let aim = decision.aim.filter(|aim| self.previous_aim != Some(*aim));
            let camera = if artillery && !self.camera_detached && aim.is_some() {
                Some(Action::BindCamera(None))
            } else if self.camera_detached && decision.aim.is_none() && !poses.aim_fixed {
                Some(Action::BindCamera(Some(bot)))
            } else {
                None
            };
            let strategic =
                artillery && (decision.aim.is_some() || (self.camera_detached && poses.aim_fixed));
            let arcade = if relay_camera && !strategic {
                decision
                    .aim
                    .or_else(|| {
                        poses
                            .own
                            .as_ref()?
                            .gun_camera_point(&self.assignment.loadout)
                    })
                    .filter(|point| self.previous_arcade != Some(*point))
                    .map(Action::ArcadeCamera)
            } else {
                self.previous_arcade = None;
                None
            };
            let actions = [
                decision
                    .select_shell
                    .filter(|_| gun_ready)
                    .map(Action::SelectShell),
                (self.previous_drive != Some(decision.drive))
                    .then_some(Action::Drive(decision.drive)),
                camera,
                aim.filter(|_| artillery).map(Action::MoveCamera),
                aim.map(|point| {
                    if artillery {
                        Action::AimStrategic {
                            point,
                            relay_camera,
                        }
                    } else {
                        Action::Aim(point)
                    }
                }),
                arcade,
                (decision.fire && gun_ready && decision.select_shell.is_none())
                    .then_some(Action::Fire),
            ];
            for action in actions.into_iter().flatten() {
                let Some(request) = self.request_id.checked_add(1) else {
                    return;
                };
                if !send(Command {
                    battle,
                    bot,
                    request,
                    action,
                }) {
                    break;
                }
                self.request_id = request;
                match action {
                    Action::Drive(drive) => self.previous_drive = Some(drive),
                    Action::Aim(aim) | Action::AimStrategic { point: aim, .. } => {
                        self.previous_aim = Some(aim)
                    }
                    Action::BindCamera(vehicle) => {
                        self.camera_detached = vehicle.is_none();
                        self.previous_aim = None;
                    }
                    Action::MoveCamera(_) => {}
                    Action::ArcadeCamera(point) => self.previous_arcade = Some(point),
                    Action::SelectShell(shell) => {
                        self.pending_gun = Some(PendingGunCommand {
                            sent: started,
                            waiting_for: GunFeedback::Shell(shell),
                        });
                    }
                    Action::Fire => {
                        let track_target = decision.target.filter(|_| {
                            decision
                                .shot
                                .as_ref()
                                .is_some_and(|shot| shot.intent == ShotIntent::Track)
                        });
                        self.pending_gun = Some(PendingGunCommand {
                            sent: started,
                            waiting_for: GunFeedback::Shot { track_target },
                        });
                    }
                }
            }
        });
    }

    pub(crate) fn observe_state(&mut self, state: State) {
        if let Some(PendingGunCommand {
            waiting_for: GunFeedback::Shell(shell),
            ..
        }) = &self.pending_gun
            && state
                .own
                .as_ref()
                .is_some_and(|own| own.selected_shell == *shell)
        {
            self.pending_gun = None;
        }
        self.assignment.state = state;
    }

    pub(crate) fn observe_shot(&mut self) {
        if let Some(PendingGunCommand {
            waiting_for: GunFeedback::Shot { track_target },
            ..
        }) = self.pending_gun.as_ref()
        {
            if let Some(target) = track_target {
                self.controller.track_shot_fired(*target);
            }
            self.pending_gun = None;
        }
    }
}

#[cfg(test)]
mod tests;
