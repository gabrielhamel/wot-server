use super::*;
use crate::application::feedback::{DamageFeedback, DamageSource};

fn hit(other_vehicle: u32, amount: u16, received: bool) -> DamageFeedback {
    DamageFeedback {
        other_vehicle,
        amount,
        received,
        count: 1,
        source: DamageSource::Ramming,
    }
}

#[test]
fn ramming_hud_batches_by_recipient_opponent_and_direction_after_the_last_hit() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("ramming-hud")));
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let mut pending = super::super::ramming::RammingFeedback::default();
    let mut delivery = ImpactDelivery::default();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    tracing::info_span!("battles.ramming").in_scope(|| {
        for (seat, event) in [
            (SHOOTER, hit(22, 12, true)),
            (SHOOTER, hit(22, 400, false)),
            (VICTIM, hit(12, 12, false)),
            (SHOOTER, hit(32, 3, false)),
        ] {
            pending
                .record(&mut delivery, seat, event, start, true)
                .unwrap();
        }
        pending
            .record(&mut delivery, SHOOTER, hit(22, 77, false), at(300), true)
            .unwrap();
    });
    pending.clear(VICTIM);
    pending.deliver_due(&mut delivery, at(999));
    assert!(delivery.ramming_logs.is_empty());
    pending.deliver_due(&mut delivery, at(1000));
    let entries = |d: &ImpactDelivery| {
        d.ramming_logs
            .iter()
            .map(|(seat, e)| {
                (
                    *seat,
                    e.eventType,
                    e.targetID.0,
                    (e.details >> 25) & 0xffff,
                    e.count,
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        entries(&delivery),
        [(SHOOTER, 10, 22, 12, 1), (SHOOTER, 7, 32, 3, 1)]
    );
    pending.deliver_due(&mut delivery, at(1299));
    assert_eq!(delivery.ramming_logs.len(), 2);
    pending.deliver_due(&mut delivery, at(1300));
    assert_eq!(entries(&delivery)[2], (SHOOTER, 7, 22, 477, 2));
    pending.deliver_due(&mut delivery, at(1400));
    assert_eq!(delivery.ramming_logs.len(), 3);
    delivery.reject_hud = Some(VICTIM);
    for seat in [SHOOTER, VICTIM] {
        pending
            .record(&mut delivery, seat, hit(32, 1, false), at(2000), true)
            .unwrap();
    }
    pending.deliver_due(&mut delivery, at(3000));
    assert_eq!(delivery.disconnected, [VICTIM]);
    assert_eq!(entries(&delivery)[3], (SHOOTER, 7, 32, 1, 1));
    provider.force_flush().unwrap();
    let spans = exporter.get_finished_spans().unwrap();
    let ram = spans.iter().find(|s| s.name == "battles.ramming").unwrap();
    let aggregates: Vec<_> = spans
        .iter()
        .filter(|s| {
            s.name == "battles.ramming_feedback" && s.parent_span_id == ram.span_context.span_id()
        })
        .collect();
    assert_eq!(aggregates.len(), 4);
    let field = |s: &opentelemetry_sdk::trace::SpanData, key: &str, value: &str| {
        s.attributes
            .iter()
            .any(|a| a.key.as_str() == key && a.value.to_string() == value)
    };
    assert!(
        aggregates
            .iter()
            .any(|agg| field(agg, "output.outcome", "view_reset"))
    );
    assert!(spans.iter().any(|s| s.name == "battles.ramming_feedback"
        && field(s, "output.outcome", "delivery_failed")
        && matches!(s.status, opentelemetry::trace::Status::Error { .. })));
    for (count, hp, batch) in [("1", "12", "2"), ("2", "477", "1")] {
        assert!(
            aggregates
                .iter()
                .any(|agg| field(agg, "output.feedback.count", count)
                    && field(agg, "output.feedback.damage_hp", hp)
                    && spans.iter().any(|s| s.name == "test.hud_delivery"
                        && s.parent_span_id == agg.span_context.span_id()
                        && field(s, "count", batch)))
        );
    }
}

#[test]
fn full_damage_fields_split_before_the_next_hit_without_losing_hp_or_count() {
    let mut pending = super::super::ramming::RammingFeedback::default();
    let mut delivery = ImpactDelivery::default();
    let now = Instant::now();
    for (amount, count) in [(u16::MAX, 1), (1, u16::MAX), (1, 1)] {
        pending
            .record(
                &mut delivery,
                SHOOTER,
                DamageFeedback {
                    count,
                    ..hit(22, amount, false)
                },
                now,
                true,
            )
            .unwrap();
    }
    pending.deliver_due(&mut delivery, now + Duration::from_secs(1));
    let totals: Vec<_> = delivery
        .ramming_logs
        .iter()
        .map(|(_, e)| ((e.details >> 25) & 0xffff, e.count))
        .collect();
    assert_eq!(totals, [(65535, 1), (1, 65535), (1, 1)]);
}
