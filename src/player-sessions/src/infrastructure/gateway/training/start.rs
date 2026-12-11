//! Translate a locked Training Room roster into a battle launch.

use super::*;
use crate::infrastructure::gateway::battles::{
    GarageHandoff, observer_battle_loadout, vehicle_loadout,
};
use wot_battles::contract::{
    BattleLaunch, BattleLaunchRejection, BattleMode, BattleParticipant, BattlePreparation,
    BattlePreparationId, BattleQueueError, BattleStart, PreparedBattle,
};

pub(in crate::infrastructure::gateway) const TEAM_READY: i16 = 411;
pub(in crate::infrastructure::gateway) const TEAM_NOT_READY: i16 = 412;
const TEAM_STATES: u8 = 6;

pub(in crate::infrastructure::gateway) struct PendingTrainingBattle {
    room_id: u32,
    client: ClientKey,
    entity: EntityKey<Account>,
    request_id: i16,
    roster: TrainingLaunchRoster,
    launch: tracing::Span,
}

#[derive(PartialEq, Eq)]
struct TrainingLaunchRoster {
    arena_type: i32,
    duration: Duration,
    entrants: Vec<TrainingEntrant>,
}

#[derive(PartialEq, Eq)]
struct TrainingEntrant {
    player: GarageHandoff,
    seat: ReadySeat,
    team: u8,
}

struct TrainingSeat {
    participant: ParticipantId,
    account: Arc<PreparedAccount>,
    name: String,
    team: u8,
    seat: ReadySeat,
    is_host: bool,
}

#[derive(Debug, thiserror::Error)]
#[error("The training vehicle is unavailable")]
struct TrainingVehicleUnavailable;

impl TrainingSeat {
    fn project(self, catalog: &GarageQueries) -> Result<BattleParticipant> {
        let snapshot = &self.account.snapshot;
        let vehicle = match self.seat {
            ReadySeat::Observer => observer_battle_loadout(catalog),
            ReadySeat::Vehicle(inventory) => catalog
                .battle_vehicle(snapshot, inventory)?
                .map(vehicle_loadout),
        }
        .ok_or(TrainingVehicleUnavailable)?;
        Ok(BattleParticipant {
            id: self.participant,
            account_id: snapshot.id(),
            name: self.name,
            team: self.team,
            tactical_unit: None,
            is_host: self.is_host,
            observer: self.seat == ReadySeat::Observer,
            bot_behavior: None,
            customization_display_type: snapshot.customization_display_type(),
            vehicle,
        })
    }
}

impl Gateway {
    #[tracing::instrument(name = "player_sessions.start_training_battle", skip_all, fields(ddd.bounded_context.name = "player_sessions", input.request_id = request_id, input.team = args[0], input.force = args[1], input.ready = ready, output.room.id = tracing::field::Empty, output.arena_type_id = tracing::field::Empty, output.players.count = tracing::field::Empty, output.players.handoff_count = tracing::field::Empty, output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty), err)]
    pub(in crate::infrastructure::gateway) fn change_training_team_ready(
        &mut self,
        client: ClientKey,
        entity: EntityKey<Account>,
        request_id: i16,
        args: [i64; 3],
        ready: bool,
    ) -> Result<()> {
        let span = tracing::Span::current();
        let reject = |base: &mut base::App, outcome, message: &str| -> Result<()> {
            span.record("output.outcome", outcome);
            base.entity(entity)?
                .onCmdResponse(request_id, FAILURE, message.to_owned())?;
            Ok(())
        };
        let team = match (ready, args) {
            (true, [team @ (1 | 2), 0 | 1, 0]) | (false, [team @ (1 | 2), 0, 0]) => team as u8,
            _ => return reject(&mut self.base, "invalid_arguments", "Invalid training team"),
        };
        let Some(room) = self.training_rooms.room_for_mut(&client) else {
            return reject(
                &mut self.base,
                "room_unavailable",
                "Training Room is unavailable",
            );
        };
        let room_id = room.id();
        span.record("output.room.id", room_id);
        span.record("output.arena_type_id", room.settings().arena_type_id());
        match room.confirm_team(client, team, ready) {
            Ok(TeamConfirmation::RoundReady) => (),
            Ok(confirmation) => {
                self.base
                    .entity(entity)?
                    .onCmdResponse(request_id, SUCCESS, String::new())?;
                span.record(
                    "output.outcome",
                    if confirmation == TeamConfirmation::Unlocked {
                        "team_unlocked"
                    } else {
                        "team_ready"
                    },
                );
                return Ok(());
            }
            Err(reason) => {
                let message = match reason {
                    RoundRejection::NotHost => "Only the Training Room host can start the battle",
                    RoundRejection::BattleInProgress => "The previous battle is in progress",
                    RoundRejection::PreparationInProgress => {
                        "A training arena is already being prepared"
                    }
                    RoundRejection::TeamNotReady => {
                        "Assign a ready player to this team and ready all assigned players"
                    }
                    RoundRejection::HostUnassigned => {
                        "The map or a team's assigned vehicles are unavailable"
                    }
                };
                return reject(&mut self.base, reason.outcome(), message);
            }
        }
        let Some(roster) = self.training_battle_roster(room_id) else {
            self.cancel_training_preparation(room_id);
            return reject(
                &mut self.base,
                "roster_or_map_unavailable",
                "The map or a team's assigned vehicles are unavailable",
            );
        };
        let mut training_battles =
            self.pending_battles
                .values()
                .filter_map(|pending| match pending {
                    PendingBattle::Training(battle) => Some(battle),
                    _ => None,
                });
        if training_battles.clone().count() >= self.config.max_clients
            || training_battles.any(|launch| launch.client == client)
        {
            self.cancel_training_preparation(room_id);
            return reject(
                &mut self.base,
                "preparation_in_progress",
                "The battle server is busy",
            );
        }
        match self.queue_training_preparation(room_id, &roster) {
            Ok(Some(id)) => {
                self.pending_battles.insert(
                    id,
                    PendingBattle::Training(PendingTrainingBattle {
                        room_id,
                        client,
                        entity,
                        request_id,
                        roster,
                        launch: span,
                    }),
                );
            }
            Ok(None) => {
                self.cancel_training_preparation(room_id);
                return reject(
                    &mut self.base,
                    "roster_or_map_unavailable",
                    "The map or a team's assigned vehicles are unavailable",
                );
            }
            Err(error) => {
                self.cancel_training_preparation(room_id);
                span.record("otel.status_code", "ERROR");
                error!(%error, room_id, "Could not queue training arena preparation");
                if error.is::<BattleQueueError>() {
                    return reject(
                        &mut self.base,
                        "battle_queue_unavailable",
                        "The battle server is unavailable",
                    );
                }
                return reject(
                    &mut self.base,
                    "preparation_failed",
                    "The training arena could not be prepared",
                );
            }
        }
        Ok(())
    }

