//! Prepare a matched Random Battle and transfer its queued garage sessions to the arena.

use super::{
    battles::{GarageHandoff, vehicle_loadout},
    random_queue::QueuedPlayer,
    *,
};
use wot_battles::contract::{BattleParticipant, BattlePreparation, BattleQueueError};

pub(super) struct PendingRandomBattle {
    pub(super) players: Vec<QueuedPlayer>,
    handoffs: Vec<GarageHandoff>,
    loadouts: Vec<(
        ParticipantId,
        wot_accounts::contract::garage::BattleParticipation,
    )>,
    span: tracing::Span,
}

impl Gateway {
    fn random_battle_session(&self, player: &QueuedPlayer) -> Option<&Session> {
        let seat = player.handoff;
        self.sessions.get(&seat.client).filter(|session| {
            ParticipantId(session.generation) == seat.participant
                && session.location.synchronized_entity() == Some(seat.entity)
                && self.training_rooms.room_for(&seat.client).is_none()
        })
    }

    #[tracing::instrument(name = "player_sessions.start_random_battle", skip_all, fields(
        ddd.bounded_context.name = "player_sessions", input.players.count = players.len(),
        output.players.count = tracing::field::Empty, output.bots.connector_count = tracing::field::Empty,
        output.battle.id = tracing::field::Empty, output.players.handoff_count = tracing::field::Empty,
        output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ))]
    pub(super) fn prepare_random_battle(&mut self, players: &[QueuedPlayer]) {
        let span = tracing::Span::current();
        let mut tickets = Vec::new();
        let mut handoffs = Vec::new();
        let mut loadouts = Vec::new();
        let mut participants = Vec::new();
        for player in players {
            let one = std::slice::from_ref(player);
            let Some(session) = self.random_battle_session(player) else {
                self.finish_random_queue(one, false);
                continue;
            };
            let account = &session.account.snapshot;
            if session.crew_running || self.account_writes.is_pending(account.id()) {
                self.retry_random_queue(one);
                continue;
            }
            let vehicle = if player.handoff.revision == account.revision() {
                player.vehicle.clone()
            } else {
                match self
                    .catalog
                    .admin_battle_vehicle(account, player.inventory, None)
                {
                    Ok(Ok(vehicle)) => vehicle,
                    Ok(Err(_)) => {
                        self.finish_random_queue(one, false);
                        continue;
                    }
                    Err(error) => {
                        span.record("otel.status_code", "ERROR");
                        error!(%error, inventory_id = player.inventory, "Could not project queued vehicle");
                        self.finish_random_queue(one, false);
                        continue;
                    }
                }
            };
            loadouts.push((
                player.handoff.participant,
                account.battle_participation(player.inventory, &vehicle),
            ));
            handoffs.push(GarageHandoff {
                revision: account.revision(),
                ..player.handoff
            });
            participants.push(BattleParticipant {
                id: player.handoff.participant,
                account_id: account.id(),
                name: account.display_name().to_owned(),
                team: 0,
                tactical_unit: None,
                is_host: false,
                observer: false,
                customization_display_type: account.customization_display_type(),
                vehicle: vehicle_loadout(vehicle),
            });
            tickets.push(player.clone());
        }
        span.record("output.players.count", participants.len());
        if participants.is_empty() {
            span.record("output.outcome", "no_ready_players");
            return;
        }
        if self.admitted_count() + random_roster::RANDOM_BATTLE_SEATS.saturating_sub(handoffs.len())
            > self.config.max_clients
            || self.reserved_battle_seats() + random_roster::RANDOM_BATTLE_SEATS
                > self.config.max_clients
        {
            self.retry_random_queue(&tickets);
            span.record("output.outcome", "capacity_busy");
            return;
        }
        let (id, assignments) = match self.prepare_random_roster(participants) {
            Ok(preparation) => preparation,
            Err(error)
                if matches!(
                    error.downcast_ref::<BattleQueueError>(),
                    Some(BattleQueueError::Full)
                ) =>
            {
                self.retry_random_queue(&tickets);
                span.record("output.outcome", "capacity_busy");
                return;
            }
            Err(error) => {
                span.record("output.outcome", "preparation_failed");
                span.record("otel.status_code", "ERROR");
                error!(%error, "Could not queue Random Battle preparation");
                self.finish_random_queue(&tickets, false);
                return;
            }
        };
        span.record("output.bots.connector_count", assignments);
        self.pending_battles.insert(
            id,
            PendingBattle::Random(PendingRandomBattle {
                players: tickets,
                handoffs,
                loadouts,
                span,
            }),
        );
    }

    pub(super) fn complete_random_battle(
        &mut self,
        request: BattlePreparationId,
        pending: PendingRandomBattle,
        result: Result<BattlePreparation>,
    ) {
        let span = pending.span;
        span.in_scope(|| {
            let players = &pending.players;
            let battle = match result {
                Ok(BattlePreparation::Ready(battle)) => battle,
                Ok(BattlePreparation::Rejected(reason)) => {
                    span.record("output.outcome", "preparation_rejected");
                    span.record("otel.status_code", "ERROR");
                    error!(?reason, "Random Battle preparation rejected");
                    self.finish_random_queue(players, false);
                    return;
                }
                Err(error) => {
                    span.record("output.outcome", "preparation_failed");
                    span.record("otel.status_code", "ERROR");
                    error!(%error, "Random Battle preparation failed");
                    self.finish_random_queue(players, false);
                    return;
                }
            };
            if !players
                .iter()
                .zip(&pending.handoffs)
                .all(|(player, handoff)| {
                    self.is_random_ticket_current(player)
                        && self.random_battle_session(player).is_some_and(|session| {
                            handoff.matches(session)
                                && !session.crew_running
                                && !self
                                    .account_writes
                                    .is_pending(session.account.snapshot.id())
                        })
                })
            {
                self.retry_random_queue(players);
                span.record("output.outcome", "roster_changed");
                return;
            }
            let start = match self.battle_worker.reserve_start() {
                Ok(start) => start,
                Err(BattleQueueError::Full) => {
                    self.retry_random_queue(players);
                    span.record("output.outcome", "capacity_busy");
                    return;
                }
                Err(BattleQueueError::Closed) => {
                    span.record("output.outcome", "worker_unavailable");
                    span.record("otel.status_code", "ERROR");
                    error!("Random Battle worker stopped before handoff");
                    self.finish_random_queue(players, false);
                    return;
                }
            };
            span.record("output.battle.id", battle.id());
            let handoff = self.handoff_roster(pending.handoffs.into_iter(), None);
            if handoff.handed_off == 0 {
                self.finish_random_queue(players, false);
                span.record("output.outcome", "handoff_failed");
                return;
            }
            let battle_id = battle.id();
            let handed_off = self.activate_battle(*battle, start, Some(request), handoff);
            for (participant, loadout) in pending.loadouts {
                self.results.bind_loadout(battle_id, participant, loadout);
            }
            self.finish_random_queue(players, true);
            span.record(
                "output.outcome",
                if handed_off == players.len() {
                    "launched"
                } else {
                    "launched_partial"
                },
            );
        });
    }
}
