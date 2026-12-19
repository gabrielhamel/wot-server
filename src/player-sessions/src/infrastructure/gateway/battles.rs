//! Routes typed battle work and delivers the worker outputs to live sessions.

use super::*;
use wot_accounts::contract::BattleVehicle;
use wot_battles::contract::{
    BattleEntityIds, BattleOutput, BattlePreparation, BattleQueueError, BattleStart,
    ParticipantDeparture, PreparedBattle, VehicleLoadout,
};

const DELIVERY_BUDGET: usize = 256;
const PREPARATION_BUDGET: usize = 4;

pub(super) enum PendingBattle {
    Admin(admin_battles::PendingAdminBattle),
    Random(random_battle::PendingRandomBattle),
    Training(training::PendingTrainingBattle),
}

pub(super) fn take_preparation(
    pending: &mut HashMap<BattlePreparationId, PendingBattle>,
    request: BattlePreparationId,
) -> Option<PendingBattle> {
    let launch = pending.remove(&request);
    if launch.is_none() {
        tracing::warn!(
            ddd.bounded_context.name = "player_sessions",
            preparation_id = ?request,
            "Received battle preparation result without a pending launch"
        );
    }
    launch
}

pub(super) fn vehicle_loadout(vehicle: BattleVehicle) -> VehicleLoadout {
    VehicleLoadout {
        vehicle_type_id: Some(vehicle.vehicle_type_id),
        descriptor: vehicle.descriptor,
        fittings: vehicle.fittings,
        outfits: vehicle.outfits,
        health: vehicle.health,
        crew_size: vehicle.crew_size,
        performance: Some(vehicle.performance),
        ammunition: vehicle.ammunition,
    }
}

