use std::{collections::HashMap, time::Duration};

use opentelemetry::Context;
use tokio::time::Instant;
use tracing_opentelemetry::OpenTelemetrySpanExt;

use crate::application::{COMMAND_TIMEOUT, Metrics};

pub(super) const MAX_PENDING_COMMANDS: usize = 1024;
type RequestKey = (u32, u32, u64);

pub(super) struct PendingCommands<'a> {
    entries: HashMap<RequestKey, Pending>,
    metrics: &'a Metrics,
}

struct Pending {
    started: Instant,
    context: Context,
}

impl<'a> PendingCommands<'a> {
    pub(super) fn new(metrics: &'a Metrics) -> Self {
        Self {
            entries: HashMap::new(),
            metrics,
        }
    }

    pub(super) fn full(&self) -> bool {
        self.entries.len() >= MAX_PENDING_COMMANDS
    }

    pub(super) fn insert(&mut self, key: RequestKey, started: Instant, context: Context) {
        self.entries.insert(key, Pending { started, context });
    }

    pub(super) fn response(&mut self, key: RequestKey, now: Instant) -> Option<Duration> {
        let pending = self.entries.remove(&key)?;
        let duration = now.duration_since(pending.started);
        if duration >= COMMAND_TIMEOUT {
            missing(self.metrics, key, &pending, "timeout", "deadline_exceeded");
            return None;
        }
        Some(duration)
    }

    pub(super) fn expire(&mut self, now: Instant) {
        self.entries.retain(|&key, pending| {
            if now.duration_since(pending.started) < COMMAND_TIMEOUT {
                return true;
            }
            missing(self.metrics, key, pending, "timeout", "deadline_exceeded");
            false
        });
    }

    pub(super) fn close_seat(&mut self, seat: (u32, u32)) {
        self.entries.retain(|&(battle, bot, request), pending| {
            if (battle, bot) != seat {
                return true;
            }
            missing(
                self.metrics,
                (battle, bot, request),
                pending,
                "abandoned",
                "seat_closed",
            );
            false
        });
    }
}

impl Drop for PendingCommands<'_> {
    fn drop(&mut self) {
        for (key, pending) in self.entries.drain() {
            missing(self.metrics, key, &pending, "abandoned", "stream_closed");
        }
    }
}

fn missing(
    metrics: &Metrics,
    (battle, bot, request): RequestKey,
    pending: &Pending,
    outcome: &'static str,
    reason: &'static str,
) {
    metrics.command(outcome, reason);
    let span = tracing::info_span!(
        parent: None,
        "bot.command.missing_result",
        ddd.bounded_context.name = "bot_controller",
        input.battle.id = battle,
        input.entity_id = bot,
        input.request_id = request,
        output.outcome = outcome,
        output.reason = reason,
        otel.status_code = "ERROR",
    );
    let _ = span.set_parent(pending.context.clone());
    span.in_scope(|| tracing::error!(reason, "Bot command result was not received"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn replies_match_the_seat_and_expire_at_the_deadline() {
        let metrics = Metrics::new(&opentelemetry::global::meter("test"));
        let mut connector = Actor::named("Connector").who_can(PendingCommands::new(&metrics));
        let start = Instant::now();
        let reply = start + Duration::from_millis(120);
        let deadline = start + COMMAND_TIMEOUT;
        let first = (1, 2, 1);
        let other_seat = (1, 3, 1);
        let other_battle = (2, 2, 1);
        for key in [first, other_seat, other_battle] {
            connector.attempts_to(|pending| pending.insert(key, start, Context::new()));
        }
        assert_eq!(
            connector.attempts_to(|pending| pending.response(first, reply)),
            Some(reply - start)
        );
        assert_eq!(
            connector.attempts_to(|pending| pending.response(first, reply)),
            None
        );
        connector.attempts_to(|pending| pending.expire(deadline - Duration::from_millis(1)));
        assert_eq!(connector.asks(|pending| &pending.entries).len(), 2);
        assert_eq!(
            connector.attempts_to(|pending| pending.response(other_seat, deadline)),
            None
        );
        connector.attempts_to(|pending| pending.expire(deadline));
        assert!(connector.asks(|pending| &pending.entries).is_empty());
    }

    #[test]
    fn closing_a_seat_preserves_other_battles_and_seats() {
        let metrics = Metrics::new(&opentelemetry::global::meter("test"));
        let mut connector = Actor::named("Connector").who_can(PendingCommands::new(&metrics));
        let start = Instant::now();
        for key in [(1, 2, 1), (1, 2, 2), (1, 3, 1), (2, 2, 1)] {
            connector.attempts_to(|pending| pending.insert(key, start, Context::new()));
        }
        connector.attempts_to(|pending| pending.close_seat((1, 2)));
        assert_eq!(connector.asks(|pending| &pending.entries).len(), 2);
        assert!(
            connector
                .asks(|pending| &pending.entries)
                .contains_key(&(1, 3, 1))
        );
        assert!(
            connector
                .asks(|pending| &pending.entries)
                .contains_key(&(2, 2, 1))
        );
    }
}
