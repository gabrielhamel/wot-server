//! Owns the live simulation and queues work for the Mercury adapter.

use super::{
    AvatarAction, AvatarCommand, BattleRuntime, BattleSimulation, BotAssignment, BotConnectors,
    ParticipantDeparture, ParticipantId, PreparedBattle, TICK,
    bots::{BotConnection, BotInput},
    delivery::{ArenaDelivery, BattleDelivery, BattlePositions, QueuedDelivery},
    preparation::{BattlePrepared, PreparationWorker},
    wire::{ArenaWire, EntryBootstrap},
};
use crate::application::{
    BattleEntityIds, BattleLaunch, BattlePreparationId, VehicleControl,
    bots::{BotId, BotSeat},
};
use std::{
    collections::BTreeMap,
    net::SocketAddrV4,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::mpsc, task::JoinHandle};
use tracing::{Span, error};
use wot_platform::work::{Completion, ParallelJobs};

const COMMAND_CAPACITY: usize = 1024;
const BOT_COMMAND_CAPACITY: usize = 128;
const DELIVERY_CAPACITY: usize = 4096;
const ENTRY_CAPACITY: usize = 256;
const ENTRY_CONCURRENCY: usize = 4;

pub(super) type EntryJobs = ParallelJobs<(ParticipantId, u32), anyhow::Result<EntryBootstrap>>;

enum SimulationWork {
    Command(Option<TracedCommand>),
    BotInput(Span, BotInput),
    Entry(Completion<(ParticipantId, u32), anyhow::Result<EntryBootstrap>>),
    Tick,
}

pub(super) enum BattleCommand {
    Start(Box<PreparedBattle>, Vec<BotAssignment>),
    Enter(ParticipantId),
    Avatar(ParticipantId, u32, AvatarCommand),
    Vehicle(VehicleControl),
    Disconnect(ParticipantId),
    ListBots {
        battle: u32,
        reply: tokio::sync::oneshot::Sender<Result<Vec<BotSeat>, super::BotControlError>>,
    },
    AttachBot {
        battle: u32,
        bot: BotId,
        reply: tokio::sync::oneshot::Sender<Result<BotConnection, super::BotControlError>>,
    },
}

pub(super) type TracedCommand = (Span, BattleCommand);

#[derive(Clone, Copy, Debug, thiserror::Error)]
pub enum BattleQueueError {
    #[error("battle command queue is full")]
    Full,
    #[error("battle worker stopped")]
    Closed,
}

impl<T> From<mpsc::error::TrySendError<T>> for BattleQueueError {
    fn from(error: mpsc::error::TrySendError<T>) -> Self {
        match error {
            mpsc::error::TrySendError::Full(_) => Self::Full,
            mpsc::error::TrySendError::Closed(_) => Self::Closed,
        }
    }
}

pub struct BattleStart(mpsc::OwnedPermit<TracedCommand>);

impl BattleStart {
    pub fn start(self, battle: PreparedBattle) {
        self.start_with_connectors(battle, Vec::new());
    }

    pub fn start_with_connectors(self, battle: PreparedBattle, assignments: Vec<BotAssignment>) {
        self.0.send((
            Span::current(),
            BattleCommand::Start(Box::new(battle), assignments),
        ));
    }
}

pub enum BattleOutput {
    Deliver(BattleDelivery),
    Positions(BattlePositions),
    Return {
        participant: ParticipantId,
        departure: ParticipantDeparture,
        parent: Span,
    },
    RoundReturn {
        participants: Vec<(ParticipantId, ParticipantDeparture)>,
        parent: Span,
    },
    Tick {
        delay: Duration,
        duration: Duration,
    },
}

struct AvailableMap {
    name: String,
    random_duration: Option<Duration>,
}

pub struct BattleWorker {
    commands: mpsc::Sender<TracedCommand>,
    bot_commands: mpsc::Sender<(Span, BotInput)>,
    connectors: BotConnectors,
    outputs: mpsc::Receiver<BattleOutput>,
    preparation: PreparationWorker,
    active: Arc<AtomicUsize>,
    maps: BTreeMap<i32, Option<AvailableMap>>,
    task: JoinHandle<()>,
}

impl BattleRuntime {
    pub fn spawn_worker(mut self, runtime: &Handle, address: SocketAddrV4) -> BattleWorker {
        let maps = self
            .maps
            .iter()
            .map(|(&id, map)| {
                let name = self
                    .wire
                    .as_ref()
                    .and(map.as_ref())
                    .filter(|map| self.resources.has_terrain(&map.geometry))
                    .map(|map| AvailableMap {
                        name: map.name.clone(),
                        random_duration: map.random_duration,
                    });
                (id, name)
            })
            .collect();
        let wire = self.wire.clone();
        let preparation =
            PreparationWorker::spawn(runtime, move |launch, ids| self.prepare(launch, ids));
        BattleWorker::spawn(runtime, address, wire, maps, preparation)
    }
}

