use super::avatar::{
    IMPACT_DESTRUCTION_HEALTH, RAMMING_ATTACK_REASON, WORLD_COLLISION_ATTACK_REASON,
};
use super::motion::MotionUpdate;
use super::physics::VehicleImpact;
use super::*;
use crate::application::feedback::{DamageFeedback, DamageSource};
use crate::domain::devices::{Criticals, DeviceEvent, DeviceStrike};
use crate::domain::ramming::{self, RammingDamage, RammingVehicle};
use tracing::Span;

mod feedback;
pub(super) use feedback::RammingFeedback;

struct RammedVehicle {
    participant: ParticipantId,
    entity: u32,
    attacker: u32,
    reason: u8,
    previous: i16,
    visible_health: i16,
    lost: u16,
    criticals: Criticals,
}

impl Participant {
    fn take_ramming_damage(
        &mut self,
        participant: ParticipantId,
        damage: u16,
        attribution: (u32, u8),
        strikes: &[Option<DeviceStrike>],
        now: Instant,
        cause: &Span,
    ) -> RammedVehicle {
        let (attacker, reason) = attribution;
        let previous = self.tank.health;
        let health = if damage > 0 && previous > 0 {
            let (_, health) = self.apply_damage(damage, now, cause);
            self.impact_death_reason = (health == 0).then_some(reason);
            if health > 0
                && health < previous
                && self.tank.parameters.auto_flip_enabled
                && self.tank.is_tipped()
                && reason == RAMMING_ATTACK_REASON
            {
                self.tank.recovery = Default::default();
                self.overturn_parent = Some(cause.clone());
            }
            health
        } else {
            previous
        };
        let criticals = self.apply_impact_criticals(
            strikes,
            self.tank
                .parameters
                .ramming_injured_crew_traverse_multiplier,
            now,
            cause,
        );
        RammedVehicle {
            participant,
            entity: self.vehicle.entity_id,
            attacker,
            reason,
            previous,
            visible_health: self.visible_health(),
            criticals,
            lost: (previous - health) as u16,
        }
    }
}

impl Battle {
    pub(super) fn resolve_ramming(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        now: Instant,
        motions: &[MotionUpdate],
    ) {
        let mut impacts: Vec<_> = motions.iter().flat_map(|motion| &motion.impacts).collect();
        if impacts.is_empty() {
            return;
        }
        impacts.sort_unstable_by_key(|impact| (impact.substep, impact.participants.map(|id| id.0)));
        let parents: HashMap<_, _> = motions
            .iter()
            .filter_map(|m| Some((m.client, m.parent.as_ref()?)))
            .collect();
        for substep in impacts.chunk_by(|a, b| a.substep == b.substep) {
            if self.round.phase != RoundPhase::Battle {
                break;
            }
            // Rapier solved these contacts simultaneously. A vehicle destroyed by one of
            // them still transfers its impact to every other vehicle it hit in this solve.
            let live: HashSet<_> = self
                .players
                .iter()
                .filter_map(|(&id, p)| (p.tank.health > 0 && !p.observer).then_some(id))
                .collect();
            let mut lethal_impacts = Vec::new();
            for &impact in substep {
                let ids = impact.participants;
                if ids[0] == ids[1] || !ids.iter().any(|id| live.contains(id)) {
                    continue;
                }
                let [lead, other] = impact.initiator_order();
                let parent = parents
                    .get(&ids[lead])
                    .or_else(|| parents.get(&ids[other]))
                    .copied();
                if let Some(cause) =
                    self.resolve_vehicle_impact(delivery, wire, battle_id, now, impact, parent)
                {
                    lethal_impacts.push(cause);
                }
            }
            if let Some(cause) = lethal_impacts.pop() {
                cause.in_scope(|| {
                    self.check_round_result(delivery, battle_id, now, RoundEvent::VehicleDestroyed)
                });
                if let Some(finish) = &self.finish_span {
                    for other in lethal_impacts {
                        finish.follows_from(other.id());
                    }
                }
            }
        }
    }

