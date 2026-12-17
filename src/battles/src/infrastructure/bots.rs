use super::{
    worker::{BattleCommand, TracedCommand},
    *,
};
use crate::{
    application::{
        VehicleCommand, VehicleControl,
        bots::{
            BotAction, BotCommand, BotEvent, BotId, BotSeat, BotSnapshot, BotState, DriveSpeed,
            Steering, Throttle,
        },
    },
    domain::movement::{BRAKE, FORWARD, HALF_SPEED, LEFT, QUARTER_SPEED, REVERSE, RIGHT},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch};
use tracing::Span;

mod observations;

const COMMANDS_PER_CONTROLLER: usize = 16;
const RELIABLE_EVENTS: usize = 128;

#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
pub enum BotControlError {
    #[error("battle is unavailable")]
    BattleUnavailable,
    #[error("bot is unavailable")]
    BotUnavailable,
    #[error("bot already has a controller")]
    AlreadyControlled,
    #[error("bot command queue is full")]
    Full,
    #[error("bot control session is closed")]
    Closed,
}

impl From<BattleQueueError> for BotControlError {
    fn from(error: BattleQueueError) -> Self {
        match error {
            BattleQueueError::Full => Self::Full,
            BattleQueueError::Closed => Self::Closed,
        }
    }
}

#[derive(Clone)]
pub struct BotControl(
    pub(super) mpsc::WeakSender<TracedCommand>,
    pub(super) mpsc::WeakSender<(Span, BotInput)>,
);

impl BotControl {
    #[tracing::instrument(name = "battles.bot.list", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = battle,
        output.bots.count = tracing::field::Empty, output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    ))]
    pub async fn list(&self, battle: u32) -> Result<Vec<BotSeat>, BotControlError> {
        let (reply, result) = oneshot::channel();
        let outcome: Result<Vec<BotSeat>, _> = async {
            self.send(BattleCommand::ListBots { battle, reply })?;
            result.await.map_err(|_| BotControlError::Closed)?
        }
        .await;
        if let Ok(seats) = &outcome {
            Span::current().record("output.bots.count", seats.len());
        }
        record_result(&outcome, "listed");
        outcome
    }

    #[tracing::instrument(name = "battles.bot.attach", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = battle,
        input.entity_id = bot.0, output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    ))]
    pub async fn attach(&self, battle: u32, bot: BotId) -> Result<BotSession, BotControlError> {
        let (reply, result) = oneshot::channel();
        let outcome = async {
            self.send(BattleCommand::AttachBot { battle, bot, reply })?;
            let connection = result.await.map_err(|_| BotControlError::Closed)??;
            Ok(self.session(battle, bot, connection))
        }
        .await;
        record_result(&outcome, "attached");
        outcome
    }

    pub(super) fn session(&self, battle: u32, bot: BotId, connection: BotConnection) -> BotSession {
        BotSession {
            commands: BotCommands {
                sender: self.1.clone(),
                battle,
                bot,
                token: connection.token,
                delivery: connection.delivery,
                permits: Arc::new(Semaphore::new(COMMANDS_PER_CONTROLLER)),
            },
            reliable: connection.reliable,
            poses: connection.poses,
            last_sequence: 0,
        }
    }

    fn send(&self, command: BattleCommand) -> Result<(), BotControlError> {
        let sender = self.0.upgrade().ok_or(BotControlError::Closed)?;
        sender
            .try_send((Span::current(), command))
            .map_err(BattleQueueError::from)?;
        Ok(())
    }
}

pub struct BotSession {
    commands: BotCommands,
    reliable: mpsc::Receiver<BotDelivery>,
    poses: watch::Receiver<Option<Arc<BotDelivery>>>,
    last_sequence: u64,
}

#[derive(Clone)]
pub(super) struct BotCommands {
    sender: mpsc::WeakSender<(Span, BotInput)>,
    battle: u32,
    bot: BotId,
    token: Arc<()>,
    delivery: mpsc::WeakSender<BotDelivery>,
    permits: Arc<Semaphore>,
}