impl BattleWorker {
    fn spawn(
        runtime: &Handle,
        address: SocketAddrV4,
        wire: Option<Arc<ArenaWire>>,
        maps: BTreeMap<i32, Option<AvailableMap>>,
        preparation: PreparationWorker,
    ) -> Self {
        let (commands, inbox) = mpsc::channel(COMMAND_CAPACITY);
        let (bot_commands, bot_inbox) = mpsc::channel(BOT_COMMAND_CAPACITY);
        let bot_control = super::BotControl(commands.downgrade(), bot_commands.downgrade());
        let (outbox, outputs) = mpsc::channel(DELIVERY_CAPACITY);
        let active = Arc::new(AtomicUsize::new(0));
        let worker_active = Arc::clone(&active);
        let simulation = BattleSimulation {
            active: Default::default(),
            engagements: Default::default(),
            wire,
        };
        let handle = runtime.clone();
        let task = runtime.spawn_blocking(move || {
            simulation.run(
                (inbox, bot_inbox, bot_control),
                QueuedDelivery::new(address, outbox),
                &worker_active,
                &handle,
            );
        });
        Self {
            commands,
            bot_commands,
            connectors: BotConnectors::default(),
            outputs,
            preparation,
            active,
            maps,
            task,
        }
    }

    pub fn bot_control(&self) -> super::BotControl {
        super::BotControl(self.commands.downgrade(), self.bot_commands.downgrade())
    }

    pub fn bot_connectors(&self) -> BotConnectors {
        self.connectors.clone()
    }

    pub fn has_maps(&self) -> bool {
        !self.maps.is_empty()
    }

    pub fn has_map(&self, arena_type: i32) -> bool {
        self.maps.contains_key(&arena_type)
    }

    pub fn maps(&self) -> impl Iterator<Item = (i32, &str)> {
        self.maps
            .iter()
            .filter_map(|(&id, map)| Some((id, map.as_ref()?.name.as_str())))
    }

    fn random_maps(&self) -> impl Iterator<Item = (i32, Duration)> + '_ {
        self.maps
            .iter()
            .filter_map(|(&id, map)| Some((id, map.as_ref()?.random_duration?)))
    }

    pub fn has_random_map(&self) -> bool {
        self.random_maps().next().is_some()
    }

    pub fn random_map(&self) -> Option<(i32, Duration)> {
        fastrand::choice(self.random_maps().collect::<Vec<_>>())
    }

    pub fn prepare(
        &mut self,
        launch: BattleLaunch,
        entity_ids: Vec<BattleEntityIds>,
    ) -> Result<BattlePreparationId, BattleQueueError> {
        self.prepare_with_roster(move || Ok(launch), entity_ids)
    }

    /// Project the roster on the bounded preparation worker before loading the arena.
    pub fn prepare_with_roster(
        &mut self,
        roster: impl FnOnce() -> anyhow::Result<BattleLaunch> + Send + 'static,
        entity_ids: Vec<BattleEntityIds>,
    ) -> Result<BattlePreparationId, BattleQueueError> {
        if self.is_stopped() {
            return Err(BattleQueueError::Closed);
        }
        self.preparation.submit(roster, entity_ids)
    }

    pub fn try_prepared(&mut self) -> Option<BattlePrepared> {
        self.preparation.try_prepared()
    }

    pub fn is_preparation_stopped(&self) -> bool {
        self.preparation.is_stopped()
    }

    pub fn reserve_start(&self) -> Result<BattleStart, BattleQueueError> {
        Ok(BattleStart(self.commands.clone().try_reserve_owned()?))
    }

    pub fn enter(&self, participant: ParticipantId) -> Result<(), BattleQueueError> {
        self.send(BattleCommand::Enter(participant))
    }

    pub fn avatar_command(
        &self,
        participant: ParticipantId,
        entity_id: u32,
        command: AvatarCommand,
    ) -> Result<(), BattleQueueError> {
        self.send(BattleCommand::Avatar(participant, entity_id, command))
    }

    pub fn vehicle_control(&self, control: VehicleControl) -> Result<(), BattleQueueError> {
        self.send(BattleCommand::Vehicle(control))
    }

    pub fn disconnect(&self, participant: ParticipantId) -> Result<(), BattleQueueError> {
        self.send(BattleCommand::Disconnect(participant))
    }

    fn send(&self, command: BattleCommand) -> Result<(), BattleQueueError> {
        Ok(self.commands.try_send((Span::current(), command))?)
    }

    pub fn try_output(&mut self) -> Option<BattleOutput> {
        self.outputs.try_recv().ok()
    }

    pub fn is_stopped(&self) -> bool {
        self.commands.is_closed()
    }

    pub fn active_count(&self) -> usize {
        if self.is_stopped() {
            return 0;
        }
        self.active.load(Ordering::Relaxed)
    }

    pub fn shutdown(self, runtime: &Handle) -> Result<(), tokio::task::JoinError> {
        drop(self.commands);
        drop(self.outputs);
        let preparation = self.preparation.close();
        runtime.block_on(async {
            let (simulation, preparation) = tokio::join!(self.task, preparation);
            simulation.and(preparation)
        })
    }
}