    pub(in crate::infrastructure::gateway) fn complete_training_preparation(
        &mut self,
        pending: PendingTrainingBattle,
        result: Result<BattlePreparation>,
    ) {
        let room_id = pending.room_id;
        let launch = pending.launch.clone();
        launch.in_scope(|| {
            if let Err(error) = self.finish_training_preparation(room_id, pending, result) {
                launch.record("otel.status_code", "ERROR");
                error!(%error, room_id, "Could not complete training arena launch");
            }
        });
    }

    fn finish_training_preparation(
        &mut self,
        room_id: u32,
        pending: PendingTrainingBattle,
        result: Result<BattlePreparation>,
    ) -> Result<()> {
        let span = tracing::Span::current();
        let reject = |gateway: &mut Self, outcome, message: &str| -> Result<()> {
            gateway.cancel_training_preparation(room_id);
            span.record("output.outcome", outcome);
            if gateway
                .sessions
                .get(&pending.client)
                .is_some_and(|session| session.location.garage_entity() == Some(pending.entity))
            {
                gateway.base.entity(pending.entity)?.onCmdResponse(
                    pending.request_id,
                    FAILURE,
                    message.to_owned(),
                )?;
            }
            Ok(())
        };
        let battle = match result {
            Ok(BattlePreparation::Ready(battle)) => battle,
            Ok(BattlePreparation::Rejected(BattleLaunchRejection::InvalidRoundLength)) => {
                return reject(
                    self,
                    "invalid_round_length",
                    "The round duration is unavailable",
                );
            }
            Ok(BattlePreparation::Rejected(
                BattleLaunchRejection::ArenaUnavailable | BattleLaunchRejection::InvalidRoster,
            )) => {
                return reject(
                    self,
                    "roster_or_map_unavailable",
                    "The map or a team's assigned vehicles are unavailable",
                );
            }
            Err(error) if error.is::<TrainingVehicleUnavailable>() => {
                return reject(
                    self,
                    "roster_or_map_unavailable",
                    "The map or a team's assigned vehicles are unavailable",
                );
            }
            Err(error) => {
                span.record("otel.status_code", "ERROR");
                error!(%error, room_id, "Training arena preparation failed");
                return reject(
                    self,
                    "preparation_failed",
                    "The training arena could not be prepared",
                );
            }
        };
        if self.training_battle_roster(room_id).as_ref() != Some(&pending.roster) {
            return reject(
                self,
                "preparation_stale",
                "The roster or settings changed while the arena was being prepared",
            );
        }
        let start = match self.battle_worker.reserve_start() {
            Ok(start) => start,
            Err(error) => {
                span.record("otel.status_code", "ERROR");
                error!(%error, room_id, "Could not queue training arena activation");
                return reject(
                    self,
                    "battle_queue_unavailable",
                    "The battle server is unavailable",
                );
            }
        };
        span.record("output.players.count", battle.participant_count());
        if let Err(error) = self
            .base
            .entity(pending.entity)
            .and_then(|mut entity| entity.onCmdResponse(pending.request_id, SUCCESS, String::new()))
        {
            self.cancel_training_preparation(room_id);
            return Err(error.into());
        }
        let handed_off = self.launch_training_battle(room_id, &pending.roster, *battle, start)?;
        if handed_off < pending.roster.entrants.len() {
            span.record("output.outcome", "launched_partial");
        } else {
            span.record("output.outcome", "launched");
        }
        Ok(())
    }

