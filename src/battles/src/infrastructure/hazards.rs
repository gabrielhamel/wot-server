use super::*;
use crate::domain::{
    hazards::{HazardDeath, RoofCountdown},
    recovery::SideFactors,
};

pub(super) struct OverturnExtras {
    pub(super) overturn: SideFactors,
    pub(super) lift_over: SideFactors,
}

pub(super) fn read_overturn_extras(resources: &ResourceBundle) -> Result<OverturnExtras> {
    let common = resources.vehicle_defaults()?;
    let read = |name| -> Result<_> {
        let extra = common
            .get_child_element("extras")
            .and_then(|extras| extras.get_child_element(name))
            .with_context(|| format!("Missing vehicle extra {name}"))?;
        let factors = extra
            .get_child_element("gameplayFactors")
            .context("Missing overturn gameplay factors")?;
        let factor = |field| {
            factors
                .get_child_float(field)
                .filter(|value| value.is_finite() && *value > 0.0)
                .with_context(|| format!("Invalid {name} gameplay factor {field}"))
        };
        Ok(SideFactors {
            reload_time: factor("reloadTime")?,
            turret_rotation: factor("turretRotationSpeed")?,
            gun_rotation: factor("gunRotationSpeed")?,
            aiming_time: factor("aimingTime")?,
            dispersion: factor("shotDispersion")?,
            vision: factor("visionRadius")?,
            firing_allowed: extra
                .get_child_boolean("isOnboardShotAllowed")
                .context("Missing onboard shot policy")?,
        })
    };
    Ok(OverturnExtras {
        overturn: read("overturn")?,
        lift_over: read("lift_over")?,
    })
}

struct VehicleDeath {
    peer: ParticipantId,
    entity: u32,
    attacker: u32,
    previous: i16,
    reason: u8,
    span: tracing::Span,
}

impl Participant {
    fn roof_countdown(&self) -> Option<RoofCountdown> {
        if self.tank.parameters.auto_flip_enabled || !self.tank.gun_locked_by_overturn() {
            return None;
        }
        let OverturnStatus::Countdown { start, deadline } = self.tank.recovery.status else {
            return None;
        };
        Some(RoofCountdown {
            start_seconds: start,
            deadline_seconds: deadline,
            pusher: self.tank.recovery.pusher,
        })
    }
}

impl Battle {
    pub(super) fn advance_vehicle_hazards(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        now: Instant,
        motions: &[motion::MotionUpdate],
    ) {
        if self.round.phase != RoundPhase::Battle {
            return;
        }
        let drowned = self.advance_drowning(delivery, wire, battle_id, now, motions);
        if self.parameters.auto_flip_enabled && drowned.is_empty() {
            return;
        }
        let arena_time = now.saturating_duration_since(self.started_at);
        let mut deaths = Vec::new();
        for (&peer, player) in &mut self.players {
            let entity = player.vehicle.entity_id;
            let Some(death) = HazardDeath::resolve(
                entity,
                arena_time,
                drowned.get(&peer),
                player.roof_countdown(),
            ) else {
                continue;
            };
            let (attacker, reason, span) = match death {
                HazardDeath::Drowning { attacker } => {
                    let span = player.drowning_death_span(motions, peer, battle_id);
                    span.record("output.outcome", "destroyed");
                    (attacker, avatar::DROWNING_ATTACK_REASON, span)
                }
                HazardDeath::Overturn {
                    attacker,
                    duration_seconds,
                } => {
                    let parent = player.overturn_parent.as_ref().or_else(|| {
                        motions
                            .iter()
                            .find(|m| m.client == peer)
                            .and_then(|m| m.parent.as_ref())
                    });
                    let span = tracing::info_span!(
                        parent: parent.unwrap_or(&tracing::Span::none()),
                        "battles.overturn_destruction", ddd.bounded_context.name = "battles",
                        input.battle.id = battle_id, input.entity_id = entity,
                        input.attacker.entity_id = attacker,
                        input.recovery.duration_seconds = duration_seconds, output.outcome = "destroyed"
                    );
                    (attacker, avatar::OVERTURN_ATTACK_REASON, span)
                }
            };
            let (previous, _) = player.apply_damage(player.tank.health as u16, now, &span);
            deaths.push(VehicleDeath {
                peer,
                entity,
                attacker,
                previous,
                reason,
                span,
            });
        }
        deaths.sort_unstable_by_key(|death| death.entity);
        for death in &deaths {
            death.span.in_scope(|| {
                self.publish_death(
                    delivery,
                    wire,
                    death.peer,
                    death.attacker,
                    death.previous,
                    death.reason,
                )
            });
        }
        if let Some((last, others)) = deaths.split_last() {
            last.span.in_scope(|| {
                self.check_round_result(delivery, battle_id, now, RoundEvent::VehicleDestroyed)
            });
            if let Some(finish) = &self.finish_span {
                for other in others {
                    finish.follows_from(other.span.id());
                }
            }
        }
    }

