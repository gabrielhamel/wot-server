use super::{motion::MotionUpdate, *};
use crate::domain::drowning::{DrowningTransition, Immersion, advance as advance_countdown};
use crate::domain::hazards::DrowningExpiry;

pub(super) struct Drowning {
    pub(super) warning: DrownWarning,
    pub(super) span: tracing::Span,
    pub(super) pusher: Option<u32>,
}

impl Participant {
    pub(super) fn drown_warning(&self) -> Option<DrownWarning> {
        self.drowning.as_ref().map(|state| state.warning)
    }

    pub(super) fn drowning_death_span(
        &self,
        motions: &[MotionUpdate],
        peer: ParticipantId,
        battle_id: u32,
    ) -> tracing::Span {
        self.drowning
            .as_ref()
            .map(|state| state.span.clone())
            .unwrap_or_else(|| {
                drowning_span(
                    motions,
                    peer,
                    battle_id,
                    self.vehicle.entity_id,
                    Duration::from_secs_f32(self.tank.parameters.drowning_seconds),
                )
            })
    }

    pub(super) fn active_track_attacker(&self, now: Instant) -> Option<u32> {
        crate::domain::devices::TRACKS
            .into_iter()
            .zip(self.tracked_by)
            .filter_map(|(track, source)| {
                let (hit, attacker) = source?;
                let (start, end) = self.tank.condition.repair(track)?;
                (start == hit && now < end).then_some((hit, attacker))
            })
            .max()
            .map(|(_, attacker)| attacker)
    }
}

impl Battle {
    pub(super) fn advance_drowning(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        now: Instant,
        motions: &[MotionUpdate],
    ) -> HashMap<ParticipantId, DrowningExpiry> {
        if !self.parameters.drowning_enabled {
            return HashMap::new();
        }
        let duration = Duration::from_secs_f32(self.parameters.drowning_seconds);
        let arena_time = now.saturating_duration_since(self.started_at);
        let mut drowned = HashMap::new();
        let mut transitions = Vec::new();
        for (&peer, player) in &self.players {
            if !player.has_combat_vehicle() || player.tank.health <= 0 {
                continue;
            }
            let previous = player.drown_warning();
            let [mut warning, engine] = player.tank.water_sensor_points();
            if previous.is_none() {
                warning.y += self.parameters.drowning_warning_entry_margin_metres;
            }
            let immersion = if self.ground.submerged(engine) {
                Immersion::Deep
            } else if self.ground.submerged(warning) {
                Immersion::Shallow
            } else {
                Immersion::Dry
            };
            let transition = advance_countdown(previous, immersion, arena_time, duration);
            if transition != DrowningTransition::Unchanged {
                let pusher = if immersion == Immersion::Deep
                    && !matches!(previous, Some(DrownWarning::Danger { .. }))
                {
                    self.physics.environmental_pusher(peer)
                } else {
                    player.drowning.as_ref().and_then(|state| state.pusher)
                };
                transitions.push((peer, transition, pusher));
            }
        }
        for (peer, transition, pusher) in transitions {
            let Some(player) = self.players.get_mut(&peer) else {
                continue;
            };
            let entity = player.vehicle.entity_id;
            match transition {
                DrowningTransition::Unchanged => (),
                DrowningTransition::Changed(warning) => {
                    let span = player
                        .drowning
                        .take()
                        .map(|state| state.span)
                        .unwrap_or_else(|| {
                            drowning_span(motions, peer, battle_id, entity, duration)
                        });
                    if player.entered || !delivery.observer_huds().following(peer).is_empty() {
                        span.in_scope(|| {
                            publish_warning(
                                delivery,
                                wire,
                                peer,
                                warning,
                                arena_time.as_secs_f64(),
                                player.entered,
                            )
                        });
                    }
                    if let Some(warning) = warning {
                        player.drowning = Some(Drowning {
                            warning,
                            span,
                            pusher,
                        });
                    } else {
                        span.record("output.outcome", "surfaced");
                    }
                }
                DrowningTransition::Drowned { deadline } => {
                    drowned.insert(
                        peer,
                        DrowningExpiry {
                            deadline,
                            track_attacker: player.active_track_attacker(now),
                            pusher,
                        },
                    );
                }
            }
        }
        drowned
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

pub(super) fn publish_warning(
    delivery: &mut impl ArenaDelivery,
    wire: &ArenaWire,
    peer: ParticipantId,
    warning: Option<DrownWarning>,
    time: f64,
    driver_entered: bool,
) {
    if let Err(error) = wire.publish_drowning(delivery, peer, warning, time, driver_entered) {
        tracing::Span::current().record("otel.status_code", "ERROR");
        error!(%error, "Drowning warning delivery failed");
        delivery.disconnect(peer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::hazards::HazardDeath;
    use wot_screenplay::Actor;

    #[test]
    fn drowning_credits_the_shooter_only_while_the_shot_keeps_the_track_broken() {
        let start = Instant::now();
        let mut victim = Actor::named("Tracked driver").who_can(test_arena::participant(2, 2));
        victim.attempts_to(|player| test_arena::break_left_track(player, start, 1.0, 12));
        for (millis, attacker) in [(500, 12), (1000, 22), (2000, 22)] {
            let deadline = Duration::from_millis(millis);
            let death = victim.asks(|player| {
                let expiry = DrowningExpiry {
                    deadline,
                    track_attacker: player.active_track_attacker(start + deadline),
                    pusher: None,
                };
                HazardDeath::resolve(player.vehicle.entity_id, deadline, Some(&expiry), None)
            });
            assert_eq!(death, Some(HazardDeath::Drowning { attacker }));
        }
    }
}