impl BotCommands {
    pub(super) fn try_command(&self, command: BotCommand) -> Result<(), BotControlError> {
        let span = tracing::info_span!(
            "battles.bot.command",
            ddd.bounded_context.name = "battles",
            input.battle.id = self.battle,
            input.entity_id = self.bot.0,
            input.request_id = command.request_id,
            input.bot.action = command.action.name(),
            output.outcome = tracing::field::Empty,
            otel.status_code = tracing::field::Empty
        );
        span.in_scope(|| {
            let result = (|| {
                if self
                    .delivery
                    .upgrade()
                    .is_none_or(|delivery| delivery.is_closed())
                {
                    return Err(BotControlError::Closed);
                }
                let sender = self.sender.upgrade().ok_or(BotControlError::Closed)?;
                let permit = self
                    .permits
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| BotControlError::Full)?;
                sender
                    .try_send((
                        span.clone(),
                        BotInput {
                            battle: self.battle,
                            bot: self.bot,
                            token: self.token.clone(),
                            command,
                            _permit: permit,
                        },
                    ))
                    .map_err(|error| BotControlError::from(BattleQueueError::from(error)))
            })();
            if result.is_err() {
                record_result(&result, "queued");
            }
            result
        })
    }
}

impl BotSession {
    /// Submit one input. A successful enqueue is followed by a command result on the stream.
    pub fn try_command(&self, command: BotCommand) -> Result<(), BotControlError> {
        self.commands.try_command(command)
    }

    pub(super) fn commands(&self) -> BotCommands {
        self.commands.clone()
    }

    /// Receive the snapshot first, then ordered results and observations until the session closes.
    pub async fn recv(&mut self) -> Option<BotEvent> {
        self.recv_traced().await.map(|(event, span)| {
            span.record("output.outcome", "delivered");
            event
        })
    }

    pub(super) async fn recv_traced(&mut self) -> Option<(BotEvent, Span)> {
        loop {
            tokio::select! {
                biased;
                message = self.reliable.recv() => {
                    let message = message?;
                    self.last_sequence = self.last_sequence.max(message.sequence);
                    return Some((message.event, message.span));
                }
                Ok(()) = self.poses.changed() => {
                    let message = self.poses.borrow_and_update().clone();
                    if let Some(message) = message.filter(|m| m.sequence > self.last_sequence) {
                        self.last_sequence = message.sequence;
                        return Some((message.event.clone(), message.span.clone()));
                    }
                }
            }
        }
    }
}

pub(super) struct BotInput {
    battle: u32,
    bot: BotId,
    token: Arc<()>,
    command: BotCommand,
    _permit: OwnedSemaphorePermit,
}

pub(super) struct BotConnection {
    token: Arc<()>,
    delivery: mpsc::WeakSender<BotDelivery>,
    reliable: mpsc::Receiver<BotDelivery>,
    poses: watch::Receiver<Option<Arc<BotDelivery>>>,
}

struct BotDelivery {
    sequence: u64,
    event: BotEvent,
    span: Span,
}

pub(super) struct BotPeer {
    token: Arc<()>,
    reliable: mpsc::Sender<BotDelivery>,
    poses: watch::Sender<Option<Arc<BotDelivery>>>,
    sequence: u64,
    last_request: Option<u64>,
    state: Option<BotState>,
    pub(super) scenery: scenery::SceneryView,
    pub(super) track_motion: Option<crate::application::bots::BotTrackMotion>,
    pub(super) engine_gear: Option<u8>,
    pub(super) phase_ends_at_ms: Option<u64>,
    stopped: bool,
    battle: u32,
    bot: BotId,
    started: Instant,
}

impl BotPeer {
    fn new(battle: u32, bot: BotId, started: Instant) -> (Self, BotConnection) {
        let (reliable, events) = mpsc::channel(RELIABLE_EVENTS);
        let delivery = reliable.downgrade();
        let (poses, frames) = watch::channel(None);
        let token = Arc::new(());
        (
            Self {
                token: token.clone(),
                reliable,
                poses,
                sequence: 0,
                last_request: None,
                state: None,
                scenery: Default::default(),
                track_motion: None,
                engine_gear: None,
                phase_ends_at_ms: None,
                stopped: false,
                battle,
                bot,
                started,
            },
            BotConnection {
                token,
                delivery,
                reliable: events,
                poses: frames,
            },
        )
    }

