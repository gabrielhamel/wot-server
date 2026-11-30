//! Routes typed battle work and delivers the worker outputs to live sessions.

use super::*;
use wot_accounts::contract::BattleVehicle;
use wot_battles::contract::{
    BattleEntityIds, BattleOutput, BattlePreparationId, BattleQueueError, ParticipantDeparture,
    VehicleLoadout,
};

const DELIVERY_BUDGET: usize = 256;
const PREPARATION_BUDGET: usize = 4;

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

impl Gateway {
    pub(super) fn observer_battle_loadout(&self) -> Option<VehicleLoadout> {
        self.catalog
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

    pub(super) fn reserve_battle_entity_ids(&mut self) -> BattleEntityIds {
        BattleEntityIds {
            avatar: self.base.reserve_entity_id(),
            vehicle: self.base.reserve_entity_id(),
            info: self.base.reserve_entity_id(),
        }
    }

    pub(super) fn poll_battles(&mut self) {
        for _ in 0..DELIVERY_BUDGET {
            let Some(output) = self.battle_worker.try_output() else {
                break;
            };
            match output {
                BattleOutput::Deliver(delivery) => {
                    let participant = delivery.participant();
                    if self.battle_participants.contains(&participant)
                        && let Some(&client) = self.battle_clients.get(&participant)
                    {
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
                    self.battle_participants.remove(participant);
                    self.battle_departures.pop_front();
                }
                Err(BattleQueueError::Full | BattleQueueError::Closed) => break,
            }
        }
        for _ in 0..PREPARATION_BUDGET {
            let Some(prepared) = self.battle_worker.try_prepared() else {
                break;
            };
            match prepared.request {
                BattlePreparationId::TrainingRoom(id) => {
                    self.complete_training_preparation(id, prepared.result)
                }
                BattlePreparationId::Admin(id) => self.complete_admin_battle(id, prepared.result),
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
            while let Some(&id) = self.pending_admin_battles.keys().next() {
                self.complete_admin_battle(id, Err(anyhow::anyhow!("{reason}")));
            }
            while let Some(&room_id) = self.pending_battle_launches.keys().next() {
                self.complete_training_preparation(room_id, Err(anyhow::anyhow!("{reason}")));
            }
        }
        if self.battle_worker.is_stopped() && !self.battle_participants.is_empty() {
            error!(
                participants = self.battle_participants.len(),
                "Battle worker stopped during active battles"
            );
            for participant in self.battle_participants.drain() {
                if let Some(&client) = self.battle_clients.get(&participant) {
                    self.base.disconnect_client(client);
                }
            }
            self.battle_departures.clear();
        }
    }

    pub(super) fn handle_battle_control(&mut self, event: base::CellMethodEvent) {
        let Some(session) = self.sessions.get(&event.client) else {
            return;
        };
        let participant = ParticipantId(session.generation);
        event.span.in_scope(|| {
            if !self.battle_participants.contains(&participant) {
                event.span.record("output.outcome", "arena_unavailable");
                return;
            }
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
        let Some(&client) = self
            .battle_participants
            .remove(&participant)
            .then(|| self.battle_clients.get(&participant))
            .flatten()
        else {
            span.record("output.outcome", "stale");
            return;
        };
        span.record("input.client.address", tracing::field::display(client));
        match departure {
            ParticipantDeparture::Entered => match self.base.reset_player(client) {
                Ok(()) => {
                    span.record("output.outcome", "garage_reset");
                    if let Some(session) = self.sessions.get_mut(&client) {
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
