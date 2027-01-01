use super::avatar::{
    ABANDONED_ATTACK_REASON, FIRE_ATTACK_REASON, IMPACT_DESTRUCTION_HEALTH, NO_ATTACK_REASON,
};
use super::*;
use crate::application::feedback::{DamageFeedback, DamageSource};
use crate::domain::devices::{Criticals, DeviceEvent, DeviceStrike, FireOrigin};
use crate::domain::score;

#[derive(Clone)]
pub(super) struct ActiveFire {
    pub attacker: u32,
    pub origin: FireOrigin,
    pub started_at: f64,
    pub span: tracing::Span,
}

#[derive(Clone, Copy)]
pub(super) struct VehicleDeath {
    pub victim: u32,
    pub attacker: u32,
    pub reason: u8,
    pub hull_health: i16,
}

impl Participant {
    pub(super) fn track_targeting_change<T>(
        &mut self,
        cause: Option<&tracing::Span>,
        update: impl FnOnce(&mut Tank) -> T,
    ) -> T {
        let before = self.tank.targeting_modifiers();
        let result = update(&mut self.tank);
        let after = self.tank.targeting_modifiers();
        if !self.departed && before != after {
            let cause = cause.cloned().unwrap_or_else(tracing::Span::current);
            if self.entered && (self.server_marker || self.auto_aim.is_some()) {
                self.pending_marker = Some(cause.clone());
            }
            self.targeting_parent = (after != self.last_targeting).then_some(cause);
        }
        result
    }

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
        let criticals = self.track_targeting_change(Some(cause), |tank| {
            tank.apply_impact_criticals(strikes, crew_traverse, now)
        });
        self.retain_device_repair_causes(&criticals, cause);
        criticals
    }

    pub(super) fn apply_projectile_criticals(
        &mut self,
        strikes: &[Option<DeviceStrike>],
        nonpenetrating: bool,
        attacker: u32,
        now: Instant,
        cause: &tracing::Span,
    ) -> Criticals {
        let mut remaining_crew_injuries = (self.crew_size as f64
            * f64::from(self.tank.parameters.blast_crew_injury_fraction))
        .ceil() as usize;
        let mut eligible = [None; crate::domain::devices::DEVICE_STRIKE_CAPACITY];
        for (slot, &strike) in eligible.iter_mut().zip(strikes) {
            if let Some(hit) = strike
                && nonpenetrating
                && hit.explosion
                && matches!(hit.device, wot_shared_kernel::Device::Crew(_))
            {
                if self.tank.condition.disabled(hit.device) || remaining_crew_injuries == 0 {
                    continue;
                }
                remaining_crew_injuries -= 1;
            }
            *slot = strike;
        }
        let criticals =
            self.track_targeting_change(Some(cause), |tank| tank.apply_criticals(&eligible, now));
        for (index, event) in criticals.tracks.iter().enumerate() {
            if event.is_some_and(DeviceEvent::starts_repair) {
                self.tracked_by[index] = Some((now, attacker));
            }
        }
        self.retain_device_repair_causes(&criticals, cause);
        criticals
    }

    fn retain_device_repair_causes(&mut self, criticals: &Criticals, cause: &tracing::Span) {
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
    }

    pub(super) fn visible_health(&self) -> i16 {
        if let Some(death) = self.death {
            death.hull_health
        } else if self.impact_death_reason.is_some() {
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
        self.score.damage_received = self
            .score
            .damage_received
            .saturating_add(u32::from(previous.saturating_sub(health).unsigned_abs()));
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
        if previous > 0 && health == 0 {
            self.destroyed_at = Some(now);
            self.cancelled_repairs = self.tank.condition.cancel_repairs();
            self.device_repair_parent = None;
            self.device_hud_repair_parents = Default::default();
            self.consumable_activations.clear();
            self.pending_reload = None;
            self.pending_aim = None;
            self.pending_marker = None;
            self.targeting_parent = None;
            self.server_marker = false;
            self.last_gun_marker = None;
            self.spotting_shot = None;
            self.pending_drive = None;
            self.held_drive = None;
            self.fall_parent = None;
        }
        (previous, health)
    }
}

