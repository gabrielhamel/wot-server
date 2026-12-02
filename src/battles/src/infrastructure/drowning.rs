use super::{avatar::DROWNING_ATTACK_REASON, motion::MotionUpdate, *};
use crate::domain::drowning::{DrowningTransition, advance as advance_countdown};

pub(super) struct Drowning {
    pub(super) deadline: Duration,
    pub(super) span: tracing::Span,
}

impl Battle {
    pub(super) fn advance_drowning(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        now: Instant,
        motions: &[MotionUpdate],
    ) {
        if self.round.phase != RoundPhase::Battle || !self.parameters.drowning_enabled {
            return;
        }
        let duration = Duration::from_secs_f32(self.parameters.drowning_seconds);
        let arena_time = now.saturating_duration_since(self.started_at);
        let mut drowned = Vec::new();
        for (&peer, player) in &mut self.players {
            if !player.has_combat_vehicle() || player.tank.health <= 0 {
                continue;
            }
            let entity = player.vehicle.entity_id;
            let immersed = self.ground.submerged(player.tank.engine_immersion_point());
            let deadline = player.drowning.as_ref().map(|state| state.deadline);
            match advance_countdown(deadline, immersed, arena_time, duration) {
                DrowningTransition::Unchanged => (),
                DrowningTransition::Started { deadline } => {
                    let span = drowning_span(motions, peer, battle_id, entity, duration);
                    if player.entered {
                        span.in_scope(|| {
                            publish_warning(
                                delivery,
                                wire,
                                peer,
                                2,
                                [arena_time.as_secs_f64(), deadline.as_secs_f64()],
                            )
                        });
                    }
                    player.drowning = Some(Drowning { deadline, span });
                }
                DrowningTransition::Surfaced => {
                    if let Some(state) = player.drowning.take() {
                        state.span.record("output.outcome", "surfaced");
                        if player.entered {
                            state
                                .span
                                .in_scope(|| publish_warning(delivery, wire, peer, 0, [0.0; 2]));
                        }
                    }
                }
                DrowningTransition::Drowned => {
                    let span = player
                        .drowning
                        .take()
                        .map(|state| state.span)
                        .unwrap_or_else(|| {
                            drowning_span(motions, peer, battle_id, entity, duration)
                        });
                    let (previous, _) = player.apply_damage(player.tank.health as u16, now, &span);
                    drowned.push((peer, entity, previous, span));
                }
            }
        }
        drowned.sort_unstable_by_key(|(_, entity, ..)| *entity);
        for (peer, entity, previous, span) in &drowned {
            span.in_scope(|| {
                span.record("output.outcome", "destroyed");
                self.publish_unattributed_death(
                    delivery,
                    wire,
                    *peer,
                    *entity,
                    *previous,
                    DROWNING_ATTACK_REASON,
                );
            });
        }
        if let Some((_, _, _, cause)) = drowned.last() {
            cause.in_scope(|| {
                self.check_round_result(delivery, battle_id, now, RoundEvent::VehicleDestroyed)
            });
        }
    }
}

fn drowning_span(
    motions: &[MotionUpdate],
    peer: ParticipantId,
    battle_id: u32,
    entity: u32,
    duration: Duration,
) -> tracing::Span {
    let parent = motions
        .iter()
        .find(|motion| motion.client == peer)
        .and_then(|motion| motion.parent.as_ref());
    tracing::info_span!(parent: parent.unwrap_or(&tracing::Span::none()), "battles.drowning",
        ddd.bounded_context.name = "battles", input.battle.id = battle_id, input.entity_id = entity,
        input.drowning.seconds = duration.as_secs_f64(), output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty)
}

fn publish_warning(
    delivery: &mut impl ArenaDelivery,
    wire: &ArenaWire,
    peer: ParticipantId,
    level: u8,
    times: [f64; 2],
) {
    if let Err(error) = wire.publish_drowning(delivery, peer, level, times) {
        tracing::Span::current().record("otel.status_code", "ERROR");
        error!(%error, "Drowning warning delivery failed");
        delivery.disconnect(peer);
    }
}