pub(super) fn observer_battle_loadout(catalog: &GarageQueries) -> Option<VehicleLoadout> {
    catalog
        .training_observer_descriptor()
        .map(|descriptor| VehicleLoadout {
            vehicle_type_id: None,
            descriptor: descriptor.to_vec(),
            fittings: Default::default(),
            outfits: Default::default(),
            health: 1,
            crew_size: 0,
            ammunition: Vec::new(),
            performance: None,
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct GarageHandoff {
    pub client: ClientKey,
    pub participant: ParticipantId,
    pub entity: EntityKey<Account>,
    pub revision: i64,
}

pub(super) struct RosterHandoff {
    pub handed_off: usize,
    failed: Vec<ParticipantId>,
    owners: Vec<ParticipantId>,
}

impl GarageHandoff {
    pub(super) fn matches(self, session: &Session) -> bool {
        self.participant == ParticipantId(session.generation)
            && session.location.garage_entity() == Some(self.entity)
            && session.account.snapshot.revision() == self.revision
    }
}

fn queue_arena_handoff(
    base: &mut base::App,
    player: GarageHandoff,
    room_id: Option<u32>,
) -> Result<()> {
    if let Some(room_id) = room_id {
        training::chat::update_membership(base, player.entity, room_id, false)?;
    }
    base.entity(player.entity)?.onArenaCreated()?;
    base.reset_player(player.client)?;
    Ok(())
}

impl Gateway {
    pub(super) fn reserved_battle_seats(&self) -> usize {
        self.battle_clients.len() + self.battle_departures.len()
    }

    pub(super) fn handoff_roster(
        &mut self,
        players: impl Iterator<Item = GarageHandoff>,
        room_id: Option<u32>,
    ) -> RosterHandoff {
        let mut owners = Vec::new();
        let mut failed = Vec::new();
        for player in players {
            if self.handoff_to_arena(player, room_id) {
                owners.push(player.participant);
            } else {
                failed.push(player.participant);
            }
        }
        let handed_off = owners.len();
        let span = tracing::Span::current();
        span.record("output.players.handoff_count", handed_off);
        if !failed.is_empty() {
            span.record("otel.status_code", "ERROR");
        }
        RosterHandoff {
            handed_off,
            failed,
            owners,
        }
    }

    pub(super) fn activate_battle(
        &mut self,
        mut battle: PreparedBattle,
        start: BattleStart,
        request: Option<BattlePreparationId>,
        handoff: RosterHandoff,
    ) -> usize {
        battle.assign_scenery_entities(|| self.base.reserve_entity_id());
        let clients = request
            .map(|id| {
                self.activate_temporary(
                    id,
                    &battle,
                    handoff.owners.iter().chain(&handoff.failed).copied(),
                )
            })
            .unwrap_or_default();
        start.start(battle);
        for (participant, client) in clients {
            let result = self.battle_worker.enter(participant);
            self.handle_battle_submission(client, result);
        }
        let parent = tracing::Span::current();
        for participant in handoff.failed {
            self.release_owner(participant);
            self.battle_departures
                .push_back((participant, parent.clone()));
        }
        handoff.handed_off
    }

    #[tracing::instrument(name = "player_sessions.handoff_to_arena", skip_all, fields(
        ddd.bounded_context.name = "player_sessions", input.participant.id = player.participant.0,
        input.entity_id = player.entity.id().0, input.room.id = room_id, user.id = tracing::field::Empty,
        user.name = tracing::field::Empty, output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ))]
    fn handoff_to_arena(&mut self, player: GarageHandoff, room_id: Option<u32>) -> bool {
        let span = tracing::Span::current();
        let Some(session) = self
            .sessions
            .get_mut(&player.client)
            .filter(|session| player.matches(session))
        else {
            span.record("output.outcome", "stale");
            return false;
        };
        span.record("user.id", session.account.snapshot.id());
        span.record("user.name", session.account.snapshot.display_name());
        #[cfg(feature = "integration-test-support")]
        if self.handoff_disconnects.take(session.account.snapshot.id()) {
            self.base.disconnect_client(player.client);
        }
        if let Err(error) = queue_arena_handoff(&mut self.base, player, room_id) {
            span.record("output.outcome", "delivery_failed");
            span.record("otel.status_code", "ERROR");
            error!(%error, "Could not hand player off to the arena");
            self.base.disconnect_client(player.client);
            return false;
        }
        session.location = SessionLocation::Arena;
        self.battle_clients
            .insert(player.participant, player.client);
        span.record("output.outcome", "handed_off");
        true
    }

    pub(super) fn reserve_battle_entity_ids(&mut self) -> BattleEntityIds {
        BattleEntityIds {
            avatar: self.base.reserve_entity_id(),
            vehicle: self.base.reserve_entity_id(),
            info: self.base.reserve_entity_id(),
        }
    }

    pub(super) fn finish_preparation(
        &mut self,
        request: BattlePreparationId,
        result: Result<BattlePreparation>,
    ) {
        let Some(pending) = take_preparation(&mut self.pending_battles, request) else {
            return;
        };
        self.complete_preparation(request, pending, result);
    }

    fn complete_preparation(
        &mut self,
        request: BattlePreparationId,
        pending: PendingBattle,
        result: Result<BattlePreparation>,
    ) {
        match pending {
            PendingBattle::Admin(battle) => self.complete_admin_battle(request, battle, result),
            PendingBattle::Random(battle) => self.complete_random_battle(request, battle, result),
            PendingBattle::Training(battle) => self.complete_training_preparation(battle, result),
        }
        self.temporary.cancel(request, &mut self.base);
    }

    pub(super) fn poll_battles(&mut self) {
        for _ in 0..DELIVERY_BUDGET {
            let Some(output) = self.battle_worker.try_output() else {
                break;
            };
            match output {
                BattleOutput::Deliver(delivery) => {
                    let participant = delivery.participant();
                    if let Some(&client) = self.battle_clients.get(&participant) {
                        let mut adapter = MercuryArena::new(&mut self.base, &self.battle_clients);
                        if delivery.deliver(&mut adapter).is_err() {
                            self.base.disconnect_client(client);
                        }
                    }
                }
                BattleOutput::Positions(positions) => {
                    let mut adapter = MercuryArena::new(&mut self.base, &self.battle_clients);
                    positions.deliver(&mut adapter);
                }
                BattleOutput::Return {
                    participant,
                    departure,
                    parent,
                } => {
                    parent.in_scope(|| self.return_from_battle(participant, departure));
                }
                BattleOutput::RoundReturn {
                    participants,
                    parent,
                } => {
                    parent.in_scope(|| {
                        for (participant, departure) in participants {
                            self.temporary.round_ended(participant);
                            self.return_from_battle(participant, departure);
                        }
                    });
                }
                BattleOutput::Tick { delay, duration } => {
                    if let Some(metrics) = &self.metrics {
                        metrics.record_battle_tick(delay, duration);
                    }
                }
            }
        }
        while let Some((participant, parent)) = self.battle_departures.front() {
            match parent.in_scope(|| self.battle_worker.disconnect(*participant)) {
                Ok(()) => {
                    self.battle_departures.pop_front();
                }
                Err(BattleQueueError::Full | BattleQueueError::Closed) => break,
            }
        }
        if self.battle_departures.is_empty() {
            self.close_unattended();
        }
        for _ in 0..PREPARATION_BUDGET {
            let Some(prepared) = self.battle_worker.try_prepared() else {
                break;
            };
            if let Some(result) = self.temporary.defer(prepared.request, prepared.result) {
                self.finish_preparation(prepared.request, result);
            }
        }
        let failed_task = if self.battle_worker.is_stopped() {
            Some("Battle simulation stopped")
        } else if self.battle_worker.is_preparation_stopped() {
            Some("Arena preparation stopped")
        } else {
            None
        };
        if let Some(reason) = failed_task {
            for (request, pending) in std::mem::take(&mut self.pending_battles) {
                self.complete_preparation(request, pending, Err(anyhow::anyhow!("{reason}")));
            }
        }
        if self.battle_worker.is_stopped() && self.reserved_battle_seats() > 0 {
            error!(
                participants = self.reserved_battle_seats(),
                "Battle worker stopped during active battles"
            );
            for (_, client) in self.battle_clients.drain() {
                self.base.disconnect_client(client);
            }
            self.battle_departures.clear();
        }
    }

    pub(super) fn handle_battle_control(&mut self, event: base::CellMethodEvent) {
        event.span.in_scope(|| {
            let Some(participant) = self.arena_participant(event.client) else {
                event.span.record("output.outcome", "arena_unavailable");
                return;
            };
            let control = MercuryArena::vehicle_control(participant, &event);
            let result = self.battle_worker.vehicle_control(control);
            self.handle_battle_submission(event.client, result);
        });
    }

    pub(super) fn handle_battle_submission(
        &mut self,
        client: ClientKey,
        result: Result<(), BattleQueueError>,
    ) {
        if let Err(error) = result {
            let span = tracing::Span::current();
            span.record("output.outcome", "battle_queue_unavailable");
            span.record("otel.status_code", "ERROR");
            error!(%error, "Could not submit battle command");
            self.base.disconnect_client(client);
        }
    }

    #[tracing::instrument(name = "player_sessions.return_from_battle", skip_all, fields(
        ddd.bounded_context.name = "player_sessions", input.participant.id = participant.0,
        input.client.address = tracing::field::Empty, output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ))]
    fn return_from_battle(&mut self, participant: ParticipantId, departure: ParticipantDeparture) {
        let span = tracing::Span::current();
        let Some(client) = self.battle_clients.remove(&participant) else {
            span.record("output.outcome", "stale");
            return;
        };
        span.record("input.client.address", tracing::field::display(client));
        if self.temporary.participant(client).is_some() {
            if matches!(departure, ParticipantDeparture::Entered)
                && let Err(error) = self
                    .base
                    .reset_player(client)
                    .and_then(|()| self.base.flush_client(client))
            {
                span.record("otel.status_code", "ERROR");
                error!(%error,"Could not deliver final arena reset");
            }
            self.temporary.remove(client);
            self.base.disconnect_client(client);
            span.record("output.outcome", "temporary_closed");
            return;
        }
        self.release_owner(participant);
        match departure {
            ParticipantDeparture::Entered => match self.base.reset_player(client) {
                Ok(()) => {
                    span.record("output.outcome", "garage_reset");
                    if let Some(session) = self.sessions.get_mut(&client) {
                        session.location = SessionLocation::AwaitingGarage;
                        session.garage_return = Some(span.clone());
                    }
                }
                Err(error) => {
                    span.record("output.outcome", "return_failed");
                    span.record("otel.status_code", "ERROR");
                    error!(%error, "Could not return to the garage");
                    self.base.disconnect_client(client);
                }
            },
            ParticipantDeparture::Loading => {
                self.base.disconnect_client(client);
                span.record("output.outcome", "handoff_aborted");
            }
        }
    }
}