    pub(super) fn stop(&mut self) {
        self.stopped = true;
    }

    pub(super) fn closed(&self) -> bool {
        self.stopped || self.reliable.is_closed()
    }

    pub(super) fn tick(&self, now: Instant) -> u32 {
        battle_tick(self.started, now)
    }

    pub(super) fn send(&mut self, event: BotEvent) {
        if self.closed() {
            return;
        }
        let (kind, tick) = match &event {
            BotEvent::Snapshot(snapshot) => ("snapshot", snapshot.poses.tick),
            BotEvent::CommandResult { tick, .. } => ("command_result", *tick),
            BotEvent::State { tick, .. } => ("state", *tick),
            BotEvent::Poses(poses) => ("poses", poses.tick),
            BotEvent::Combat { tick, .. } => ("combat", *tick),
            BotEvent::SceneryChanged { tick, .. } => ("scenery_changed", *tick),
            BotEvent::BattleEnded { tick, .. } => ("battle_ended", *tick),
        };
        let request_id = match &event {
            BotEvent::CommandResult { request_id, .. } => Some(*request_id),
            _ => None,
        };
        let span = tracing::info_span!(
            "battles.bot.delivery",
            ddd.bounded_context.name = "battles",
            input.battle.id = self.battle,
            input.entity_id = self.bot.0,
            input.arena.tick = tick,
            input.bot.event = kind,
            input.request_id = request_id,
            input.feedback.other_vehicle = tracing::field::Empty,
            input.feedback.received = tracing::field::Empty,
            input.feedback.criticals = tracing::field::Empty,
            input.feedback.spotting = tracing::field::Empty,
            input.feedback.assisted_damage_hp = tracing::field::Empty,
            output.outcome = tracing::field::Empty,
            output.coalesced = tracing::field::Empty,
            otel.status_code = tracing::field::Empty
        );
        if let BotEvent::Combat { event, .. } = &event {
            use crate::application::bots::BotCombatEvent;
            match event {
                BotCombatEvent::CriticalHit {
                    vehicle,
                    received,
                    criticals,
                    ..
                } => {
                    span.record("input.feedback.other_vehicle", vehicle);
                    span.record("input.feedback.received", received);
                    span.record("input.feedback.criticals", criticals);
                }
                BotCombatEvent::FirstSpot { vehicle } => {
                    span.record("input.feedback.spotting", "first_spot");
                    span.record("input.feedback.other_vehicle", vehicle);
                }
                BotCombatEvent::SpottingAssist { vehicle, damage } => {
                    span.record("input.feedback.spotting", "spotting_assist");
                    span.record("input.feedback.other_vehicle", vehicle);
                    span.record("input.feedback.assisted_damage_hp", damage);
                }
                _ => {}
            }
        }
        self.sequence = self.sequence.saturating_add(1);
        let message = BotDelivery {
            sequence: self.sequence,
            event,
            span,
        };
        if matches!(message.event, BotEvent::Poses(_)) {
            self.poses.send_replace(Some(Arc::new(message)));
        } else if let Err(error) = self.reliable.try_send(message) {
            self.stopped = true;
            let message = error.into_inner();
            message.span.record("output.outcome", "delivery_failed");
            message.span.record("otel.status_code", "ERROR");
            message
                .span
                .in_scope(|| error!("Bot reliable event queue unavailable"));
        }
    }
}

fn record_result<T>(result: &Result<T, BotControlError>, success: &str) {
    let span = Span::current();
    let outcome = match result {
        Ok(_) => success,
        Err(BotControlError::BattleUnavailable) => "battle_unavailable",
        Err(BotControlError::BotUnavailable) => "bot_unavailable",
        Err(BotControlError::AlreadyControlled) => "already_controlled",
        Err(BotControlError::Full) => "queue_full",
        Err(BotControlError::Closed) => "closed",
    };
    span.record("output.outcome", outcome);
    if matches!(result, Err(BotControlError::Closed | BotControlError::Full)) {
        span.record("otel.status_code", "ERROR");
        error!(outcome, "Bot operation could not be queued");
    }
}

