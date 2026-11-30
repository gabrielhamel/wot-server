use std::time::Duration;

use opentelemetry::{
    KeyValue,
    metrics::{Counter, Histogram, Meter, UpDownCounter},
};

pub(crate) struct Metrics {
    registrations: Counter<u64>,
    seats: UpDownCounter<i64>,
    decision_duration: Histogram<f64>,
    commands: Counter<u64>,
}

impl Metrics {
    pub(crate) fn new(meter: &Meter) -> Self {
        Self {
            registrations: meter.u64_counter("wot.bot.registrations").build(),
            seats: meter.i64_up_down_counter("wot.bot.active_seats").build(),
            decision_duration: meter
                .f64_histogram("wot.bot.decision.duration")
                .with_unit("s")
                .build(),
            commands: meter.u64_counter("wot.bot.commands").build(),
        }
    }

    pub(crate) fn registration(&self, outcome: &'static str) {
        self.registrations
            .add(1, &[KeyValue::new("outcome", outcome)]);
    }

    pub(crate) fn seat_changed(&self, count: i64) {
        self.seats.add(count, &[]);
    }

    pub(crate) fn decision(&self, duration: Duration) {
        self.decision_duration.record(duration.as_secs_f64(), &[]);
    }

    pub(crate) fn command(&self, outcome: &'static str) {
        self.commands.add(1, &[KeyValue::new("outcome", outcome)]);
    }
}