impl Battle {
    pub(super) fn check_round_after_deaths<'a>(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        battle_id: u32,
        now: Instant,
        mut causes: impl DoubleEndedIterator<Item = &'a tracing::Span>,
    ) {
        let Some(last) = causes.next_back() else {
            return;
        };
        last.in_scope(|| {
            self.check_round_result(delivery, battle_id, now, RoundEvent::VehicleDestroyed)
        });
        if let Some(finish) = &self.finish_span {
            for other in causes {
                finish.follows_from(other.id());
            }
        }
    }

    #[tracing::instrument(name = "battles.vehicle_death", skip_all, fields(
        ddd.bounded_context.name = "battles", input.participant.id = victim.0,
        input.entity_id = tracing::field::Empty, input.attacker.entity_id = attacker, input.damage.reason = reason,
        output.repair_countdowns.cancelled = tracing::field::Empty,
        output.recipients.count = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ))]
    pub(super) fn publish_death(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        victim: ParticipantId,
        attacker: u32,
        previous: i16,
        reason: u8,
    ) {
        let Some(player) = self.players.get_mut(&victim).filter(|p| p.death.is_none()) else {
            return;
        };
        let death = VehicleDeath {
            victim: player.vehicle.entity_id,
            attacker,
            reason,
            hull_health: if reason == avatar::DROWNING_ATTACK_REASON {
                previous
            } else {
                player.visible_health()
            },
        };
        player.death = Some(death);
        let victim_team = player.team;
        if reason == avatar::DROWNING_ATTACK_REASON {
            player.score.damage_received = player
                .score
                .damage_received
                .saturating_sub(u32::from(previous.unsigned_abs()));
        }
        self.pings.vehicle_destroyed(victim, death.victim);
        let health = player.visible_health();
        let row = player.roster_row;
        let span = tracing::Span::current();
        span.record("input.entity_id", death.victim);
        let cancelled = std::mem::take(&mut player.cancelled_repairs);
        span.record(
            "output.repair_countdowns.cancelled",
            cancelled.iter().filter(|&&active| active).count(),
        );
        let has_driver_hud =
            player.entered || !delivery.observer_huds().following(victim).is_empty();
        if has_driver_hud
            && let Err(error) = wire.publish_destroyed_vehicle_hud(
                delivery,
                victim,
                player,
                cancelled,
                player.entered,
            )
        {
            span.record("otel.status_code", "ERROR");
            error!(%error, "Destroyed vehicle HUD delivery failed");
            if player.entered {
                delivery.disconnect(victim);
            }
        }
        self.score_death(death.victim, victim_team, attacker, reason);
        self.stop_destroyed_vehicle_hazards(delivery, wire, victim, reason);
        self.pending_spotting_alerts.remove(&death.victim);
        if let Some(target) = self.players.get(&victim).filter(|target| target.departed) {
            let parked = wire::ParkedHud::capture(target);
            let now = Instant::now();
            let clock = (
                now,
                now.saturating_duration_since(self.started_at).as_secs_f32(),
            );
            for (&peer, viewer) in self
                .players
                .iter()
                .filter(|(_, viewer)| viewer.entered && viewer.spectating == Some(death.victim))
            {
                if let Some(previous) = &viewer.parked_hud
                    && let Err(error) = parked.publish_changes(
                        (previous, wire::DamageInfoSource::Shot(0)),
                        wire,
                        delivery,
                        peer,
                        target,
                        clock,
                    )
                {
                    span.record("otel.status_code", "ERROR");
                    error!(%error, "Destroyed parked vehicle HUD delivery failed");
                    delivery.disconnect(peer);
                }
            }
        }
        let mut delivered = 0;
        for (&peer, player) in &mut self.players {
            player.minimap_positions.remove(&death.victim);
            if !player.entered && !(peer == victim && has_driver_hud) {
                continue;
            }
            let result = (|| -> Result<()> {
                let visible = player.entered && player.visible_vehicles.contains(&death.victim);
                if visible && health <= 0 {
                    wire.publish_vehicle_health(
                        delivery,
                        peer,
                        death.victim,
                        (previous, health),
                        attacker,
                        reason,
                    )?;
                }
                if peer == victim && has_driver_hud {
                    wire.publish_vehicle_hud_health(
                        delivery,
                        peer,
                        death.victim,
                        health,
                        Some(i8::try_from(reason)?),
                        player.entered,
                    )?;
                }
                if player.entered {
                    wire.roster_death(delivery, peer, self.roster_count, row, death)?;
                }
                if visible && health > 0 {
                    wire.vehicle_properties(
                        delivery,
                        peer,
                        death.victim,
                        [("isCrewActive", ScriptValue::UInt8(0))],
                    )?;
                }
                Ok(())
            })();
            match result {
                Ok(()) => delivered += usize::from(player.entered),
                Err(error) => {
                    span.record("otel.status_code", "ERROR");
                    error!(%error, "Vehicle death delivery failed");
                    if player.entered {
                        delivery.disconnect(peer);
                    }
                }
            }
        }
        span.record("output.recipients.count", delivered);
        self.refocus_followers(delivery, wire, death.victim, "target_destroyed");
    }

    #[tracing::instrument(name = "battles.abandon_team", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = battle_id, input.team = team,
        output.vehicles.count = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ))]
    pub(super) fn abandon_team(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        team: u8,
        now: Instant,
    ) {
        let span = tracing::Span::current();
        let mut abandoned = Vec::new();
        for (&victim, player) in &mut self.players {
            if player.team == team && !player.observer && player.tank.health > 0 {
                let (previous, _) = player.apply_damage(player.tank.health as u16, now, &span);
                abandoned.push((victim, player.vehicle.entity_id, previous));
            }
        }
        abandoned.sort_unstable_by_key(|(_, entity, _)| *entity);
        span.record("output.vehicles.count", abandoned.len());
        for (victim, entity, previous) in abandoned {
            self.publish_death(
                delivery,
                wire,
                victim,
                entity,
                previous,
                ABANDONED_ATTACK_REASON,
            );
        }
        self.check_round_result(delivery, battle_id, now, RoundEvent::ParticipantDeparted);
    }

    pub(super) fn publish_fire_ignition(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        victim: ParticipantId,
        now: Instant,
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
        if let Some(id) = self.players.get(&victim).and_then(|player| {
            player
                .tank
                .consumables
                .iter()
                .find(|item| {
                    item.definition.kind == crate::domain::consumables::ConsumableKind::Extinguisher
                        && item.definition.automatic
                        && item.ready()
                })
                .map(|item| item.definition.id)
        }) {
            self.activate_consumable(delivery, wire, victim, id, now, true);
        }
    }

    pub(super) fn end_round_damage(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        now: Instant,
    ) {
        let mut stopped = Vec::new();
        let time = now.saturating_duration_since(self.started_at).as_secs_f64();
        for (&peer, player) in &mut self.players {
            if let Some(state) = player.drowning.take() {
                state.span.record("output.outcome", "round_finished");
                if player.entered || !delivery.observer_huds().following(peer).is_empty() {
                    state.span.in_scope(|| {
                        drowning::publish_warning(delivery, wire, peer, None, time, player.entered)
                    });
                }
            }
            player.consumable_activations.clear();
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
            let burn = participant.tank.condition.tick_fire(now, &self.parameters);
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
                if ended && health > 0 {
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
                if health == 0 {
                    continue;
                }
            }
            let repair_parent = participant.device_repair_parent.clone();
            let (repairs, events) = participant
                .track_targeting_change(repair_parent.as_ref(), |tank| {
                    tank.condition.repair_devices(now)
                });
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
                                wire::DamageInfoSource::Repair,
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
        let mut lethal_ticks = Vec::new();
        updates.sort_unstable_by_key(|(_, entity, ..)| *entity);
        for (victim, id, row, attacker, previous, health, ended, span) in updates {
            span.record("output.damage", previous - health);
            span.record("output.fire.ended", ended);
            span.in_scope(|| {
                if let Some(player) = self.players.get(&victim) {
                    self.score_hit(
                        attacker,
                        victim,
                        score::Hit {
                            contact: score::Contact::Fire,
                            hp: (previous - health) as u16,
                            crits: 0,
                            ignited: false,
                            stun_seconds: 0.0,
                        },
                        player.support(now),
                    );
                }
                self.publish_spotting_assist(
                    delivery,
                    attacker,
                    id,
                    (previous - health) as u16,
                    FIRE_ATTACK_REASON,
                );
                let mut recipients = 0;
                for (&peer, player) in self.players.iter().filter(|(_, player)| player.entered) {
                    let result = (|| -> Result<()> {
                        if health > 0 && player.visible_vehicles.contains(&id) {
                            wire.publish_vehicle_health(
                                delivery,
                                peer,
                                id,
                                (previous, health),
                                attacker,
                                FIRE_ATTACK_REASON,
                            )?;
                        }
                        if health > 0 && peer == victim {
                            wire.publish_own_health(
                                delivery,
                                peer,
                                id,
                                health,
                                FIRE_ATTACK_REASON as i8,
                            )?;
                        }
                        let source = player.feedback_vehicle();
                        let received = source == id;
                        if received || (player.visible_vehicles.contains(&id) && source == attacker)
                        {
                            delivery.send_damage_feedback(
                                peer,
                                DamageFeedback {
                                    count: 1,
                                    other_vehicle: if received { attacker } else { id },
                                    amount: (previous - health) as u16,
                                    received,
                                    source: DamageSource::Fire,
                                },
                            )?;
                        }
                        if ended && health > 0 && player.visible_vehicles.contains(&id) {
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
                    self.publish_death(
                        delivery,
                        wire,
                        victim,
                        attacker,
                        previous,
                        FIRE_ATTACK_REASON,
                    );
                    lethal_ticks.push(span.clone());
                }
            });
        }
        self.check_round_after_deaths(delivery, battle, now, lethal_ticks.iter());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::armor::ImpactSegment;
    use wot_screenplay::Actor;
    use wot_shared_kernel::Device;

    #[test]
    fn nonpenetrating_explosions_limit_new_crew_injuries_per_hit() {
        let now = Instant::now();
        let crew_hit = |role| {
            Some(DeviceStrike {
                explosion: true,
                device: Device::Crew(role),
                can_ignite_engine: false,
                health: None,
                damage: 1,
                impact: ImpactSegment {
                    part: 1,
                    start: [0; 3],
                    end: [0; 3],
                },
            })
        };
        let strikes = [crew_hit(1), crew_hit(2), crew_hit(3)];
        let cause = tracing::Span::current();
        let mut crew =
            Actor::named("Crew under splash damage").who_can(test_arena::participant(2, 2));
        let first = crew.attempts_to(|victim| {
            victim.apply_projectile_criticals(&strikes, true, 12, now, &cause)
        });
        assert_eq!(first.injured_crew, [1, 2]);
        let second = crew.attempts_to(|victim| {
            victim.apply_projectile_criticals(&strikes, true, 12, now, &cause)
        });
        assert_eq!(second.injured_crew, [3]);
        let mut crew =
            Actor::named("Crew under direct fire").who_can(test_arena::participant(1, 1));
        let penetrating = crew.attempts_to(|shooter| {
            shooter.apply_projectile_criticals(&strikes, false, 22, now, &cause)
        });
        assert_eq!(penetrating.injured_crew, [1, 2, 3]);
    }
}