    fn resolve_vehicle_impact(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        now: Instant,
        impact: &VehicleImpact,
        parent: Option<&Span>,
    ) -> Option<Span> {
        let [first, second] = impact.participants;
        let [Some(a), Some(b)] = self.players.get_disjoint_mut([&first, &second]) else {
            return None;
        };
        let allied = a.team == b.team;
        let span = tracing::info_span!(parent: parent.unwrap_or(&Span::none()), "battles.ramming",
            ddd.bounded_context.name = "battles", input.battle.id = battle_id,
            input.ramming.first_vehicle = a.vehicle.entity_id, input.ramming.second_vehicle = b.vehicle.entity_id,
            input.ramming.pressure_impulse_kns = impact.pressure_impulse_kns,
            input.ramming.closing_speed_mps = impact.closing_speed_mps, input.ramming.allied = allied,
            input.ramming.first_wreck = a.tank.health <= 0, input.ramming.second_wreck = b.tank.health <= 0,
            input.battle.friendly_fire = self.parameters.friendly_fire,
            input.ramming.first_armor_mm = tracing::field::Empty, input.ramming.second_armor_mm = tracing::field::Empty,
            input.ramming.first_dealt_multiplier = a.tank.performance.as_ref().map(|p| p.ramming.damage_dealt_factor),
            input.ramming.first_received_multiplier = a.tank.performance.as_ref().map(|p| p.ramming.damage_received_factor),
            input.ramming.second_dealt_multiplier = b.tank.performance.as_ref().map(|p| p.ramming.damage_dealt_factor),
            input.ramming.second_received_multiplier = b.tank.performance.as_ref().map(|p| p.ramming.damage_received_factor),
            output.devices.damaged = tracing::field::Empty,
            output.devices.destroyed = tracing::field::Empty,
            output.crew.injured = tracing::field::Empty,
            output.ramming.energy_kj = tracing::field::Empty,
            output.ramming.first_damage_hp = tracing::field::Empty, output.ramming.second_damage_hp = tracing::field::Empty,
            output.recipients.count = tracing::field::Empty, output.delivered.count = tracing::field::Empty,
            output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty);
        let _entered = span.enter();
        let damage = impact.damage([a, b], allied, &self.parameters, &span);
        let survives = [
            a.tank.health.max(0) as u16 > damage.hp[0],
            b.tank.health.max(0) as u16 > damage.hp[1],
        ];
        let opponents = [
            (b.vehicle.entity_id, b.tank.health),
            (a.vehicle.entity_id, a.tank.health),
        ];
        let hits = [(a, first, 0), (b, second, 1)].map(|(player, id, i)| {
            let hp = damage.hp[i];
            let (opponent, previous_opponent_hp) = opponents[i];
            let wreck_pressure = impact.pressure_impulse_kns.is_some()
                && (previous_opponent_hp <= 0 || (survives[i] && !survives[1 - i]));
            let attribution = if wreck_pressure {
                (player.vehicle.entity_id, WORLD_COLLISION_ATTACK_REASON)
            } else {
                (opponent, RAMMING_ATTACK_REASON)
            };
            let strikes = if wreck_pressure {
                [None; 2]
            } else {
                ramming::critical_strikes(
                    (hp, damage.suspension_hp[i]),
                    player.tank.max_health,
                    impact.local_points[i],
                    impact.local_normals[i],
                    impact.turret_contacts[i],
                    || {
                        if hp < player.tank.health.max(0) as u16 {
                            let yaw = if impact.turret_contacts[i] {
                                impact.turret_yaw[i]
                            } else {
                                player.tank.turret_yaw()
                            };
                            player.impact_armor.nearest_crew(
                                &player.tank,
                                impact.local_points[i],
                                yaw,
                            )
                        } else {
                            None
                        }
                    },
                    &self.parameters,
                )
            };
            player.take_ramming_damage(id, hp, attribution, &strikes, now, &span)
        });
        span.record(
            "output.devices.damaged",
            hits.iter()
                .map(|hit| u32::from(hit.criticals.damaged))
                .sum::<u32>(),
        );
        span.record(
            "output.devices.destroyed",
            hits.iter()
                .map(|hit| u32::from(hit.criticals.destroyed))
                .sum::<u32>(),
        );
        span.record(
            "output.crew.injured",
            hits.iter()
                .map(|hit| u32::from(hit.criticals.crew))
                .sum::<u32>(),
        );
        span.record("output.ramming.energy_kj", damage.energy_kilojoules);
        span.record("output.ramming.first_damage_hp", hits[0].lost);
        span.record("output.ramming.second_damage_hp", hits[1].lost);
        let (recipients, delivered) = impact.publish(
            delivery,
            wire,
            self,
            &hits,
            damage.energy_kilojoules,
            (
                now,
                now.saturating_duration_since(self.started_at).as_secs_f32(),
            ),
        );
        for victim in &hits {
            if victim.reason == RAMMING_ATTACK_REASON {
                self.publish_spotting_assist(
                    delivery,
                    victim.attacker,
                    victim.entity,
                    victim.lost,
                    victim.reason,
                );
            }
            self.publish_parked_collision_damage(
                delivery,
                wire,
                victim.participant,
                &victim.criticals,
                victim.hud_source(),
                (
                    now,
                    now.saturating_duration_since(self.started_at).as_secs_f32(),
                ),
            );
            if victim.lost > 0 && victim.visible_health == IMPACT_DESTRUCTION_HEALTH {
                span.in_scope(|| {
                    self.publish_death(
                        delivery,
                        wire,
                        victim.participant,
                        victim.attacker,
                        victim.previous,
                        victim.reason,
                    )
                });
            }
        }
        span.record("output.recipients.count", recipients);
        span.record("output.delivered.count", delivered);
        span.record(
            "output.outcome",
            if delivered < recipients {
                "delivery_failed"
            } else if hits.iter().any(|hit| hit.lost > 0) {
                "damaged"
            } else if allied {
                "allied_contact"
            } else {
                "no_damage"
            },
        );
        hits.iter()
            .any(|hit| hit.lost > 0 && hit.visible_health == IMPACT_DESTRUCTION_HEALTH)
            .then(|| span.clone())
    }
}