impl BattleSimulation {
    pub(super) fn list_bots(&self, battle: u32) -> Result<Vec<BotSeat>, BotControlError> {
        let battle = self
            .active
            .get(&battle)
            .ok_or(BotControlError::BattleUnavailable)?;
        let mut bots: Vec<_> = battle
            .players
            .values()
            .filter(|player| player.entry.is_none())
            .map(|player| BotSeat {
                id: BotId(player.vehicle.entity_id),
                name: player.name.clone(),
                team: player.team,
            })
            .collect();
        bots.sort_unstable_by_key(|bot| bot.id.0);
        Ok(bots)
    }

    pub(super) fn attach_bot(
        &mut self,
        delivery: &mut delivery::QueuedDelivery,
        battle_id: u32,
        bot: BotId,
        now: Instant,
    ) -> Result<BotConnection, BotControlError> {
        self.attach_bot_seat(delivery, battle_id, bot, now, false)
    }

    pub(super) fn attach_bot_seat(
        &mut self,
        delivery: &mut delivery::QueuedDelivery,
        battle_id: u32,
        bot: BotId,
        now: Instant,
        connector: bool,
    ) -> Result<BotConnection, BotControlError> {
        let battle = self
            .active
            .get_mut(&battle_id)
            .ok_or(BotControlError::BattleUnavailable)?;
        if battle.round.phase == RoundPhase::Finished {
            return Err(BotControlError::BattleUnavailable);
        }
        let id = ParticipantId::bot(bot.0);
        let viewer = battle
            .players
            .get_mut(&id)
            .filter(|player| player.entry.is_none())
            .ok_or(BotControlError::BotUnavailable)?;
        if viewer.connector_seat != connector || delivery.bot(id).is_some_and(|peer| !peer.closed())
        {
            return Err(BotControlError::AlreadyControlled);
        }
        let loadout = viewer
            .bot_loadout
            .clone()
            .ok_or(BotControlError::BotUnavailable)?;
        battle.reset_bot_controller(delivery, self.wire.as_deref(), id, true);
        let viewer = battle
            .players
            .get(&id)
            .ok_or(BotControlError::BotUnavailable)?;
        let (visible, minimap) = battle.project_visibility(viewer);
        if let Some(viewer) = battle.players.get_mut(&id) {
            viewer.last_gun_locked = viewer.tank.gun_lock_active();
            viewer.last_overturn_status = viewer.tank.recovery.status;
            viewer.last_fixed_aim = viewer.tank.fixed_aim();
            viewer.visible_vehicles = visible;
            viewer.minimap_positions = minimap;
        }
        let viewer = battle
            .players
            .get(&id)
            .ok_or(BotControlError::BotUnavailable)?;
        let (mut peer, connection) = BotPeer::new(battle_id, bot, battle.started_at);
        let tick = battle.ticks(now);
        peer.phase_ends_at_ms =
            wire::PeriodClock::at(&battle.round, tick, now).playing_deadline_ms();
        let state = battle.bot_state(viewer, peer.phase_ends_at_ms);
        peer.state = Some(state.clone());
        let poses = battle.bot_poses(viewer, &peer, tick);
        let destroyed_fragments = battle.visible_scenery(viewer, &mut peer.scenery, None);
        peer.send(BotEvent::Snapshot(Box::new(BotSnapshot {
            battle_id,
            bot_id: bot,
            map_id: battle.arena_type,
            destroyed_fragments,
            state,
            poses,
            loadout,
        })));
        delivery.bots.insert(id, peer);
        Ok(connection)
    }

