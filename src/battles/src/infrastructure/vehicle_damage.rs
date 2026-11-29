use super::avatar::{BattleEvent, FIRE_ATTACK_REASON, IMPACT_DESTRUCTION_HEALTH, NO_ATTACK_REASON};
use super::*;
use crate::domain::devices::{Criticals, DeviceEvent, DeviceStrike, FireOrigin};

#[derive(Clone)]
pub(super) struct ActiveFire {
    pub attacker: u32,
    pub origin: FireOrigin,
    pub started_at: f64,
    pub span: tracing::Span,
}

impl Participant {
    pub(super) fn apply_impact_criticals(
        &mut self,
        strikes: &[Option<DeviceStrike>],
        crew_traverse: f32,
        now: Instant,
        cause: &tracing::Span,
    ) -> Criticals {
        if self.tank.health <= 0 {
            return Criticals::default();
        }
        let criticals = self
            .tank
            .apply_impact_criticals(strikes, crew_traverse, now);
        for (parent, event) in self
            .device_hud_repair_parents
            .iter_mut()
            .zip(criticals.hud_events())
        {
            if event.is_some_and(DeviceEvent::starts_repair) {
                *parent = Some(cause.clone());
            }
        }
        if self.device_repair_parent.is_none() && self.tank.condition.has_other_device_repair() {
            self.device_repair_parent = Some(cause.clone());
        }
        criticals
    }

    pub(super) fn visible_health(&self) -> i16 {
        if self.impact_death_reason.is_some() {
            IMPACT_DESTRUCTION_HEALTH
        } else {
            self.tank.health
        }
    }

    pub(super) fn apply_damage(
        &mut self,
        damage: u16,
        now: Instant,
        cause: &tracing::Span,
    ) -> (i16, i16) {
        let (previous, health) = self.tank.hit(damage, now);
        if health < previous && self.tank.parameters.regeneration {
            if let Some(pending) = self.regeneration_span.take() {
                pending.record(
                    "output.outcome",
                    if health == 0 { "destroyed" } else { "reset" },
                );
            }
            if health > 0 {
                self.regeneration_span = Some(tracing::info_span!(
                    parent: cause, "battles.regenerate_health",
                    ddd.bounded_context.name = "battles",
                    input.entity_id = self.vehicle.entity_id,
                    input.health.current = health,
                    input.health.maximum = self.tank.max_health,
                    input.battle.regeneration_delay_seconds = self.tank.parameters.regeneration_delay_seconds,
                    output.health.restored = tracing::field::Empty,
                    output.recipients.count = tracing::field::Empty,
                    output.outcome = tracing::field::Empty,
                    otel.status_code = tracing::field::Empty,
                ));
            }
        }
        if health == 0 {
            self.device_repair_parent = None;
            self.device_hud_repair_parents = Default::default();
        }
        (previous, health)
    }
}

impl Battle {
    pub(super) fn publish_fire_ignition(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        victim: ParticipantId,
    ) {
        let Some(target) = self.players.get(&victim) else {
            return;
        };
        let Some(fire) = target.active_fire.clone() else {
            return;
        };
        let vehicle = target.vehicle.entity_id;
        let row = target.roster_row;
        let mut recipients = 0;
        for (&peer, witness) in self
            .players
            .iter_mut()
            .filter(|(_, player)| player.entered && player.visible_vehicles.contains(&vehicle))
        {
            let own = peer == victim;
            let missing_root = !own && !witness.fire_roots.contains(&row);
            let result = wire.publish_fire_start(
                delivery,
                peer,
                row,
                own,
                &fire,
                missing_root.then_some(vehicle),
            );
            match result {
                Ok(()) => {
                    recipients += 1;
                    if missing_root {
                        witness.fire_roots.insert(row);
                    }
                }
                Err(error) => {
                    tracing::Span::current().record("otel.status_code", "ERROR");
                    error!(%error, "Fire ignition delivery failed");
                    delivery.disconnect(peer);
                }
            }
        }
        tracing::Span::current().record("output.fire.recipients", recipients);
    }

