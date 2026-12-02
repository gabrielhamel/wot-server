use super::*;

impl Battle {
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
        let row = player.roster_row;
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
                        entity,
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
                    wire.publish_drowning(delivery, peer, 0, [0.0; 2])?;
                }
                if watched && reset_hud {
                    wire.clear_observed_hazards(delivery, peer, drowning.is_some(), overturn)?;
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