impl BattleSimulation {
    fn run(
        mut self,
        (mut commands, mut bot_commands, bot_control): (
            mpsc::Receiver<TracedCommand>,
            mpsc::Receiver<(Span, BotInput)>,
            super::BotControl,
        ),
        mut delivery: QueuedDelivery,
        active: &AtomicUsize,
        runtime: &Handle,
    ) {
        let mut deadline = Instant::now() + TICK;
        let mut entries = EntryJobs::new(ENTRY_CAPACITY, ENTRY_CONCURRENCY);
        while !delivery.outbox.is_closed() {
            let now = Instant::now();
            if now >= deadline {
                self.reap_bots(&mut delivery);
                if !self.active.is_empty() {
                    for battle_id in self.tick_with_delivery(&mut delivery, now) {
                        self.return_round(&mut delivery, battle_id);
                    }
                    active.store(self.active.len(), Ordering::Relaxed);
                    let _ = delivery.outbox.blocking_send(BattleOutput::Tick {
                        delay: now.duration_since(deadline),
                        duration: now.elapsed(),
                    });
                }
                deadline += TICK;
                if deadline <= now {
                    deadline = now + TICK;
                }
            }
            let work = runtime.block_on(async {
                tokio::select! {
                    biased;
                    command = commands.recv() => SimulationWork::Command(command),
                    Some(completion) = entries.recv() => SimulationWork::Entry(completion),
                    _ = tokio::time::sleep_until(deadline.into()) => SimulationWork::Tick,
                    Some((parent, input)) = bot_commands.recv() => SimulationWork::BotInput(parent, input),
                }
            });
            match work {
                SimulationWork::Command(Some((parent, command))) => {
                    parent.in_scope(|| {
                        self.apply(&mut delivery, &entries, runtime, &bot_control, command)
                    });
                }
                SimulationWork::BotInput(parent, input) => {
                    parent.in_scope(|| self.apply_bot_input(&mut delivery, input, Instant::now()));
                }
                SimulationWork::Command(None) => break,
                SimulationWork::Entry(completion) => {
                    let (participant, battle_id) = completion.key;
                    completion.parent.in_scope(|| {
                        let result = completion
                            .result
                            .map_err(anyhow::Error::from)
                            .and_then(|result| result);
                        if let Err(error) =
                            self.complete_entry(&mut delivery, participant, battle_id, result)
                        {
                            error!(%error, participant = participant.0, "Arena entry failed");
                        }
                    });
                }
                SimulationWork::Tick => {}
            }
            active.store(self.active.len(), Ordering::Relaxed);
        }
        active.store(0, Ordering::Relaxed);
    }