    pub(super) fn apply_bot_input(
        &mut self,
        delivery: &mut delivery::QueuedDelivery,
        input: BotInput,
        now: Instant,
    ) {
        let request = Span::current();
        let id = ParticipantId::bot(input.bot.0);
        let Some(peer) = delivery
            .bot(id)
            .filter(|peer| !peer.closed() && Arc::ptr_eq(&peer.token, &input.token))
        else {
            request.record("output.outcome", "session_closed");
            return;
        };
        let tick = peer.tick(now);
        let mut leave = false;
        let outcome = if peer
            .last_request
            .is_some_and(|last| input.command.request_id <= last)
        {
            "stale_request"
        } else {
            peer.last_request = Some(input.command.request_id);
            let Some((battle, wire)) = self.active.get_mut(&input.battle).zip(self.wire.as_deref())
            else {
                request.record("output.outcome", "battle_unavailable");
                return;
            };
            let Some(player) = battle.players.get(&id) else {
                request.record("output.outcome", "bot_unavailable");
                return;
            };
            if let Some(command) = input.command.action.vehicle_control(id, player.avatar_id) {
                battle.control(delivery, wire, input.battle, command, now, &request)
            } else {
                leave = true;
                "left_arena"
            }
        };
        let outcome = command_result(input.command.action, outcome);
        request.record("output.outcome", outcome);
        if let Some(peer) = delivery.bot(id) {
            peer.send(BotEvent::CommandResult {
                request_id: input.command.request_id,
                tick,
                outcome,
            });
        }
        if leave {
            delivery.close_bot(id);
            self.remove_battle_participant(delivery, input.battle, id);
        }
    }

    pub(super) fn reap_bots(&mut self, delivery: &mut delivery::QueuedDelivery) {
        let mut closed = Vec::new();
        delivery.bots.retain(|&id, peer| {
            if peer.closed() {
                closed.push((peer.battle, id));
                false
            } else {
                true
            }
        });
        for (battle_id, id) in closed {
            if let Some(battle) = self.active.get_mut(&battle_id) {
                battle.reset_bot_controller(delivery, self.wire.as_deref(), id, false);
            }
        }
    }
}

impl Battle {
    fn reset_bot_controller(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: Option<&ArenaWire>,
        id: ParticipantId,
        entered: bool,
    ) {
        self.ramming_feedback.clear(id);
        let Some(player) = self.players.get_mut(&id) else {
            return;
        };
        player.entered = entered;
        player.last_view_range = None;
        player.visible_vehicles.clear();
        player.minimap_positions.clear();
        player.reset_bot_input();
        let vehicle = player.vehicle.entity_id;
        if player.remote_camera.take().is_some()
            && let Some(wire) = wire
        {
            self.end_driver_camera(delivery, wire, vehicle);
        }
    }
}

impl Participant {
    fn reset_bot_input(&mut self) {
        self.tank.drive(0);
        self.pending_drive = None;
        self.held_drive = None;
        self.server_marker = false;
        self.last_gun_marker = None;
        self.pending_marker = None;
        self.fire_roots.clear();
    }
}

pub(super) fn battle_tick(started: Instant, now: Instant) -> u32 {
    let ticks = now.saturating_duration_since(started).as_millis() / TICK.as_millis();
    u32::try_from(ticks).unwrap_or(u32::MAX)
}

