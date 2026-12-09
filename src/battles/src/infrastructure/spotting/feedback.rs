use super::*;

impl Battle {
    pub(in crate::infrastructure) fn publish_spotting_assist(
        &self,
        delivery: &mut impl ArenaDelivery,
        attacker: u32,
        target: u32,
        damage: u16,
        reason: u8,
    ) {
        if damage == 0 {
            return;
        }
        let mut sources: Vec<_> = self.spotting.enemy_reporters(attacker, target).collect();
        if sources.is_empty() || sources.contains(&attacker) {
            return;
        }
        sources.sort_unstable();
        let count = sources.len();
        let span = tracing::info_span!(
            "battles.spotting_assist",
            ddd.bounded_context.name = "battles",
            input.entity_id = attacker,
            input.target.entity_id = target,
            input.damage_hp = damage,
            input.damage.reason = reason,
            output.spotters.count = count,
            output.recipients = tracing::field::Empty,
            otel.status_code = tracing::field::Empty
        );
        span.in_scope(|| {
            let mut delivered = 0;
            for (&peer, viewer) in self.players.iter().filter(|(_, viewer)| {
                viewer.entered
                    && (viewer.observer || viewer.spectating.is_none())
                    && (viewer.visible_vehicles.contains(&target)
                        || viewer.minimap_positions.contains_key(&target))
            }) {
                let Ok(index) = sources.binary_search(&viewer.feedback_vehicle()) else {
                    continue;
                };
                let amount =
                    usize::from(damage) / count + usize::from(index < usize::from(damage) % count);
                if amount == 0 {
                    continue;
                }
                let event = avatar::BattleEvent::spotting_assist(target, amount as u16, reason);
                match delivery.send_avatar(peer, AvatarUpdate::BattleEvents(vec![event])) {
                    Ok(()) => delivered += 1,
                    Err(error) => {
                        span.record("otel.status_code", "ERROR");
                        error!(%error, "Spotting assist delivery failed");
                        delivery.disconnect(peer);
                    }
                }
            }
            span.record("output.recipients", delivered);
        });
    }
}