    pub(super) fn end_round_damage(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
    ) {
        let mut stopped = Vec::new();
        for player in self.players.values_mut() {
            if let Some(pending) = player.regeneration_span.take() {
                pending.record("output.outcome", "round_finished");
            }
            if let Some(source) = player.active_fire.take() {
                player.tank.condition.extinguish();
                stopped.push((player.vehicle.entity_id, player.roster_row, source));
            }
        }
        for (vehicle, row, source) in stopped {
            let span = tracing::info_span!(parent: &source.span, "battles.stop_vehicle_fire",
                ddd.bounded_context.name = "battles", input.battle.id = battle_id,
                input.entity_id = vehicle, input.fire.attacker_id = source.attacker,
                input.fire.origin = source.origin.name(), output.outcome = "round_finished",
                output.recipients = tracing::field::Empty, otel.status_code = tracing::field::Empty);
            span.in_scope(|| {
                let mut recipients = 0;
                for (&peer, _) in self.players.iter().filter(|(_, player)| {
                    player.entered && player.visible_vehicles.contains(&vehicle)
                }) {
                    match wire.publish_fire_stop(delivery, peer, row) {
                        Ok(()) => recipients += 1,
                        Err(error) => {
                            span.record("otel.status_code", "ERROR");
                            error!(%error, "Fire cleanup delivery failed");
                            delivery.disconnect(peer);
                        }
                    }
                }
                span.record("output.recipients", recipients);
            });
        }
    }

    pub(super) fn advance_regeneration(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        now: Instant,
    ) {
        if !self.parameters.regeneration {
            return;
        }
        let mut healed = Vec::new();
        for (&participant, player) in self.players.iter_mut().filter(|(_, p)| !p.observer) {
            if let Some(change) = player.tank.regenerate(now) {
                healed.push((
                    participant,
                    player.vehicle.entity_id,
                    change,
                    player.regeneration_span.take(),
                ));
            }
        }
        healed.sort_unstable_by_key(|(_, vehicle, ..)| *vehicle);
        for (participant, vehicle, (previous, health), span) in healed {
            let span = span.unwrap_or_else(tracing::Span::none);
            span.in_scope(|| {
                let mut delivered = 0;
                let mut outcome = "restored";
                for (&peer, viewer) in self.players.iter().filter(|(peer, viewer)| {
                    viewer.entered
                        && (**peer == participant || viewer.visible_vehicles.contains(&vehicle))
                }) {
                    let result = (|| -> Result<()> {
                        if viewer.visible_vehicles.contains(&vehicle) {
                            wire.publish_vehicle_health(
                                delivery,
                                peer,
                                vehicle,
                                (previous, health),
                                0,
                                NO_ATTACK_REASON,
                            )?;
                        }
                        if peer == participant {
                            wire.publish_own_health(
                                delivery,
                                peer,
                                vehicle,
                                health,
                                NO_ATTACK_REASON as i8,
                            )?;
                        }
                        Ok(())
                    })();
                    match result {
                        Ok(()) => delivered += 1,
                        Err(error) => {
                            outcome = "delivery_failed";
                            span.record("otel.status_code", "ERROR");
                            error!(%error, "Regenerated health delivery failed");
                            delivery.disconnect(peer);
                        }
                    }
                }
                span.record("output.health.restored", health - previous);
                span.record("output.recipients.count", delivered);
                span.record("output.outcome", outcome);
            });
        }
    }