fn command_result(action: BotAction, outcome: &'static str) -> &'static str {
    match (action, outcome) {
        (BotAction::Fire, "launched") => "fired",
        (
            _,
            "accepted"
            | "stale_request"
            | "left_arena"
            | "round_inactive"
            | "vehicle_unavailable"
            | "vehicle_overturned"
            | "barrel_under_water"
            | "invalid_aim"
            | "invalid_flags"
            | "auto_aim_active"
            | "strategic_aim_unavailable"
            | "gun_disabled"
            | "shell_selected"
            | "shell_queued"
            | "shell_change_started"
            | "shell_unavailable"
            | "manual_reload_unavailable"
            | "magazine_full"
            | "reload_started"
            | "reloading"
            | "empty",
        ) => outcome,
        _ => "unavailable",
    }
}

impl BotAction {
    fn name(self) -> &'static str {
        match self {
            Self::Drive(_) => "drive",
            Self::AimWorld(_) => "aim_world",
            Self::AimStrategic { .. } => "aim_strategic",
            Self::AimRelative(_) => "aim_relative",
            Self::AimAngles { .. } => "aim_angles",
            Self::Fire => "fire",
            Self::SelectShell(_) => "select_shell",
            Self::QueueShell(_) => "queue_shell",
            Self::Reload => "reload",
            Self::SetServerGunMarker(_) => "set_server_gun_marker",
            Self::LeaveBattle => "leave_battle",
        }
    }

    pub(super) fn vehicle_control(
        self,
        participant: ParticipantId,
        entity_id: u32,
    ) -> Option<VehicleControl> {
        let (command, argument_count) = match self {
            Self::Drive(input) => {
                let throttle = match input.throttle {
                    Throttle::Neutral => 0,
                    Throttle::Forward => FORWARD,
                    Throttle::Reverse => REVERSE,
                };
                let steer = match input.steering {
                    Steering::Straight => 0,
                    Steering::Left => LEFT,
                    Steering::Right => RIGHT,
                };
                let speed = match input.speed {
                    DriveSpeed::Full => 0,
                    DriveSpeed::Half => HALF_SPEED,
                    DriveSpeed::Quarter => QUARTER_SPEED,
                };
                (
                    VehicleCommand::Drive(
                        throttle | steer | speed | if input.brake { BRAKE } else { 0 },
                    ),
                    1,
                )
            }
            Self::AimWorld(point) => (VehicleCommand::AimWorld(point.into()), 1),
            Self::AimStrategic { point, zoom } => (
                VehicleCommand::AimStrategic {
                    point: point.into(),
                    zoom,
                },
                2,
            ),
            Self::AimRelative(offset) => (VehicleCommand::AimRelative(offset.into()), 1),
            Self::AimAngles { yaw, pitch } => (VehicleCommand::AimAngles { yaw, pitch }, 2),
            Self::Fire => (VehicleCommand::Shoot, 0),
            Self::SelectShell(value) => (VehicleCommand::ChangeSetting { setting: 0, value }, 2),
            Self::QueueShell(value) => (VehicleCommand::ChangeSetting { setting: 1, value }, 2),
            Self::Reload => (
                VehicleCommand::ChangeSetting {
                    setting: 17,
                    value: 0,
                },
                2,
            ),
            Self::SetServerGunMarker(enabled) => (VehicleCommand::SetServerMarker(enabled), 1),
            Self::LeaveBattle => return None,
        };
        Some(VehicleControl {
            participant,
            entity_id,
            method: self.name().into(),
            argument_count,
            command,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::bots::{BotPose, BotPoses};

    #[test]
    fn command_replies_expose_only_the_seats_own_outcome() {
        let bot = wot_screenplay::Actor::named("Bot controller").who_can(command_result);
        for reason in [
            "projectile_queue_full",
            "shell_ballistics_unavailable",
            "delivery_failed",
        ] {
            assert_eq!(
                bot.asks(|command_result| command_result(BotAction::Fire, reason)),
                "unavailable"
            );
        }
        let aim = BotAction::AimStrategic {
            point: [0.0; 3],
            zoom: 40,
        };
        assert_eq!(
            bot.asks(|command_result| command_result(aim, "accepted")),
            "accepted"
        );
        assert_eq!(
            bot.asks(|command_result| command_result(aim, "delivery_failed")),
            "unavailable"
        );
        assert_eq!(
            bot.asks(|command_result| command_result(BotAction::Fire, "launched")),
            "fired"
        );
    }

    #[tokio::test]
    async fn damage_feedback_reaches_the_bot_with_the_originating_trace() {
        use crate::application::{
            bots::BotCombatEvent,
            feedback::{DamageFeedback, DamageSource},
        };
        use crate::infrastructure::test_telemetry::*;

        let mut analyst = telemetry_analyst();
        let subscriber = analyst.attempts_to(listen_for("damage-feedback"));
        // The delivery callsite also runs on untraced test threads. Register both dispatches
        // so tracing checks the current subscriber instead of caching the first thread's choice.
        let _untraced = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
        let _subscriber = tracing::dispatcher::set_default(&subscriber);
        let (outbox, mut mercury) = mpsc::channel(1);
        let mut delivery = delivery::QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
        let bot = BotId(34);
        let participant = ParticipantId::bot(bot.0);
        let (peer, connection) = BotPeer::new(12, bot, Instant::now());
        delivery.bots.insert(participant, peer);
        let (worker, _) = mpsc::channel(1);
        let (commands, _) = mpsc::channel(1);
        let mut session =
            BotControl(worker.downgrade(), commands.downgrade()).session(12, bot, connection);

        let cause = tracing::info_span!("test.damage");
        for (source, received, reason) in [
            (DamageSource::Shot(Default::default()), true, 0),
            (DamageSource::Fire, false, 1),
            (DamageSource::Ramming, true, 2),
        ] {
            let feedback = DamageFeedback {
                count: 1,
                other_vehicle: 57,
                amount: 319,
                received,
                source,
            };
            cause
                .in_scope(|| delivery.send_damage_feedback(participant, feedback))
                .unwrap();
            let event = tokio::time::timeout(Duration::from_secs(1), session.recv())
                .await
                .unwrap()
                .unwrap();
            let BotEvent::Combat { event, .. } = event else {
                panic!("expected combat event");
            };
            assert_eq!(
                event,
                BotCombatEvent::Damage {
                    vehicle: if received { 0 } else { 57 },
                    damage: 319,
                    count: 1,
                    received,
                    reason
                }
            );
        }
        assert!(matches!(
            mercury.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        drop(cause);
        let spans = analyst.asks(finished_spans);
        let source = spans
            .iter()
            .find(|span| span.name == "test.damage")
            .unwrap();
        let deliveries: Vec<_> = spans
            .iter()
            .filter(|span| span.name == "battles.bot.delivery")
            .collect();
        assert_eq!(deliveries.len(), 3);
        for span in deliveries {
            assert_eq!(span.parent_span_id, source.span_context.span_id());
            assert_eq!(span.span_context.trace_id(), source.span_context.trace_id());
            for (key, value) in [
                ("ddd.bounded_context.name", "battles"),
                ("input.entity_id", "34"),
                ("input.battle.id", "12"),
                ("input.bot.event", "combat"),
                ("output.outcome", "delivered"),
            ] {
                assert!(
                    span.attributes
                        .iter()
                        .any(|field| field.key.as_str() == key && field.value.to_string() == value),
                    "missing {key}={value}"
                );
            }
        }
    }

    #[tokio::test]
    async fn pose_updates_coalesce_and_reliable_overflow_closes_the_session() {
        let now = Instant::now();
        let (mut peer, connection) = BotPeer::new(12, BotId(34), now);
        let (commands, mut inbox) = mpsc::channel(32);
        let (worker, _) = mpsc::channel(1);
        let mut bot = wot_screenplay::Actor::named("Bot controller").who_can(
            BotControl(worker.downgrade(), commands.downgrade()).session(12, BotId(34), connection),
        );
        let command = |request_id| BotCommand {
            request_id,
            action: BotAction::Fire,
        };
        for id in 0..COMMANDS_PER_CONTROLLER as u64 {
            bot.attempts_to(|session| session.try_command(command(id)))
                .unwrap();
        }
        assert_eq!(
            bot.attempts_to(|session| session.try_command(command(u64::MAX))),
            Err(BotControlError::Full)
        );
        drop(inbox.try_recv().unwrap());
        bot.attempts_to(|session| session.try_command(command(u64::MAX)))
            .unwrap();

        for tick in 0..500 {
            peer.send(BotEvent::Poses(BotPoses {
                tick,
                own: BotPose {
                    vehicle: 34,
                    position: [tick as f32, 0.0, 0.0],
                    roll: 0.0,
                    pitch: 0.0,
                    yaw: 0.0,
                    gun_yaw: 0.0,
                    gun_pitch: 0.0,
                },
                own_track_motion: None,
                own_engine_gear: None,
                own_fixed_aim: None,
                visible: Vec::new(),
                gun_marker: None,
            }));
        }
        assert!(!peer.closed());
        assert!(matches!(
            bot.attempts_to_async(BotSession::recv).await,
            Some(BotEvent::Poses(BotPoses { tick: 499, .. }))
        ));
        for request_id in 0..=RELIABLE_EVENTS as u64 {
            peer.send(BotEvent::CommandResult {
                request_id,
                tick: 499,
                outcome: "fired",
            });
        }
        assert!(peer.closed());
        drop(peer);
        for expected in 0..RELIABLE_EVENTS as u64 {
            assert!(matches!(
                bot.attempts_to_async(BotSession::recv).await,
                Some(BotEvent::CommandResult { request_id, .. }) if request_id == expected
            ));
        }
        assert!(bot.attempts_to_async(BotSession::recv).await.is_none());
        assert_eq!(
            bot.attempts_to(|session| session.try_command(command(u64::MAX))),
            Err(BotControlError::Closed)
        );
    }
}

#[cfg(test)]
mod connector_tests {
    use super::*;
    use crate::contract::bots::BotConnectors;
    use std::time::Duration;
    use tokio_stream::wrappers::ReceiverStream;
    use wot_bot_protocol::{
        self as api, bot_connector_client::BotConnectorClient, client_message, command::Action,
        server_message::Message,
    };

    #[tokio::test]
    async fn grpc_multiplexes_seats_by_battle_and_cleans_up_on_disconnect() {
        tokio::time::timeout(Duration::from_secs(10), async {
            let registry = BotConnectors::default();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            let (stop, shutdown) = watch::channel(false);
            let server = tokio::spawn(registry.clone().serve(listener, shutdown));
            assert!(registry.choices().is_empty());
            let mut client = BotConnectorClient::connect(endpoint).await.unwrap();
            let (outbound, requests) = mpsc::channel(16);
            outbound.send(api::ClientMessage {
                message: Some(client_message::Message::Register(api::Register { display_name: "Test connector".into() })),
            }).await.unwrap();
            let events = client.open(ReceiverStream::new(requests)).await.unwrap().into_inner();
            let mut connector = wot_screenplay::Actor::named("Bot connector").who_can(events);
            let Message::Registered(registered) = connector.attempts_to_async(tonic::Streaming::message).await.unwrap().unwrap().message.unwrap() else {
                panic!("expected registration");
            };
            let connector_id = crate::contract::bots::BotConnectorId::parse(&registered.session_id).unwrap();
            let [(battle_a, bot_a), (battle_b, bot_b), (battle_c, bot_c)] = [(109, BotId(2)), (109, BotId(3)), (110, BotId(2))];
            let (worker, _) = mpsc::channel(1);
            let (commands, mut inputs) = mpsc::channel(16);
            let control = BotControl(worker.downgrade(), commands.downgrade());
            let seats = [(battle_a, bot_a), (battle_b, bot_b), (battle_c, bot_c)];
            let mut peers = Vec::new();
            for (battle, bot) in seats {
                let (mut peer, connection) = BotPeer::new(battle, bot, Instant::now());
                peer.send(BotEvent::CommandResult { request_id: 0, tick: 1, outcome: "fixture_ready" });
                registry.reserve(&connector_id, bot).unwrap().deliver(battle, control.session(battle, bot, connection));
                peers.push(peer);
            }
            let mut reported = Vec::new();
            for _ in seats {
                let response = connector.attempts_to_async(tonic::Streaming::message).await.unwrap().unwrap();
                let seat = response.seat.unwrap();
                assert!(matches!(response.message, Some(Message::CommandResult(result)) if result.outcome == "fixture_ready"));
                reported.push((seat.battle_id, seat.bot_id));
                outbound.send(api::ClientMessage {
                    message: Some(client_message::Message::Command(api::Command {
                        traceparent: None,
                        seat: Some(seat), request_id: 1, action: Some(Action::Fire(api::Empty {})),
                    })),
                }).await.unwrap();
            }
            reported.sort_unstable();
            assert_eq!(reported, seats.map(|(battle, bot)| (battle, bot.0)));
            let mut routed = Vec::new();
            for _ in seats {
                let (_, input) = inputs.recv().await.unwrap();
                routed.push((input.battle, input.bot.0));
            }
            routed.sort_unstable();
            assert_eq!(routed, reported);
            peers[0].send(BotEvent::BattleEnded { tick: 3, winner_team: 1, reason: 1 });
            let response = connector.attempts_to_async(tonic::Streaming::message).await.unwrap().unwrap();
            assert_eq!(response.seat.unwrap().bot_id, bot_a.0);
            assert!(matches!(response.message, Some(Message::BattleEnded(_))));
            drop(outbound);
            drop(connector);
            while !registry.choices().is_empty() || peers.iter().any(|peer| !peer.closed()) {
                tokio::task::yield_now().await;
            }
            stop.send(true).unwrap();
            server.await.unwrap().unwrap();
        }).await.unwrap();
    }
}
