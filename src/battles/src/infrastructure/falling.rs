use super::avatar::WORLD_COLLISION_ATTACK_REASON;
use super::motion::MotionUpdate;
use super::*;
use crate::domain::{devices::DeviceEvent, falling};
use tracing::Span;

impl Battle {
    pub(super) fn resolve_landings(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        now: Instant,
        motions: &[MotionUpdate],
    ) {
        if self.round.phase != RoundPhase::Battle {
            return;
        }
        let mut lethal = Vec::new();
        for motion in motions {
            let Some(landing) = motion.landing else {
                continue;
            };
            let Some(player) = self
                .players
                .get_mut(&motion.client)
                .filter(|p| p.tank.health > 0)
            else {
                continue;
            };
            let entity = player.vehicle.entity_id;
            let max_hp = player.tank.max_health;
            let parent = motion.landing_parent.as_ref().or(self.launch.as_ref());
            let module = falling::contact_module(landing.point, landing.outward, landing.turret);
            let span = tracing::info_span!(parent: parent.unwrap_or(&Span::none()), "battles.fall_damage",
                ddd.bounded_context.name = "battles", input.battle.id = battle_id, input.entity_id = entity,
                input.fall.airtime_seconds = landing.airtime_seconds, input.fall.descent_mps = landing.descent_mps,
                input.health.maximum = max_hp, input.fall.contact_module = ?module,
                output.damage = tracing::field::Empty, output.devices.damaged = tracing::field::Empty,
                output.devices.destroyed = tracing::field::Empty, output.crew.injured = tracing::field::Empty,
                output.delivered.count = tracing::field::Empty, output.outcome = tracing::field::Empty,
                otel.status_code = tracing::field::Empty);
            let _entered = span.enter();
            let damage = falling::damage(landing.descent_mps, max_hp, &self.parameters);
            if damage == 0 {
                span.record("output.damage", 0);
                span.record("output.delivered.count", 0);
                span.record("output.outcome", "no_damage");
                continue;
            }
            let (previous, health) = player.apply_damage(damage, now, &span);
            player.impact_death_reason = (health == 0).then_some(WORLD_COLLISION_ATTACK_REASON);
            if health == 0 {
                span.record("output.damage", previous);
                span.record("output.devices.damaged", 0);
                span.record("output.devices.destroyed", 0);
                span.record("output.crew.injured", 0);
                span.record("output.delivered.count", 0);
                span.record("output.outcome", "destroyed");
                self.publish_death(
                    delivery,
                    wire,
                    motion.client,
                    entity,
                    previous,
                    WORLD_COLLISION_ATTACK_REASON,
                );
                lethal.push(span.clone());
                continue;
            }
            let strikes =
                falling::critical_strikes(damage, max_hp, module, &self.parameters, || {
                    player.impact_armor.nearest_crew(
                        &player.tank,
                        landing.point,
                        player.tank.turret_yaw(),
                    )
                });
            let criticals = player.apply_impact_criticals(
                &strikes,
                self.parameters.fall_injured_crew_traverse_multiplier,
                now,
                &span,
            );
            span.record("output.devices.damaged", criticals.damaged);
            span.record("output.devices.destroyed", criticals.destroyed);
            span.record("output.crew.injured", criticals.crew);
            let events = criticals.hud_events();
            let broke_track = events[..2].contains(&Some(DeviceEvent::Broken));
            let Some(player) = self.players.get(&motion.client) else {
                continue;
            };
            let clock = (
                now,
                now.saturating_duration_since(self.started_at).as_secs_f32(),
            );
            let mut delivered = 0;
            let mut outcome = "damaged";
            for (&peer, viewer) in self.players.iter().filter(|(_, p)| p.entered) {
                let visible = viewer.visible_vehicles.contains(&entity);
                if !visible && peer != motion.client {
                    continue;
                }
                let result = (|| -> Result<()> {
                    if visible {
                        wire.publish_vehicle_health(
                            delivery,
                            peer,
                            entity,
                            (previous, health),
                            entity,
                            WORLD_COLLISION_ATTACK_REASON,
                        )?;
                        if broke_track {
                            wire.publish_broken_tracks(delivery, peer, entity, &player.tank)?;
                        }
                    }
                    if peer == motion.client {
                        wire.publish_own_health(
                            delivery,
                            peer,
                            entity,
                            health,
                            WORLD_COLLISION_ATTACK_REASON as i8,
                        )?;
                        if !criticals.injured_crew.is_empty() {
                            wire.publish_crew_damage(
                                delivery,
                                peer,
                                criticals.injured_crew.iter().copied(),
                                wire::DamageInfoSource::WorldCollision(entity),
                            )?;
                        }
                        if events.iter().any(Option::is_some) {
                            wire.publish_device_damage(
                                delivery,
                                peer,
                                &player.tank,
                                events,
                                wire::DamageInfoSource::WorldCollision(entity),
                                clock,
                            )?;
                        }
                    }
                    Ok(())
                })();
                match result {
                    Ok(()) => delivered += 1,
                    Err(error) => {
                        outcome = "delivery_failed";
                        span.record("otel.status_code", "ERROR");
                        error!(%error, "Fall damage delivery failed");
                        delivery.disconnect(peer);
                    }
                }
            }
            self.publish_parked_collision_damage(
                delivery,
                wire,
                motion.client,
                &criticals,
                wire::DamageInfoSource::WorldCollision(entity),
                clock,
            );
            span.record("output.damage", previous - health);
            span.record("output.delivered.count", delivered);
            span.record("output.outcome", outcome);
        }
        if let Some(cause) = lethal.pop() {
            cause.in_scope(|| {
                self.check_round_result(delivery, battle_id, now, RoundEvent::VehicleDestroyed)
            });
            if let Some(finish) = &self.finish_span {
                for other in lethal {
                    finish.follows_from(other.id());
                }
            }
        }
    }
}