    fn apply(
        &mut self,
        delivery: &mut QueuedDelivery,
        entries: &EntryJobs,
        runtime: &Handle,
        bot_control: &super::BotControl,
        command: BattleCommand,
    ) {
        match command {
            BattleCommand::Start(battle, assignments) => {
                let battle_id = battle.id();
                self.start(*battle);
                for assignment in assignments {
                    let bot = assignment.bot();
                    let span = tracing::info_span!(
                        "battles.bot.assign",
                        ddd.bounded_context.name = "battles",
                        input.battle.id = battle_id,
                        input.entity_id = bot.0,
                        input.bot.connector_id = assignment.connector(),
                        output.outcome = tracing::field::Empty,
                        otel.status_code = tracing::field::Empty,
                    );
                    span.in_scope(|| {
                        match self.attach_bot_seat(delivery, battle_id, bot, Instant::now(), true) {
                            Ok(connection) => {
                                span.record("output.outcome", "assigned");
                                assignment.deliver(
                                    battle_id,
                                    bot_control.session(battle_id, bot, connection),
                                );
                            }
                            Err(error) => {
                                span.record("output.outcome", "assignment_failed");
                                span.record("otel.status_code", "ERROR");
                                error!(%error, "Could not assign bot seat");
                            }
                        }
                    });
                }
            }
            BattleCommand::Enter(participant) => {
                self.queue_entry(delivery, entries, runtime, participant);
            }
            BattleCommand::Avatar(participant, entity, command) => {
                if let AvatarAction::Leave =
                    self.avatar_command_with_delivery(delivery, participant, entity, command)
                {
                    self.return_participant(delivery, participant);
                }
            }
            BattleCommand::Vehicle(control) => {
                self.vehicle_control_with_delivery(delivery, control)
            }
            BattleCommand::Disconnect(participant) => {
                self.remove_participant_with_delivery(delivery, participant);
            }
            BattleCommand::ListBots { battle, reply } => {
                let _ = reply.send(self.list_bots(battle));
            }
            BattleCommand::AttachBot { battle, bot, reply } => {
                if !reply.is_closed() {
                    let _ = reply.send(self.attach_bot(delivery, battle, bot, Instant::now()));
                }
            }
        }
    }

    pub(super) fn return_round(&mut self, delivery: &mut QueuedDelivery, battle_id: u32) {
        let Some(mut battle) = self.active.remove(&battle_id) else {
            return;
        };
        let span = tracing::info_span!(
            parent: battle.finish_span.as_ref().unwrap_or(&Span::none()),
            "battles.close_round",
            "ddd.bounded_context.name" = "battles",
            "input.battle.id" = battle_id,
            "input.players.count" = battle.players.len(),
            "output.players.count" = tracing::field::Empty,
            "output.outcome" = tracing::field::Empty,
            "otel.status_code" = tracing::field::Empty,
        );
        span.in_scope(|| {
            let result = battle
                .round
                .outcome()
                .unwrap_or(super::RoundOutcome::TimeLimit);
            battle.finish_bots(delivery, self.wire.as_deref(), Instant::now(), result);
            let participants: Vec<_> = battle
                .players
                .into_iter()
                .filter(|(_, player)| player.entry.is_some() && !player.departed)
                .map(|(participant, player)| {
                    self.engagements.remove(&participant);
                    delivery.observer_huds().remove(participant);
                    let departure = if player.entered {
                        player.leave_unit_chat(delivery, participant);
                        ParticipantDeparture::Entered
                    } else {
                        ParticipantDeparture::Loading
                    };
                    (participant, departure)
                })
                .collect();
            span.record("output.players.count", participants.len());
            if participants.is_empty() {
                span.record("output.outcome", "no_participants");
            } else if delivery
                .outbox
                .blocking_send(BattleOutput::RoundReturn {
                    participants,
                    parent: span.clone(),
                })
                .is_ok()
            {
                span.record("output.outcome", "return_queued");
            } else {
                span.record("output.outcome", "delivery_failed");
                span.record("otel.status_code", "ERROR");
                error!(battle_id, "Could not queue round return");
            }
        });
    }

