use std::time::Instant;

use glam::Vec3;
use wot_battles::contract::bots::DriveInput;

use crate::domain::{Controller, Environment, Geometry, Layout, Loadout, Poses, Settings, State};

mod metrics;
pub(crate) use metrics::Metrics;

pub(crate) struct Assignment {
    pub map: (i32, String),
    pub layout: Layout,
    pub loadout: Loadout,
    pub state: State,
}

pub(crate) enum Action {
    Drive(DriveInput),
    Aim(Vec3),
    Fire,
}

impl Action {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Drive(_) => "drive",
            Self::Aim(_) => "aim_world",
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

pub(crate) struct Bot {
    pub assignment: Assignment,
    controller: Controller,
    previous_drive: Option<DriveInput>,
    previous_aim: Option<Vec3>,
    request_id: u64,
}

impl Bot {
    pub(crate) fn new(assignment: Assignment) -> Self {
        Self {
            assignment,
            controller: Controller::default(),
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
        let started = Instant::now();
        let span = tracing::debug_span!(
            "bot.decide",
            ddd.bounded_context.name = "bot_controller",
            input.battle.id = battle,
            input.entity_id = bot,
            input.arena.tick = poses.tick,
            output.target.entity_id = tracing::field::Empty,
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
            let Some(decision) = decision else {
                span.record("output.outcome", "idle");
                return;
            };
            span.record("output.target.entity_id", decision.target);
            span.record("output.outcome", decision.outcome);
            let actions = [
                (Some(decision.drive) != self.previous_drive)
                    .then_some(Action::Drive(decision.drive)),
                decision
                    .aim
                    .filter(|aim| Some(*aim) != self.previous_aim)
                    .map(Action::Aim),
                decision.fire.then_some(Action::Fire),
            ];
            for action in actions.into_iter().flatten() {
                let Some(request) = self.request_id.checked_add(1) else {
                    return;
                };
                let (drive, aim) = match &action {
                    Action::Drive(drive) => (Some(*drive), None),
                    Action::Aim(aim) => (None, Some(*aim)),
                    Action::Fire => (None, None),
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
                if let Some(drive) = drive {
                    self.previous_drive = Some(drive);
                }
                if let Some(aim) = aim {
                    self.previous_aim = Some(aim);
                }
            }
        });
    }

    pub(crate) fn retry_inputs(&mut self) {
        self.previous_drive = None;
        self.previous_aim = None;
    }
}