impl VehicleImpact {
    fn initiator_order(&self) -> [usize; 2] {
        if self.approach_mps[1] > self.approach_mps[0] {
            [1, 0]
        } else {
            [0, 1]
        }
    }

    fn damage(
        &self,
        players: [&Participant; 2],
        allied: bool,
        parameters: &BattleParameters,
        span: &Span,
    ) -> RammingDamage {
        if let Some(impulse_kns) = self.pressure_impulse_kns {
            let both_live = players.iter().all(|player| player.tank.health > 0);
            return if both_live && allied && !parameters.friendly_fire {
                RammingDamage::default()
            } else {
                ramming::pressure(
                    impulse_kns,
                    players.map(|p| {
                        p.tank
                            .performance
                            .as_ref()
                            .map(|p| p.ramming)
                            .unwrap_or_default()
                    }),
                    parameters,
                )
            };
        }
        let mut vehicles = players.map(|p| RammingVehicle {
            mass_kg: p.tank.effective_mass_kg(),
            armor_mm: 0.0,
            modifiers: p
                .tank
                .performance
                .as_ref()
                .map(|profile| profile.ramming)
                .unwrap_or_default(),
        });
        let mut potential = ramming::resolve(self.closing_speed_mps, vehicles, parameters);
        if allied && !parameters.friendly_fire {
            potential.hp = [0; 2];
            return potential;
        }
        if potential.hp == [0; 2] || parameters.ramming_armor_absorption_per_mm == 0.0 {
            return potential;
        }
        for (i, attribute) in [
            "input.ramming.first_armor_mm",
            "input.ramming.second_armor_mm",
        ]
        .into_iter()
        .enumerate()
        {
            if potential.hp[i] > 0 && players[i].tank.health > 0 {
                vehicles[i].armor_mm = players[i].impact_armor.thickness_mm(
                    &players[i].tank,
                    self.local_points[i],
                    self.local_normals[i],
                    self.turret_contacts[i],
                    self.turret_yaw[i],
                );
                span.record(attribute, vehicles[i].armor_mm);
            }
        }
        ramming::resolve(self.closing_speed_mps, vehicles, parameters)
    }