    pub(super) fn advance_damage(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle: u32,
        now: Instant,
    ) {
        let mut updates = Vec::new();
        let mut repaired_devices = Vec::new();
        for (&peer, participant) in self.players.iter_mut().filter(|(_, participant)| {
            participant.tank.health > 0 && participant.tank.condition.active()
        }) {
            let (repairs, burn, events) = participant.tank.condition.tick(now, &self.parameters);
            let device_repairs = repairs - events.iter().flatten().count() as u8;
            if device_repairs > 0
                && let Some(parent) = &participant.device_repair_parent
            {
                tracing::info_span!(parent: parent, "battles.repair_devices",
                    ddd.bounded_context.name = "battles", input.battle.id = battle,
                    input.entity_id = participant.vehicle.entity_id,
                    output.devices.repaired = device_repairs)
                .in_scope(|| {});
            }
            if !participant.tank.condition.has_other_device_repair() {
                participant.device_repair_parent = None;
            }
            for (index, event) in events.into_iter().enumerate() {
                if let Some(event) = event
                    && let Some(parent) = participant.device_hud_repair_parents[index].take()
                {
                    repaired_devices.push((peer, index, event, parent));
                }
            }
            if let (Some(ticks), Some(source)) = (burn, participant.active_fire.as_ref()) {
                let attacker = source.attacker;
                let id = participant.vehicle.entity_id;
                let span = tracing::info_span!(parent: &source.span, "battles.vehicle_damage_tick",
                    ddd.bounded_context.name = "battles", input.battle.id = battle,
                    input.entity_id = id, input.fire.attacker_id = attacker,
                    input.fire.origin = source.origin.name(), input.fire.ticks_remaining = ticks,
                    output.damage = tracing::field::Empty, output.fire.ended = tracing::field::Empty,
                    output.recipients = tracing::field::Empty, otel.status_code = tracing::field::Empty);
                let damage = participant.tank.fire_tick_damage(ticks);
                let (previous, health) = participant.apply_damage(damage, now, &span);
                let ended = !participant.tank.condition.burning();
                if ended {
                    participant.active_fire = None;
                }
                updates.push((
                    peer,
                    id,
                    participant.roster_row,
                    attacker,
                    previous,
                    health,
                    ended,
                    span,
                ));
            }
        }
        repaired_devices.sort_unstable_by_key(|(peer, index, ..)| (peer.0, *index));
        for (peer, index, event, parent) in repaired_devices {
            let Some(player) = self
                .players
                .get(&peer)
                .filter(|player| player.tank.health > 0)
            else {
                continue;
            };
            let id = player.vehicle.entity_id;
            let is_track = index < 2;
            let span = if is_track {
                tracing::info_span!(parent: &parent, "battles.repair_track",
                    ddd.bounded_context.name = "battles", input.entity_id = id,
                    input.track.side = ["left", "right"][index], output.outcome = event.name(),
                    output.recipients = tracing::field::Empty, otel.status_code = tracing::field::Empty)
            } else {
                tracing::info_span!(parent: &parent, "battles.repair_device",
                    ddd.bounded_context.name = "battles", input.entity_id = id,
                    input.device = ["engine", "fuel_tank"][index - 2], output.outcome = event.name(),
                    output.recipients = tracing::field::Empty, otel.status_code = tracing::field::Empty)
            };
            span.in_scope(|| {
                let mut recipients = 0;
                for (&recipient, _) in self.players.iter().filter(|(recipient, player)| {
                    player.entered
                        && ((is_track && player.visible_vehicles.contains(&id))
                            || **recipient == peer)
                }) {
                    let result = (|| -> Result<()> {
                        if is_track {
                            wire.publish_broken_tracks(delivery, recipient, id, &player.tank)?;
                        }
                        if recipient == peer {
                            let mut events = [None; 4];
                            events[index] = Some(event);
                            let time = now.saturating_duration_since(self.started_at).as_secs_f32();
                            wire.publish_device_damage(
                                delivery,
                                peer,
                                &player.tank,
                                events,
                                0,
                                (now, time),
                            )?;
                        }
                        Ok(())
                    })();
                    match result {
                        Ok(()) => recipients += 1,
                        Err(error) => {
                            span.record("otel.status_code", "ERROR");
                            error!(%error, "Device repair delivery failed");
                            delivery.disconnect(recipient);
                        }
                    }
                }
                span.record("output.recipients", recipients);
            });
        }
        updates.sort_unstable_by_key(|(_, entity, ..)| *entity);
        for (victim, id, row, attacker, previous, health, ended, span) in updates {
            span.record("output.damage", previous - health);
            span.record("output.fire.ended", ended);
            span.in_scope(|| {
                let mut recipients = 0;
                for (&peer, player) in self.players.iter().filter(|(_, player)| player.entered) {
                    let result = (|| -> Result<()> {
                        if player.visible_vehicles.contains(&id) {
                            wire.publish_vehicle_health(
                                delivery,
                                peer,
                                id,
                                (previous, health),
                                attacker,
                                FIRE_ATTACK_REASON,
                            )?;
                        }
                        let own = peer == victim;
                        if own {
                            wire.publish_own_health(
                                delivery,
                                peer,
                                id,
                                health,
                                FIRE_ATTACK_REASON as i8,
                            )?;
                        }
                        if own || player.vehicle.entity_id == attacker {
                            delivery.send_avatar(
                                peer,
                                AvatarUpdate::BattleEvents(BattleEvent::fire_damage(
                                    if own { attacker } else { id },
                                    (previous - health) as u16,
                                    own,
                                )),
                            )?;
                        }
                        if ended && player.visible_vehicles.contains(&id) {
                            wire.publish_fire_stop(delivery, peer, row)?;
                        }
                        Ok(())
                    })();
                    match result {
                        Ok(()) => recipients += 1,
                        Err(error) => {
                            span.record("otel.status_code", "ERROR");
                            error!(%error, "Fire damage delivery failed");
                            delivery.disconnect(peer);
                        }
                    }
                }
                span.record("output.recipients", recipients);
                if health == 0 {
                    self.finish_elimination(delivery, battle, now);
                }
            });
        }
    }

    pub(super) fn finish_elimination(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        battle: u32,
        now: Instant,
    ) {
        if self.round.phase != RoundPhase::Battle {
            return;
        }
        let alive = |team| {
            self.players
                .values()
                .any(|p| p.team == team && !p.observer && p.tank.health > 0)
        };
        let winner = match (alive(1), alive(2)) {
            (true, true) => return,
            (true, false) => 1,
            (false, true) => 2,
            (false, false) => 0,
        };
        self.result = Some((winner, ELIMINATION));
        self.round.finish(now);
        self.publish_period(delivery, battle, now);
    }
}