    fn cancel_training_preparation(&mut self, room_id: u32) {
        if let Some(room) = self.training_rooms.get_mut(&room_id) {
            room.cancel_preparation();
        }
    }

    fn training_battle_roster(&self, room_id: u32) -> Option<TrainingLaunchRoster> {
        let room = self.training_rooms.get(&room_id)?;
        let confirmed = room.confirmed_entrants()?;
        let mut entrants = Vec::with_capacity(confirmed.len());
        for entrant in confirmed {
            let client = entrant.member;
            let member = room.members().get(&client)?;
            let session = self.sessions.get(&client).filter(|session| {
                session.location.garage_entity() == Some(member.delivery.entity)
                    && !self
                        .account_writes
                        .is_pending(session.account.snapshot.id())
                    && !session.crew_running
            })?;
            let participant = ParticipantId(session.generation);
            entrants.push(TrainingEntrant {
                player: GarageHandoff {
                    client,
                    participant,
                    entity: member.delivery.entity,
                    revision: session.account.snapshot.revision(),
                },
                seat: entrant.seat,
                team: entrant.team,
            });
        }
        if entrants.len() + self.reserved_battle_seats() > self.config.max_clients {
            return None;
        }
        entrants.sort_unstable_by_key(|entrant| entrant.player.entity.id().0);
        Some(TrainingLaunchRoster {
            arena_type: room.settings().arena_type_id(),
            duration: Duration::from_secs(u64::try_from(room.settings().duration_seconds()).ok()?),
            entrants,
        })
    }

    #[tracing::instrument(name = "player_sessions.prepare_training_battle", skip_all, fields(ddd.bounded_context.name = "player_sessions", input.room.id = room_id, output.players.count = tracing::field::Empty), err)]
    fn queue_training_preparation(
        &mut self,
        room_id: u32,
        roster: &TrainingLaunchRoster,
    ) -> Result<Option<BattlePreparationId>> {
        let Some(room) = self.training_rooms.get(&room_id) else {
            return Ok(None);
        };
        let mut seats = Vec::with_capacity(roster.entrants.len());
        for entrant in &roster.entrants {
            let client = entrant.player.client;
            let (Some(member), Some(session)) =
                (room.members().get(&client), self.sessions.get(&client))
            else {
                return Ok(None);
            };
            seats.push(TrainingSeat {
                participant: entrant.player.participant,
                account: Arc::clone(&session.account),
                name: member.name.clone(),
                team: entrant.team,
                seat: entrant.seat,
                is_host: room.host() == client,
            });
        }
        let entity_ids = (0..seats.len())
            .map(|_| self.reserve_battle_entity_ids())
            .collect();
        tracing::Span::current().record("output.players.count", seats.len());
        let catalog = self.catalog.clone();
        let arena_type = roster.arena_type;
        let duration = roster.duration;
        let id = self.battle_worker.prepare_with_roster(
            move || {
                let participants = seats
                    .into_iter()
                    .map(|seat| seat.project(&catalog))
                    .collect::<Result<_>>()?;
                Ok(BattleLaunch {
                    parameters: Default::default(),
                    arena_type,
                    duration,
                    mode: BattleMode::Training,
                    participants,
                })
            },
            entity_ids,
        )?;
        Ok(Some(id))
    }

    fn launch_training_battle(
        &mut self,
        room_id: u32,
        roster: &TrainingLaunchRoster,
        battle: PreparedBattle,
        start: BattleStart,
    ) -> Result<usize> {
        let room = self
            .training_rooms
            .get_mut(&room_id)
            .context("Confirmed Training Room disappeared")?;
        room.broadcast(
            &mut self.base,
            TEAM_STATES,
            Pickle(wot_platform::pickle!((2, 2))),
            None,
        );
        anyhow::ensure!(
            room.commit_round(),
            "Confirmed Training Room roster disappeared"
        );
        let handoff = self.handoff_roster(
            roster.entrants.iter().map(|entrant| entrant.player),
            Some(room_id),
        );
        let room = self
            .training_rooms
            .get(&room_id)
            .context("Committed Training Room disappeared")?;
        room.broadcast(
            &mut self.base,
            TEAM_STATES,
            Pickle(wot_platform::pickle!((1, 1))),
            None,
        );
        room.broadcast(&mut self.base, ROSTER, room.roster_snapshot(), None);
        Ok(self.activate_battle(battle, start, Vec::new(), handoff))
    }
}
