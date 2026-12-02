use std::time::{Duration, Instant};

use crate::domain::{DriveInput, ShotIntent};
use glam::{Vec2, Vec3, Vec3Swizzles};

use crate::domain::{Controller, Environment, Geometry, Layout, Loadout, Poses, Settings, State};

mod teamwork;
pub(crate) use teamwork::team_view;

mod metrics;
pub(crate) use metrics::Metrics;

pub(crate) struct Assignment {
    pub map: (i32, String),
    pub layout: Layout,
    pub loadout: Loadout,
    pub state: State,
}

pub(crate) const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub(crate) enum Action {
    InspectVehicle(u32),
    SelectShell(i32),
    Drive(DriveInput),
    Aim(Vec3),
    AimStrategic(Vec3),
    Fire,
}

impl Action {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::InspectVehicle(_) => "inspect_vehicle",
            Self::SelectShell(_) => "select_shell",
            Self::Drive(_) => "drive",
            Self::Aim(_) => "aim_world",
            Self::AimStrategic(_) => "aim_strategic",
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
    request: u64,
    sent: Instant,
    track_target: Option<u32>,
}

pub(crate) struct Bot {
    inspected: Option<(u32, u64)>,
    pending_gun: Option<PendingGunCommand>,
    pub assignment: Assignment,
    controller: Controller,
    last_pose: Option<(u32, Vec2)>,
    previous_drive: Option<(DriveInput, u64)>,
    previous_aim: Option<(Vec3, u64)>,
    request_id: u64,
}

impl Bot {
    pub(crate) fn new(assignment: Assignment) -> Self {
        Self {
            assignment,
            controller: Controller::default(),
            inspected: None,
            pending_gun: None,
            last_pose: None,
            previous_drive: None,
            previous_aim: None,
            request_id: 0,
        }
    }

    pub(crate) fn update(
        &mut self,
        (battle, bot): (u32, u32),
        map: &dyn Geometry,
        poses: Poses,
        settings: &Settings,
        metrics: &Metrics,
        mut send: impl FnMut(Command) -> bool,
    ) {
        if poses.own_tipped {
            self.previous_aim = None;
        }
        self.last_pose = poses
            .own
            .as_ref()
            .filter(|own| own.vehicle == bot)
            .and_then(|own| own.position)
            .map(|p| (poses.tick, p.xz()));
        let started = Instant::now();
        let span = tracing::debug_span!(
            "bot.decide",
            ddd.bounded_context.name = "bot_controller",
            input.battle.id = battle,
            input.entity_id = bot,
            input.arena.tick = poses.tick,
            input.bot.teammates = poses.teammates.positions.len(),
            input.bot.artillery = self.assignment.loadout.artillery,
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
            let inspect = decision
                .target
                .filter(|target| poses.visible.iter().any(|pose| pose.vehicle == *target))
                .unwrap_or(0);
            let gun_ready = self
                .pending_gun
                .as_ref()
                .is_none_or(|command| started.duration_since(command.sent) >= COMMAND_TIMEOUT);
            let actions = [
                (self.inspected.map_or(0, |(id, _)| id) != inspect)
                    .then_some(Action::InspectVehicle(inspect)),
                decision
                    .select_shell
                    .filter(|_| gun_ready)
                    .map(Action::SelectShell),
                (self.previous_drive.map(|(drive, _)| drive) != Some(decision.drive))
                    .then_some(Action::Drive(decision.drive)),
                decision
                    .aim
                    .filter(|aim| self.previous_aim.map(|(point, _)| point) != Some(*aim))
                    .map(|point| {
                        if self.assignment.loadout.artillery {
                            Action::AimStrategic(point)
                        } else {
                            Action::Aim(point)
                        }
                    }),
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
                    Action::Drive(drive) => self.previous_drive = Some((drive, request)),
                    Action::Aim(aim) | Action::AimStrategic(aim) => {
                        self.previous_aim = Some((aim, request))
                    }
                    Action::InspectVehicle(id) => self.inspected = Some((id, request)),
                    Action::SelectShell(_) | Action::Fire => {
                        let track_target = decision.target.filter(|_| {
                            matches!(action, Action::Fire)
                                && decision
                                    .shot
                                    .as_ref()
                                    .is_some_and(|shot| shot.intent == ShotIntent::Track)
                        });
                        self.pending_gun = Some(PendingGunCommand {
                            request,
                            sent: started,
                            track_target,
                        });
                    }
                }
            }
        });
    }

    pub(crate) fn command_result(&mut self, request: u64, outcome: &str) {
        if outcome != "accepted" {
            self.inspected.take_if(|(_, id)| *id == request);
            self.previous_drive.take_if(|(_, id)| *id == request);
            self.previous_aim.take_if(|(_, id)| *id == request);
        }
        if self
            .pending_gun
            .as_ref()
            .is_some_and(|gun| gun.request == request)
            && let Some(gun) = self.pending_gun.take()
            && outcome == "fired"
            && let Some(target) = gun.track_target
        {
            self.controller.track_shot_fired(target);
        }
    }
}

#[cfg(test)]
mod tests;
