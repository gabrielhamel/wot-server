use super::*;

impl Battle {
    pub(super) fn advance_siege(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        now: Instant,
    ) {
        let completed: Vec<_> = self
            .players
            .iter_mut()
            .filter_map(|(&driver, player)| {
                if player.tank.health == 0 {
                    player.siege_parent = None;
                    return None;
                }
                player.tank.finish_siege_switch(now).then(|| {
                    (
                        driver,
                        player
                            .siege_parent
                            .take()
                            .unwrap_or_else(tracing::Span::none),
                    )
                })
            })
            .collect();
        for (driver, parent) in completed {
            self.publish_siege(delivery, wire, driver, now, &parent);
        }
    }

    pub(super) fn publish_siege(
        &self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        driver: ParticipantId,
        now: Instant,
        parent: &tracing::Span,
    ) -> bool {
        let Some(player) = self.players.get(&driver) else {
            return false;
        };
        let Some(status) = player.tank.siege_status(
            now,
            now.saturating_duration_since(self.started_at).as_secs_f32(),
        ) else {
            return false;
        };
        let vehicle = player.vehicle.entity_id;
        let span = tracing::info_span!(parent: parent, "battles.siege_state", ddd.bounded_context.name = "battles",
            input.entity_id = vehicle, input.participant.id = driver.0, input.siege.state = status.0,
            output.recipients.count = tracing::field::Empty, otel.status_code = tracing::field::Empty);
        let _entered = span.enter();
        let mut driver_delivered = true;
        if let Err(error) = wire.siege_status(delivery, driver, player.entered, status) {
            span.record("otel.status_code", "ERROR");
            error!(%error, "Could not deliver siege countdown");
            delivery.disconnect(driver);
            driver_delivered = false;
        }
        let mut delivered = 0u32;
        for (&recipient, viewer) in &self.players {
            if viewer.entered && (recipient == driver || viewer.visible_vehicles.contains(&vehicle))
            {
                if let Err(error) = wire.siege_state(delivery, recipient, vehicle, status.0) {
                    span.record("otel.status_code", "ERROR");
                    error!(%error, "Could not deliver siege state");
                    delivery.disconnect(recipient);
                    driver_delivered &= recipient != driver;
                } else {
                    delivered += 1;
                }
            }
        }
        span.record("output.recipients.count", delivered);
        driver_delivered
    }
}
