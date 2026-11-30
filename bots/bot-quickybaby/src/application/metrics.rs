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
    round_trip: Histogram<f64>,
    connections: UpDownCounter<i64>,
    connection_events: Counter<u64>,
}

impl Metrics {
    pub(crate) fn new(meter: &Meter) -> Self {
        Self {
            registrations: meter.u64_counter("wot.bot.registrations").build(),
            seats: meter.i64_up_down_counter("wot.bot.active_seats").build(),
            decision_duration: meter
                .f64_histogram("wot.bot.decision.duration")
                .with_unit("s")
                .with_boundaries(vec![
                    0.0001, 0.00025, 0.0005, 0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.25, 0.5,
                    1.0,
                ])
                .build(),
            commands: meter.u64_counter("wot.bot.commands").build(),
            round_trip: meter
                .f64_histogram("wot.bot.command.round_trip")
                .with_unit("s")
                .with_boundaries(vec![
                    0.001, 0.005, 0.01, 0.02, 0.05, 0.1, 0.15, 0.25, 0.5, 1.0, 2.0, 3.0, 5.0,
                ])
                .build(),
            connections: meter.i64_up_down_counter("wot.bot.connections").build(),
            connection_events: meter.u64_counter("wot.bot.connection.events").build(),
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

    pub(crate) fn command(&self, outcome: &'static str, reason: &'static str) {
        self.commands.add(
            1,
            &[
                KeyValue::new("outcome", outcome),
                KeyValue::new("reason", reason),
            ],
        );
    }

    pub(crate) fn round_trip(&self, duration: Duration, outcome: &'static str) {
        self.round_trip
            .record(duration.as_secs_f64(), &[KeyValue::new("outcome", outcome)]);
    }

    pub(crate) fn connection(&self, change: i64, reason: &'static str) {
        if change != 0 {
            self.connections.add(change, &[]);
        }
        self.connection_events
            .add(1, &[KeyValue::new("reason", reason)]);
    }
}