    fn publish(
        &self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle: &mut Battle,
        hits: &[RammedVehicle; 2],
        energy_kj: f32,
        clock: (Instant, f32),
    ) -> (usize, usize) {
        let effects = self.initiator_order().map(|i| hits[i].entity);
        let mut recipients = 0;
        let mut delivered = 0;
        for (&peer, viewer) in battle.players.iter().filter(|(_, p)| p.entered) {
            let target = effects
                .into_iter()
                .find(|id| viewer.visible_vehicles.contains(id));
            let effect = target.filter(|_| self.pressure_impulse_kns.is_none());
            if effect.is_none()
                && !hits.iter().any(|hit| {
                    hit.lost > 0
                        && (peer == hit.participant
                            || viewer.visible_vehicles.contains(&hit.entity))
                })
            {
                continue;
            }
            recipients += 1;
            let result = (|| -> Result<()> {
                if let Some(entity) = effect {
                    publish_effect(delivery, peer, entity, energy_kj, self)?;
                }
                for victim in hits {
                    victim.publish(delivery, wire, peer, viewer)?;
                    if let Some(player) = battle.players.get(&victim.participant) {
                        let events = victim.criticals.hud_events();
                        if viewer.visible_vehicles.contains(&victim.entity)
                            && events[..2].contains(&Some(DeviceEvent::Broken))
                        {
                            wire.publish_broken_tracks(
                                delivery,
                                peer,
                                victim.entity,
                                &player.tank,
                            )?;
                        }
                        if peer == victim.participant && !victim.criticals.injured_crew.is_empty() {
                            wire.publish_crew_damage(
                                delivery,
                                peer,
                                victim.criticals.injured_crew.iter().copied(),
                                victim.hud_source(),
                            )?;
                        }
                        if peer == victim.participant && events.iter().any(Option::is_some) {
                            wire.publish_device_damage(
                                delivery,
                                peer,
                                &player.tank,
                                events,
                                victim.hud_source(),
                                clock,
                            )?;
                        }
                    }
                }
                for victim in hits {
                    if let Some(feedback) = victim.feedback(viewer) {
                        battle.ramming_feedback.record(
                            delivery,
                            peer,
                            feedback,
                            clock.0,
                            viewer.visible_vehicles.contains(&feedback.other_vehicle),
                        )?;
                    }
                }
                Ok(())
            })();
            match result {
                Ok(()) => delivered += 1,
                Err(error) => {
                    Span::current().record("otel.status_code", "ERROR");
                    error!(%error, "Ramming delivery failed");
                    battle.ramming_feedback.clear(peer);
                    delivery.disconnect(peer);
                }
            }
        }
        (recipients, delivered)
    }
}

impl RammedVehicle {
    fn hud_source(&self) -> wire::DamageInfoSource {
        if self.reason == WORLD_COLLISION_ATTACK_REASON {
            wire::DamageInfoSource::WorldCollision(self.attacker)
        } else {
            wire::DamageInfoSource::Ramming(self.attacker)
        }
    }

    fn publish(
        &self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        viewer: &Participant,
    ) -> Result<()> {
        if self.lost == 0 {
            return Ok(());
        }
        if self.visible_health > 0 && viewer.visible_vehicles.contains(&self.entity) {
            wire.publish_vehicle_health(
                delivery,
                peer,
                self.entity,
                (self.previous, self.visible_health),
                self.attacker,
                self.reason,
            )?;
        }
        if self.visible_health > 0 && peer == self.participant {
            wire.publish_own_health(
                delivery,
                peer,
                self.entity,
                self.visible_health,
                self.reason as i8,
            )?;
        }
        if let Some(feedback) = self.feedback(viewer) {
            let criticals = self
                .criticals
                .device_hits
                .iter()
                .filter(|hit| matches!(hit.damage, crate::domain::devices::DeviceDamage::Critical))
                .fold(self.criticals.destroyed, |count, _| count.saturating_add(1));
            if criticals > 0 {
                if let Some(bot) = delivery.bot(peer) {
                    let vehicle = if viewer.visible_vehicles.contains(&feedback.other_vehicle) {
                        feedback.other_vehicle
                    } else {
                        0
                    };
                    bot.send_combat(crate::application::bots::BotCombatEvent::CriticalHit {
                        vehicle,
                        criticals,
                        received: feedback.received,
                        reason: self.reason,
                    });
                } else {
                    delivery.send_avatar(
                        peer,
                        AvatarUpdate::BattleEvents(vec![avatar::BattleEvent::critical_hit(
                            feedback.other_vehicle,
                            criticals,
                            feedback.received,
                            DamageSource::Ramming,
                        )]),
                    )?;
                }
            }
        }
        Ok(())
    }

    fn feedback(&self, viewer: &Participant) -> Option<DamageFeedback> {
        if self.lost == 0 || self.reason == WORLD_COLLISION_ATTACK_REASON {
            return None;
        }
        let source = viewer.feedback_vehicle();
        let received = source == self.entity;
        (received || (source == self.attacker && viewer.visible_vehicles.contains(&self.entity)))
            .then_some(DamageFeedback {
                other_vehicle: if received { self.attacker } else { self.entity },
                amount: self.lost,
                count: 1,
                received,
                source: DamageSource::Ramming,
            })
    }
}

fn publish_effect(
    delivery: &mut impl ArenaDelivery,
    peer: ParticipantId,
    entity: u32,
    energy_kj: f32,
    impact: &VehicleImpact,
) -> Result<()> {
    Ok(delivery.arena_vehicle_method(
        peer,
        entity,
        "showRammingEffect",
        vec![
            ScriptValue::Float32(energy_kj),
            ScriptValue::Float32(impact.closing_speed_mps),
            ScriptValue::Vector3(impact.world_point),
        ],
    )?)
}
