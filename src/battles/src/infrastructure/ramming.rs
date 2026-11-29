use super::avatar::{BattleEvent, RAMMING_ATTACK_REASON, RAMMING_DESTRUCTION_HEALTH};
use super::motion::MotionUpdate;
use super::physics::VehicleImpact;
use super::*;
use crate::domain::devices::{Criticals, DeviceDamage, DeviceEvent, DeviceStrike};
use crate::domain::ramming::{self, RammingDamage, RammingVehicle};
use tracing::Span;

struct RammedVehicle {
    participant: ParticipantId,
    entity: u32,
    row: usize,
    previous: i16,
    visible_health: i16,
    lost: u16,
    fire_stopped: bool,
    criticals: Criticals,
}

impl Participant {
    pub(super) fn visible_health(&self) -> i16 {
        if self.rammed_to_death {
            RAMMING_DESTRUCTION_HEALTH
        } else {
            self.tank.health
        }
    }

    fn take_ramming_damage(
        &mut self,
        participant: ParticipantId,
        damage: u16,
        strikes: &[Option<DeviceStrike>],
        now: Instant,
        cause: &Span,
    ) -> RammedVehicle {
        let previous = self.tank.health;
        let health = if damage > 0 && previous > 0 {
            let (_, health) = self.apply_damage(damage, now, cause);
            self.rammed_to_death = health == 0;
            health
        } else {
            previous
        };
        let criticals = if health > 0 {
            self.tank.apply_ramming_criticals(strikes, now)
        } else {
            Criticals::default()
        };
        for (parent, event) in self
            .device_hud_repair_parents
            .iter_mut()
            .zip(critical_events(&criticals))
        {
            if event.is_some_and(DeviceEvent::starts_repair) {
                *parent = Some(cause.clone());
            }
        }
        if self.device_repair_parent.is_none() && self.tank.condition.has_other_device_repair() {
            self.device_repair_parent = Some(cause.clone());
        }
        RammedVehicle {
            participant,
            entity: self.vehicle.entity_id,
            row: self.roster_row,
            previous,
            visible_health: self.visible_health(),
            criticals,
            lost: (previous - health) as u16,
            fire_stopped: health == 0 && previous > 0 && self.active_fire.take().is_some(),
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
                if ids[0] == ids[1] || !ids.iter().all(|id| live.contains(id)) {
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
                cause.in_scope(|| self.finish_elimination(delivery, battle_id, now));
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
            input.ramming.closing_speed_mps = impact.closing_speed_mps, input.ramming.allied = allied,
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
        let hits = [(a, first, 0), (b, second, 1)].map(|(player, id, i)| {
            let hp = damage.hp[i];
            let strikes = ramming::critical_strikes(
                hp,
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
                        player
                            .ramming_armor
                            .nearest_crew(&player.tank, impact.local_points[i], yaw)
                    } else {
                        None
                    }
                },
                &self.parameters,
            );
            player.take_ramming_damage(id, hp, &strikes, now, &span)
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
            &self.players,
            &hits,
            damage.energy_kilojoules,
            (
                now,
                now.saturating_duration_since(self.started_at).as_secs_f32(),
            ),
        );
        span.record("output.recipients.count", recipients);
        span.record("output.delivered.count", delivered);
        span.record(
            "output.outcome",
            if delivered < recipients {
                "delivery_failed"
            } else if allied {
                "allied_contact"
            } else if hits.iter().any(|hit| hit.lost > 0) {
                "damaged"
            } else {
                "no_damage"
            },
        );
        hits.iter()
            .any(|hit| hit.lost > 0 && hit.visible_health == RAMMING_DESTRUCTION_HEALTH)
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
        if allied {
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
                vehicles[i].armor_mm = players[i].ramming_armor.thickness_mm(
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
        players: &HashMap<ParticipantId, Participant>,
        hits: &[RammedVehicle; 2],
        energy_kj: f32,
        clock: (Instant, f32),
    ) -> (usize, usize) {
        let effects = self.initiator_order().map(|i| hits[i].entity);
        let mut recipients = 0;
        let mut delivered = 0;
        for (&peer, viewer) in players.iter().filter(|(_, p)| p.entered) {
            let target = effects
                .into_iter()
                .find(|id| viewer.visible_vehicles.contains(id));
            if target.is_none() && !self.participants.contains(&peer) {
                continue;
            }
            recipients += 1;
            let result = (|| -> Result<()> {
                if let Some(entity) = target {
                    publish_effect(delivery, peer, entity, energy_kj, self)?;
                }
                for (victim, attacker) in [(&hits[0], &hits[1]), (&hits[1], &hits[0])] {
                    victim.publish(delivery, wire, peer, viewer, attacker)?;
                    if let Some(player) = players.get(&victim.participant) {
                        let events = critical_events(&victim.criticals);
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
                        if peer == victim.participant && events.iter().any(Option::is_some) {
                            wire.publish_device_damage(
                                delivery,
                                peer,
                                &player.tank,
                                events,
                                attacker.entity,
                                clock,
                            )?;
                        }
                    }
                }
                Ok(())
            })();
            match result {
                Ok(()) => delivered += 1,
                Err(error) => {
                    Span::current().record("otel.status_code", "ERROR");
                    error!(%error, "Ramming delivery failed");
                    delivery.disconnect(peer);
                }
            }
        }
        (recipients, delivered)
    }
}

impl RammedVehicle {
    fn publish(
        &self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        viewer: &Participant,
        attacker: &Self,
    ) -> Result<()> {
        if self.lost == 0 {
            return Ok(());
        }
        if viewer.visible_vehicles.contains(&self.entity) {
            wire.publish_vehicle_health(
                delivery,
                peer,
                self.entity,
                (self.previous, self.visible_health),
                attacker.entity,
                RAMMING_ATTACK_REASON,
            )?;
            if self.fire_stopped {
                wire.publish_fire_stop(delivery, peer, self.row)?;
            }
        }
        let own = peer == self.participant;
        if own {
            wire.publish_own_health(
                delivery,
                peer,
                self.entity,
                self.visible_health,
                RAMMING_ATTACK_REASON as i8,
            )?;
        }
        if own || peer == attacker.participant {
            let other = if own { attacker.entity } else { self.entity };
            delivery.send_avatar(
                peer,
                AvatarUpdate::BattleEvents(BattleEvent::ramming_damage(other, self.lost, own)),
            )?;
        }
        Ok(())
    }
}

fn critical_events(criticals: &Criticals) -> [Option<DeviceEvent>; 4] {
    [
        criticals.tracks[0],
        criticals.tracks[1],
        criticals.engine.and_then(DeviceDamage::change),
        criticals.fuel.and_then(DeviceDamage::change),
    ]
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