    #[tracing::instrument(name = "battles.clear_vehicle_hazards", skip_all, fields(
        ddd.bounded_context.name = "battles", input.entity_id = tracing::field::Empty,
        input.damage.reason = reason, input.drowning.active = tracing::field::Empty,
        input.recovery.state = tracing::field::Empty, input.fire.active = tracing::field::Empty,
        input.stun.active = tracing::field::Empty, output.recipients.count = tracing::field::Empty,
        output.delivered.count = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ))]
    pub(super) fn stop_destroyed_vehicle_hazards(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        victim: ParticipantId,
        reason: u8,
    ) {
        let Some(player) = self.players.get_mut(&victim) else {
            return;
        };
        let span = tracing::Span::current();
        let entity = player.vehicle.entity_id;
        player.overturn_parent = Some(span.clone());
        player.publish_gun_lock_if_changed(delivery, wire, victim, Some(&span));
        if player.entered || !delivery.observer_huds().following(victim).is_empty() {
            player.publish_fixed_aim_if_changed(delivery, wire, victim, Some(&span));
        }
        let row = player.roster_row;
        let time = self.started_at.elapsed().as_secs_f64();
        let owner_entered = player.entered;
        let drowning = player.drowning.take();
        if let Some(state) = &drowning {
            state.span.record(
                "output.outcome",
                if reason == avatar::DROWNING_ATTACK_REASON {
                    "destroyed"
                } else {
                    "vehicle_destroyed"
                },
            );
        }
        let recovery = std::mem::take(&mut player.tank.recovery);
        let overturn = recovery.status != OverturnStatus::Safe
            || player.last_overturn_status != OverturnStatus::Safe;
        let fire = player.active_fire.take().is_some();
        let stun = player.pending_stun.take().is_some();
        player.pending_recovery_completion = false;
        player.tank.condition.extinguish();
        player.tank.set_stun_traverse(None);
        if !owner_entered {
            player.last_overturn_status = OverturnStatus::Safe;
        }
        player.overturn_parent = (overturn && owner_entered).then(|| span.clone());
        span.record("input.entity_id", entity);
        span.record("input.drowning.active", drowning.is_some());
        span.record("input.recovery.state", recovery.status.name());
        span.record("input.fire.active", fire);
        span.record("input.stun.active", stun);

        let mut recipients = 0;
        let mut delivered = 0;
        for (&peer, viewer) in self.players.iter_mut().filter(|(_, viewer)| viewer.entered) {
            let own = peer == victim;
            let visible = viewer.visible_vehicles.contains(&entity);
            let stop_fire = fire && visible && (own || viewer.fire_roots.contains(&row));
            let stop_stun = stun && visible;
            let watched =
                !owner_entered && viewer.spectating == Some(entity) && viewer.parked_hud.is_none();
            let reset_hud = (own || watched) && (overturn || drowning.is_some());
            if !reset_hud && !stop_stun && !stop_fire {
                continue;
            }
            recipients += 1;
            let mut countdown_delivered = true;
            if own && overturn {
                countdown_delivered = wire
                    .publish_overturn(
                        delivery,
                        peer,
                        (viewer.vehicle.entity_id, true),
                        OverturnStatus::Safe,
                        0.0,
                        "cancelled",
                    )
                    .is_ok();
                if countdown_delivered || viewer.last_overturn_status == OverturnStatus::Safe {
                    viewer.last_overturn_status = OverturnStatus::Safe;
                    viewer.overturn_parent = None;
                }
            }
            let result = (|| -> Result<()> {
                if own && drowning.is_some() {
                    wire.publish_drowning(delivery, peer, None, time, true)?;
                }
                if watched && reset_hud {
                    wire.clear_observed_hazards(
                        delivery,
                        peer,
                        drowning.is_some(),
                        overturn,
                        time,
                    )?;
                }
                if stop_fire {
                    wire.publish_fire_stop(delivery, peer, row)?;
                }
                if stop_stun {
                    wire.vehicle_properties(
                        delivery,
                        peer,
                        entity,
                        [("stunInfo", ScriptValue::Float64(0.0))],
                    )?;
                }
                Ok(())
            })();
            match result {
                Ok(()) if !countdown_delivered => {
                    span.record("otel.status_code", "ERROR");
                }
                Ok(()) => delivered += 1,
                Err(error) => {
                    span.record("otel.status_code", "ERROR");
                    error!(%error, "Vehicle hazard cancellation delivery failed");
                    delivery.disconnect(peer);
                }
            }
        }
        span.record("output.recipients.count", recipients);
        span.record("output.delivered.count", delivered);
    }
}
