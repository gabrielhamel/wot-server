use super::{avatar::DROWNING_ATTACK_REASON, hazards::HazardDeath, motion::MotionUpdate, *};
use crate::domain::drowning::{DrowningTransition, Immersion, advance as advance_countdown};

pub(super) struct Drowning {
    pub(super) warning: DrownWarning,
    pub(super) span: tracing::Span,
    pub(super) pusher: Option<u32>,
}

impl Participant {
    pub(super) fn drown_warning(&self) -> Option<DrownWarning> {
        self.drowning.as_ref().map(|state| state.warning)
    }
    fn active_track_attacker(&self, now: Instant) -> Option<u32> {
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
    ) -> Vec<HazardDeath> {
        if !self.parameters.drowning_enabled {
            return Vec::new();
        }
        let duration = Duration::from_secs_f32(self.parameters.drowning_seconds);
        let arena_time = now.saturating_duration_since(self.started_at);
        let mut drowned = Vec::new();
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
                DrowningTransition::Drowned => {
                    let drowning_deadline = match player.drown_warning() {
                        Some(DrownWarning::Danger { deadline }) => deadline,
                        _ => arena_time,
                    };
                    if player
                        .roof_destruction_time()
                        .is_some_and(|[_, roof_deadline]| {
                            Duration::from_secs_f64(roof_deadline) < drowning_deadline
                        })
                    {
                        continue;
                    }
                    let span = player
                        .drowning
                        .as_ref()
                        .map(|state| state.span.clone())
                        .unwrap_or_else(|| {
                            drowning_span(motions, peer, battle_id, entity, duration)
                        });
                    let attacker = player
                        .active_track_attacker(now)
                        .or(pusher)
                        .unwrap_or(entity);
                    let (previous, _) = player.apply_damage(player.tank.health as u16, now, &span);
                    span.record("output.outcome", "destroyed");
                    drowned.push(HazardDeath {
                        peer,
                        entity,
                        attacker,
                        previous,
                        reason: DROWNING_ATTACK_REASON,
                        span,
                    });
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