    fn return_participant(&mut self, delivery: &mut QueuedDelivery, participant: ParticipantId) {
        if let Some(departure) = self.remove_participant_with_delivery(delivery, participant) {
            let _ = delivery.outbox.blocking_send(BattleOutput::Return {
                participant,
                departure,
                parent: Span::current(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{BattleLaunchRejection, BattlePreparation};

    #[tokio::test]
    async fn commands_respect_reserved_capacity_without_waiting() {
        let (commands, mut inbox) = mpsc::channel(1);
        let (bot_commands, _bot_inbox) = mpsc::channel(1);
        let (_outbox, outputs) = mpsc::channel(1);
        let mut host = wot_screenplay::Actor::named("Arena host").who_can(BattleWorker {
            commands,
            bot_commands,
            connectors: BotConnectors::default(),
            outputs,
            preparation: PreparationWorker::spawn(&Handle::current(), |_, _| {
                Ok(BattlePreparation::Rejected(
                    BattleLaunchRejection::ArenaUnavailable,
                ))
            }),
            active: Arc::new(AtomicUsize::new(0)),
            maps: BTreeMap::new(),
            task: tokio::spawn(async {}),
        });
        let participant = ParticipantId(3);
        let reservation = host.attempts_to(|worker| worker.reserve_start()).unwrap();
        assert!(matches!(
            host.attempts_to(|worker| worker.enter(participant)),
            Err(BattleQueueError::Full)
        ));

        drop(reservation);
        host.attempts_to(|worker| worker.enter(participant))
            .unwrap();
        assert!(matches!(
            host.attempts_to(|worker| worker.reserve_start()),
            Err(BattleQueueError::Full)
        ));
        assert!(matches!(inbox.try_recv(), Ok((_, BattleCommand::Enter(id))) if id == participant));

        drop(inbox);
        assert!(matches!(
            host.attempts_to(|worker| worker.disconnect(participant)),
            Err(BattleQueueError::Closed)
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn live_arena_ticks_while_preparation_is_blocked() {
        use super::super::{Battle, Round, maps::ArenaMap, obstacles::Scenery, terrain::Terrain};
        use crate::application::BattleMode;
        use glam::Vec2;

        let handle = Handle::current();
        let (started, mut loading) = mpsc::channel(1);
        let (resume, release) = std::sync::mpsc::channel::<()>();
        let preparation = PreparationWorker::spawn(&handle, move |_, _| {
            started.blocking_send(()).unwrap();
            let _ = release.recv();
            Ok(BattlePreparation::Rejected(
                BattleLaunchRejection::ArenaUnavailable,
            ))
        });
        let worker = BattleWorker::spawn(
            &handle,
            SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0),
            None,
            BTreeMap::new(),
            preparation,
        );
        let now = Instant::now();
        let mut host = wot_screenplay::Actor::named("Arena host").who_can(worker);
        host.attempts_to(|worker| worker.reserve_start())
            .unwrap()
            .start(PreparedBattle {
                id: 1,
                battle: Battle {
                    scenery_shot_rules: Default::default(),
                    parameters: Default::default(),
                    map: ArenaMap {
                        season: Default::default(),
                        name: "Test Map".into(),
                        random_duration: None,
                        geometry: String::new(),
                        spawns: [Vec2::ZERO; 2],
                        bounds: [Vec2::ZERO; 2],
                        base_ids: Vec::new(),
                    },
                    ground: Arc::new(Terrain::empty()),
                    obstacles: Scenery::default(),
                    physics: crate::infrastructure::physics::ArenaPhysics::new(
                        &Terrain::empty(),
                        &Scenery::default(),
                        [Vec2::splat(-1.0), Vec2::ONE],
                        Default::default(),
                    )
                    .unwrap(),
                    areas: Default::default(),
                    spotting: Default::default(),
                    pending_spotting_alerts: Default::default(),
                    ramming_feedback: Default::default(),
                    arena_type: 1,
                    players: Default::default(),
                    started_at: now,
                    last_snapshot_tick: None,
                    round: Round::new(now, Duration::from_secs(300), &Default::default()),
                    launch: None,
                    pings: Default::default(),
                    prebattle_markers: Vec::new(),
                    shot_sequence: 0,
                    projectiles: Default::default(),
                    finish_span: None,
                    roster_count: 0,
                },
            });

        let timeout = Duration::from_secs(3);
        assert!(matches!(
            tokio::time::timeout(
                timeout,
                host.attempts_to_async(async |worker| worker.outputs.recv().await)
            )
            .await,
            Ok(Some(BattleOutput::Tick { .. }))
        ));
        let request = host
            .attempts_to(|worker| {
                worker.prepare(
                    BattleLaunch {
                        parameters: Default::default(),
                        arena_type: 2,
                        duration: Duration::from_secs(300),
                        mode: BattleMode::Training,
                        participants: Vec::new(),
                    },
                    Vec::new(),
                )
            })
            .unwrap();
        assert_eq!(
            tokio::time::timeout(timeout, loading.recv()).await.unwrap(),
            Some(())
        );
        while host.attempts_to(|worker| worker.try_output()).is_some() {}
        for _ in 0..2 {
            assert!(matches!(
                tokio::time::timeout(
                    timeout,
                    host.attempts_to_async(async |worker| worker.outputs.recv().await)
                )
                .await,
                Ok(Some(BattleOutput::Tick { .. }))
            ));
        }
        assert!(host.attempts_to(|worker| worker.try_prepared()).is_none());
        resume.send(()).unwrap();
        let prepared = tokio::time::timeout(timeout, async {
            loop {
                if let Some(prepared) = host.attempts_to(|worker| worker.try_prepared()) {
                    break prepared;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(prepared.request, request);
        assert!(matches!(
            prepared.result.unwrap(),
            BattlePreparation::Rejected(BattleLaunchRejection::ArenaUnavailable)
        ));

        tokio::task::spawn_blocking(move || host.into_ability().shutdown(&handle))
            .await
            .unwrap()
            .unwrap();
    }
}
