use super::*;
use std::io;

const HUD_DELAY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(in crate::infrastructure) struct RammingFeedback {
    recipients: HashMap<ParticipantId, Vec<Pending>>,
}

struct Pending {
    feedback: DamageFeedback,
    last_hit: Instant,
    identified_at_contact: bool,
    span: Span,
}

impl RammingFeedback {
    pub(in crate::infrastructure) fn record(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
        hit: DamageFeedback,
        now: Instant,
        identified_at_contact: bool,
    ) -> io::Result<()> {
        // The battle roster bounds each seat to two directions per contact partner.
        let groups = self.recipients.entry(peer).or_default();
        if let Some(index) = groups.iter().position(|g| {
            g.feedback.other_vehicle == hit.other_vehicle && g.feedback.received == hit.received
        }) {
            let pending = &mut groups[index];
            if let Some(amount) = pending.feedback.amount.checked_add(hit.amount)
                && let Some(count) = pending.feedback.count.checked_add(hit.count)
            {
                pending.feedback.amount = amount;
                pending.feedback.count = count;
                pending.identified_at_contact &= identified_at_contact;
                pending.last_hit = now;
                return Ok(());
            }
            deliver(delivery, peer, &[groups.remove(index)])?;
        }
        let span = tracing::info_span!(
            "battles.ramming_feedback",
            "ddd.bounded_context.name" = "battles",
            "input.participant.id" = peer.0,
            "input.feedback.other_vehicle" = hit.other_vehicle,
            "input.feedback.received" = hit.received,
            "output.feedback.damage_hp" = tracing::field::Empty,
            "output.feedback.count" = tracing::field::Empty,
            "output.outcome" = "arena_closed",
            "otel.status_code" = tracing::field::Empty,
        );
        groups.push(Pending {
            feedback: hit,
            last_hit: now,
            identified_at_contact,
            span,
        });
        Ok(())
    }

    pub(in crate::infrastructure) fn clear(&mut self, peer: ParticipantId) {
        if let Some(groups) = self.recipients.remove(&peer) {
            for group in groups {
                group.span.record("output.outcome", "view_reset");
            }
        }
    }

    pub(in crate::infrastructure) fn deliver_due(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        now: Instant,
    ) {
        self.recipients.retain(|&peer, groups| {
            let due: Vec<_> = groups
                .extract_if(.., |g| {
                    now.saturating_duration_since(g.last_hit) >= HUD_DELAY
                })
                .collect();
            if deliver(delivery, peer, &due).is_err() {
                delivery.disconnect(peer);
                return false;
            }
            !groups.is_empty()
        });
    }
}

fn deliver(
    delivery: &mut impl ArenaDelivery,
    peer: ParticipantId,
    due: &[Pending],
) -> io::Result<()> {
    let Some((first, rest)) = due.split_first() else {
        return Ok(());
    };
    for other in rest {
        first.span.follows_from(other.span.id());
    }
    let bot = delivery.bot(peer).is_some();
    let result = first.span.in_scope(|| {
        delivery.send_damage_feedbacks(
            peer,
            due.iter().map(|g| {
                let mut event = g.feedback;
                if bot && event.received && !g.identified_at_contact {
                    event.other_vehicle = 0;
                }
                event
            }),
        )
    });
    for group in due {
        group
            .span
            .record("output.feedback.damage_hp", group.feedback.amount);
        group
            .span
            .record("output.feedback.count", group.feedback.count);
        group.span.record(
            "output.outcome",
            if result.is_ok() {
                "delivered"
            } else {
                "delivery_failed"
            },
        );
        if let Err(error) = &result {
            group.span.record("otel.status_code", "ERROR");
            group
                .span
                .in_scope(|| error!(%error, "Ramming HUD delivery failed"));
        }
    }
    result
}
