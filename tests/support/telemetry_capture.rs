use opentelemetry::{
    metrics::MeterProvider,
    trace::{Status, TracerProvider},
};
use opentelemetry_sdk::metrics::{
    InMemoryMetricExporter, SdkMeterProvider,
    data::{AggregatedMetrics, MetricData, ResourceMetrics},
};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider, SpanData};
use std::{
    net::SocketAddr,
    sync::{Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};
use tracing_subscriber::prelude::*;

pub struct GatewayMetrics {
    provider: SdkMeterProvider,
    exporter: InMemoryMetricExporter,
}

impl GatewayMetrics {
    pub fn attach(gateway: &mut wot_player_sessions::Gateway) -> Self {
        let exporter = InMemoryMetricExporter::default();
        let provider = SdkMeterProvider::builder()
            .with_periodic_exporter(exporter.clone())
            .build();
        wot_server_runtime::test_support::configure_gateway_metrics(
            gateway,
            &provider.meter("garage-test"),
        );
        Self { provider, exporter }
    }

    pub fn battle_tick_totals(&self) -> (u64, f64, f64) {
        self.exporter.reset();
        self.provider.force_flush().unwrap();
        let snapshots = self.exporter.get_finished_metrics().unwrap();
        let latest = snapshots.last().unwrap();
        let sample = |name| {
            let metric = latest
                .scope_metrics()
                .flat_map(|scope| scope.metrics())
                .find(|metric| metric.name() == name)
                .unwrap();
            let AggregatedMetrics::F64(MetricData::Histogram(histogram)) = metric.data() else {
                panic!("expected histogram {name}");
            };
            let point = histogram.data_points().next().unwrap();
            (point.count(), point.sum())
        };
        let (count, duration) = sample("wot.battle.tick.duration");
        let (_, delay) = sample("wot.battle.tick.delay");
        (count, duration, delay)
    }

    pub fn assert_snapshot(&self, players: u64, battles: u64, has_battle_ticks: bool) {
        self.assert_sessions(players, 0, battles, has_battle_ticks);
    }

    pub fn assert_sessions(
        &self,
        players: u64,
        temporary: u64,
        battles: u64,
        has_battle_ticks: bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            self.exporter.reset();
            self.provider.force_flush().unwrap();
            let exports = self.exporter.get_finished_metrics().unwrap();
            let latest = exports.last().unwrap();
            let metric = |name| {
                latest
                    .scope_metrics()
                    .flat_map(|scope| scope.metrics())
                    .find(|metric| metric.name() == name)
            };
            let gauge = |name| match metric(name).unwrap().data() {
                AggregatedMetrics::U64(MetricData::Gauge(gauge)) => {
                    gauge.data_points().next().unwrap().value()
                }
                data => panic!("expected a gauge for {name}, got {data:?}"),
            };
            let observed = (
                gauge("wot.players.online"),
                gauge("wot.battle.temporary_sessions"),
                gauge("wot.battles.running"),
            );
            let has_samples = |name| {
                metric(name).is_some_and(|metric| {
                    assert_eq!(metric.unit(), "s");
                    let AggregatedMetrics::F64(MetricData::Histogram(histogram)) = metric.data()
                    else {
                        panic!("expected a histogram for {name}");
                    };
                    histogram.data_points().any(|point| point.count() > 0)
                })
            };
            let duration = has_samples("wot.battle.tick.duration");
            let delay = has_samples("wot.battle.tick.delay");
            if observed == (players, temporary, battles)
                && (duration, delay) == (has_battle_ticks, has_battle_ticks)
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "expected {players} players, {temporary} temporary sessions, {battles} battles, and battle tick samples={has_battle_ticks}; observed {observed:?}, duration samples={duration}, delay samples={delay}"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

struct BattleTransitionGate {
    span: &'static str,
    ancestor: Option<&'static str>,
    account: Option<i64>,
    entered: mpsc::SyncSender<()>,
    release: mpsc::Receiver<()>,
    fail_on_release: bool,
}

static TRANSITION_GATES: Mutex<Vec<BattleTransitionGate>> = Mutex::new(Vec::new());

pub fn pause_next_transition(
    span: &'static str,
    account: Option<i64>,
) -> (mpsc::Receiver<()>, mpsc::SyncSender<()>) {
    let ancestor = matches!(
        span,
        "battles.prepare" | "battles.encode_entry" | "accounts.battle_vehicle"
    )
    .then_some("player_sessions.prepare_training_battle");
    pause_transition(span, ancestor, account, false)
}

pub fn pause_admin_preparation() -> (mpsc::Receiver<()>, mpsc::SyncSender<()>) {
    admin_preparation_gate(false)
}

pub fn interrupt_admin_preparation() -> (mpsc::Receiver<()>, mpsc::SyncSender<()>) {
    admin_preparation_gate(true)
}

fn admin_preparation_gate(fail_on_release: bool) -> (mpsc::Receiver<()>, mpsc::SyncSender<()>) {
    pause_transition(
        "battles.prepare",
        Some("player_sessions.start_admin_battle"),
        None,
        fail_on_release,
    )
}

fn pause_transition(
    span: &'static str,
    ancestor: Option<&'static str>,
    account: Option<i64>,
    fail_on_release: bool,
) -> (mpsc::Receiver<()>, mpsc::SyncSender<()>) {
    let (entered, observed) = mpsc::sync_channel(1);
    let (resume, release) = mpsc::sync_channel(1);
    TRANSITION_GATES.lock().unwrap().push(BattleTransitionGate {
        span,
        ancestor,
        account,
        entered,
        release,
        fail_on_release,
    });
    (observed, resume)
}

#[derive(Default)]
struct TransitionAccount(Option<i64>);

impl tracing::field::Visit for TransitionAccount {
    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        if field.name() == "user.id" {
            self.0 = Some(value);
        }
    }

    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

struct PauseBattleTransition;

impl<S> tracing_subscriber::Layer<S> for PauseBattleTransition
where
    S: tracing::Subscriber + for<'lookup> tracing_subscriber::registry::LookupSpan<'lookup>,
{
    fn on_new_span(
        &self,
        attributes: &tracing::span::Attributes<'_>,
        id: &tracing::Id,
        context: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if matches!(
            attributes.metadata().name(),
            "player_sessions.encode_garage"
                | "accounts.admin_battle_vehicle"
                | "accounts.garage.commit_progression"
                | "accounts.prepare"
        ) {
            let mut account = TransitionAccount::default();
            attributes.record(&mut account);
            if let Some(span) = context.span(id) {
                span.extensions_mut().insert(account);
            }
        }
    }

    fn on_enter(&self, id: &tracing::Id, context: tracing_subscriber::layer::Context<'_, S>) {
        let Some(span) = context.span(id) else {
            return;
        };
        let account = match span.name() {
            "battles.prepare" | "battles.encode_entry" | "accounts.battle_vehicle" => None,
            "player_sessions.encode_garage"
            | "accounts.admin_battle_vehicle"
            | "accounts.garage.commit_progression"
            | "accounts.prepare" => span
                .extensions()
                .get::<TransitionAccount>()
                .and_then(|account| account.0),
            _ => return,
        };
        let gate = {
            let mut gates = TRANSITION_GATES.lock().unwrap();
            gates
                .iter()
                .position(|gate| {
                    gate.span == span.name()
                        && gate.account == account
                        && gate
                            .ancestor
                            .is_none_or(|name| span.scope().any(|ancestor| ancestor.name() == name))
                })
                .map(|index| gates.remove(index))
        };
        if let Some(gate) = gate {
            gate.entered.send(()).unwrap();
            let released = gate.release.recv_timeout(Duration::from_secs(15));
            if gate.fail_on_release && released.is_ok() {
                panic!("Injected arena preparation worker failure");
            }
        }
    }
}

pub fn exporter() -> &'static InMemorySpanExporter {
    static EXPORTER: OnceLock<InMemorySpanExporter> = OnceLock::new();
    EXPORTER.get_or_init(|| {
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let tracer = provider.tracer("garage-test");
        tracing_subscriber::registry()
            .with(PauseBattleTransition)
            .with(
                tracing_opentelemetry::layer()
                    .with_tracer(tracer)
                    .with_filter(wot_server_runtime::test_support::server_targets(
                        tracing::level_filters::LevelFilter::INFO,
                    )),
            )
            .init();
        exporter
    })
}

fn xmpp_connection_span(peer: SocketAddr) -> (SpanData, Vec<SpanData>) {
    let address = peer.to_string();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let spans = exporter().get_finished_spans().unwrap();
        if let Some(span) = spans.iter().find(|span| {
            span.name == "player_sessions.serve"
                && has_attribute(span, "input.client.address", &address)
        }) {
            assert!(has_attribute(
                span,
                "ddd.bounded_context.name",
                "player_sessions"
            ));
            return (span.clone(), spans);
        }
        assert!(Instant::now() < deadline, "Missing XMPP span for {peer}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn has_attribute(span: &SpanData, key: &str, expected: &str) -> bool {
    span.attributes
        .iter()
        .any(|attribute| attribute.key.as_str() == key && attribute.value.to_string() == expected)
}

pub fn assert_unimplemented_command_traces(account: i64) {
    let spans = exporter().get_finished_spans().unwrap();
    let method = spans
        .iter()
        .find(|span| {
            span.name == "game.command"
                && has_attribute(span, "user.id", &account.to_string())
                && has_attribute(span, "rpc.method", "doCmdNoArgs")
        })
        .expect("missing unimplemented base method trace");
    assert!(matches!(method.status, Status::Error { .. }));
    assert!(has_attribute(method, "output.outcome", "unimplemented"));
    assert!(
        method
            .events
            .iter()
            .any(|event| { event.name == "Account base method is not implemented" })
    );

    for (request, expects_response) in [("202", false), ("227", true)] {
        let root = spans
            .iter()
            .find(|span| {
                span.name == "game.command"
                    && has_attribute(span, "user.id", &account.to_string())
                    && has_attribute(span, "rpc.method", "doCmdInt3")
                    && has_attribute(span, "input.request_id", request)
                    && has_attribute(span, "input.command_id", "12345")
            })
            .expect("missing game command trace");
        let command = spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.commands.command"
                    && span.span_context.trace_id() == root.span_context.trace_id()
                    && span.parent_span_id == root.span_context.span_id()
            })
            .expect("missing decoded command span");
        assert!(matches!(command.status, Status::Error { .. }));
        assert!(has_attribute(command, "input.request_id", request));
        assert!(has_attribute(command, "input.command_id", "12345"));
        assert!(has_attribute(command, "output.outcome", "unimplemented"));
        assert!(command.events.iter().any(|event| {
            event.name == "Account command is not implemented"
                && event.attributes.iter().any(|attribute| {
                    attribute.key.as_str() == "level" && attribute.value.to_string() == "ERROR"
                })
        }));

        let response = spans.iter().find(|span| {
            span.name == "mercury.response"
                && span.span_context.trace_id() == command.span_context.trace_id()
                && span.parent_span_id == command.span_context.span_id()
        });
        if expects_response {
            let response = response.expect("missing unimplemented command response");
            assert!(has_attribute(response, "input.request_id", request));
            assert!(has_attribute(response, "output.response_code", "-1"));
            assert!(has_attribute(response, "output.delivery", "sent"));
        } else {
            assert!(
                response.is_none(),
                "unexpected response to request {request}"
            );
        }
    }
}

pub fn assert_unimplemented_chat_traces(account: i64) {
    let spans = exporter().get_finished_spans().unwrap();
    let account = account.to_string();
    let assert_error = |span: &SpanData, message| {
        assert!(matches!(span.status, Status::Error { .. }));
        assert!(has_attribute(span, "output.outcome", "unimplemented"));
        assert!(span.events.iter().any(|event| event.name == message));
    };
    let child_of = |span: &SpanData, parent: &SpanData| {
        span.span_context.trace_id() == parent.span_context.trace_id()
            && span.parent_span_id == parent.span_context.span_id()
    };

    for (request, action, response) in [
        ("1901", "32767", "messenger_onActionByServer_chat2"),
        ("1902", "255", "onChatAction"),
    ] {
        let root = spans
            .iter()
            .find(|span| {
                span.name == "game.command"
                    && has_attribute(span, "user.id", &account)
                    && has_attribute(span, "input.request_id", request)
            })
            .expect("missing Mercury chat request");
        let command = spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.social.social_command"
                    && span.span_context.trace_id() == root.span_context.trace_id()
                    && has_attribute(span, "input.action", action)
                    && has_attribute(span, "input.request_id", request)
            })
            .expect("missing Mercury chat action");
        assert_error(command, "Chat action is not implemented");
        assert!(spans.iter().any(|span| {
            span.name == "mercury.response"
                && span.span_context.trace_id() == root.span_context.trace_id()
                && has_attribute(span, "rpc.method", response)
                && has_attribute(span, "output.delivery", "sent")
        }));
    }

    for (id, query) in [
        ("unsupported-stanza", None),
        ("unsupported-storage", Some("storage")),
        ("unsupported-query", Some("unknown")),
    ] {
        let handling = spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.xmpp.handle"
                    && has_attribute(span, "xmpp.stanza.id", id)
                    && has_attribute(span, "user.id", &account)
            })
            .expect("missing XMPP request handling span");
        let root = spans
            .iter()
            .find(|span| span.name == "xmpp.request" && child_of(handling, span))
            .expect("missing XMPP request root");
        if let Some(query) = query {
            let iq = spans
                .iter()
                .find(|span| span.name == "player_sessions.xmpp.iq" && child_of(span, handling))
                .expect("missing XMPP IQ span");
            assert!(has_attribute(iq, "input.xmpp.query", query));
            assert_error(iq, "XMPP IQ operation is not implemented");
            assert!(
                spans
                    .iter()
                    .any(|span| { span.name == "xmpp.response" && child_of(span, root) })
            );
        } else {
            assert!(has_attribute(handling, "xmpp.stanza.name", "unknown"));
            assert_error(handling, "XMPP stanza is not implemented");
            assert!(has_attribute(root, "output.stanza_count", "0"));
        }
    }
}

pub fn assert_history_traces(owner: i64, peer: i64) {
    let spans = exporter().get_finished_spans().unwrap();
    for (id, count, outcome) in [
        ("empty-history", "0", "empty"),
        ("blocked-history", "0", "blocked"),
        ("reconnect-history", "3", "loaded"),
    ] {
        let handle = spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.xmpp.handle"
                    && has_attribute(span, "xmpp.stanza.id", id)
                    && has_attribute(span, "user.id", &owner.to_string())
            })
            .expect("history IQ");
        let trace = || {
            spans
                .iter()
                .filter(|span| span.span_context.trace_id() == handle.span_context.trace_id())
        };
        let child = |parent: &SpanData, name: &str| {
            trace()
                .find(|span| {
                    span.name == name && span.parent_span_id == parent.span_context.span_id()
                })
                .unwrap_or_else(|| panic!("missing {name} under {}", parent.name))
        };
        let root = trace()
            .find(|span| {
                span.name == "xmpp.request" && span.span_context.span_id() == handle.parent_span_id
            })
            .unwrap();
        child(root, "xmpp.response");
        let operation = child(child(handle, "player_sessions.xmpp.iq"), "social.history");
        assert!(has_attribute(operation, "input.owner", &owner.to_string()));
        assert!(has_attribute(operation, "input.peer", &peer.to_string()));
        assert!(has_attribute(operation, "output.count", count));
        let read = child(operation, "social.conversations.history");
        assert!(has_attribute(read, "output.outcome", outcome));
        child(read, "social.conversations.lock_pair");
        assert!(
            trace().any(|span| span.parent_span_id == read.span_context.span_id()
                && has_attribute(span, "db.query.text", "COMMIT"))
        );
    }
}

pub fn assert_friendship_traces(owner: i64, peer: i64) {
    let spans = exporter().get_finished_spans().unwrap();
    let child = |parent: &SpanData, name: &str| {
        spans
            .iter()
            .find(|span| {
                span.name == name
                    && span.span_context.trace_id() == parent.span_context.trace_id()
                    && span.parent_span_id == parent.span_context.span_id()
            })
            .unwrap_or_else(|| panic!("missing {name} under {}", parent.name))
    };
    for (id, actor, target, action, outcome, writes) in [
        ("request-friend", owner, peer, "Request", "changed", 1),
        ("repeat-friend", owner, peer, "Request", "unchanged", 0),
        ("accept-friend", peer, owner, "Accept", "changed", 1),
        ("blocked-friend", owner, peer, "Request", "blocked", 0),
    ] {
        let handle = spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.xmpp.handle"
                    && has_attribute(span, "xmpp.stanza.id", id)
                    && has_attribute(span, "user.id", &actor.to_string())
            })
            .unwrap();
        let root = spans
            .iter()
            .find(|span| {
                span.name == "xmpp.request" && span.span_context.span_id() == handle.parent_span_id
            })
            .unwrap();
        child(root, "xmpp.response");
        let operation = child(handle, "social.friendship");
        assert!(has_attribute(operation, "input.owner", &actor.to_string()));
        assert!(has_attribute(operation, "input.peer", &target.to_string()));
        assert!(has_attribute(operation, "input.action", action));
        assert!(has_attribute(operation, "output.outcome", outcome));
        let transaction = child(operation, "social.friendships.change_friendship");
        let decision = child(transaction, "social.friendships.decide");
        assert!(has_attribute(decision, "output.outcome", outcome));
        let related = || {
            spans
                .iter()
                .filter(|span| span.span_context.trace_id() == root.span_context.trace_id())
        };
        assert_eq!(
            related()
                .filter(|span| span.name == "social.friendships.save"
                    && span.parent_span_id == transaction.span_context.span_id())
                .count(),
            writes,
            "directed contact writes for {id}"
        );
        assert!(related().any(
            |span| span.parent_span_id == transaction.span_context.span_id()
                && has_attribute(span, "db.query.text", "COMMIT")
        ));
        assert!(
            !related().any(|span| span.name == "social.roster" || span.name == "social.player")
        );
        let directory = child(transaction, "accounts.directory.find");
        assert!(has_attribute(directory, "input.ids.count", "2"));
        assert_eq!(
            related()
                .filter(|span| span.name == "accounts.directory.find")
                .count(),
            1
        );
    }
}

pub fn assert_block_list_traces(owner: i64) {
    let spans = exporter().get_finished_spans().unwrap();
    for (id, action, outcome, end, changed, replies) in [
        (
            "block-batch",
            "Block",
            "changed",
            Some("COMMIT"),
            Some("2"),
            2,
        ),
        (
            "repeat-block",
            "Block",
            "unchanged",
            Some("COMMIT"),
            Some("0"),
            2,
        ),
        (
            "unblock-batch",
            "Unblock",
            "changed",
            Some("COMMIT"),
            Some("2"),
            2,
        ),
        (
            "block-limit",
            "Block",
            "contact_limit",
            Some("ROLLBACK"),
            None,
            1,
        ),
        ("block-unknown", "Block", "unknown_player", None, None, 1),
    ] {
        let handle = spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.xmpp.handle"
                    && has_attribute(span, "xmpp.stanza.id", id)
                    && has_attribute(span, "user.id", &owner.to_string())
            })
            .unwrap();
        let trace: Vec<_> = spans
            .iter()
            .filter(|span| span.span_context.trace_id() == handle.span_context.trace_id())
            .collect();
        let children = |parent: &SpanData, name: &str| {
            trace
                .iter()
                .copied()
                .filter(|span| {
                    span.name == name && span.parent_span_id == parent.span_context.span_id()
                })
                .collect::<Vec<_>>()
        };
        let root = trace
            .iter()
            .find(|span| {
                span.name == "xmpp.request" && span.span_context.span_id() == handle.parent_span_id
            })
            .unwrap();
        assert_eq!(children(root, "xmpp.response").len(), replies);
        let iq = children(handle, "player_sessions.xmpp.iq")[0];
        let operation = children(iq, "social.update_block_list")[0];
        assert!(has_attribute(operation, "input.owner", &owner.to_string()));
        assert!(has_attribute(
            operation,
            "ddd.bounded_context.name",
            "social"
        ));
        assert!(has_attribute(operation, "input.peers.count", "2"));
        assert!(has_attribute(operation, "input.action", action));
        assert!(has_attribute(operation, "output.outcome", outcome));
        assert!(has_attribute(iq, "output.outcome", outcome));
        if let Some(changed) = changed {
            assert!(has_attribute(operation, "output.changed.count", changed));
        }
        let storage = children(operation, "social.contacts.change_block_list")[0];
        assert_eq!(children(storage, "accounts.directory.find").len(), 1);
        assert!(trace.iter().all(|span| span.name != "social.roster"));
        let queries = children(storage, "postgresql.query");
        if let Some(end) = end {
            assert_eq!(children(storage, "social.contacts.decide").len(), 2);
            for boundary in ["BEGIN", end] {
                assert_eq!(
                    queries
                        .iter()
                        .filter(|span| has_attribute(span, "db.query.text", boundary))
                        .count(),
                    1
                );
            }
        } else {
            assert!(queries.is_empty());
        }
    }
}

pub fn assert_contact_traces(owner: i64, peer: i64, other: i64) {
    let spans = exporter().get_finished_spans().unwrap();
    for (request, actor, target, change, outcome, writes, response) in [
        ("1004", owner, peer, "Friend", "changed", 1, "0"),
        ("1020", peer, owner, "Ignore", "changed", 2, "0"),
        ("1022", peer, owner, "RemoveFriend", "unchanged", 0, "0"),
        ("1150", owner, peer, "Friend", "changed", 1, "0"),
        ("1151", owner, other, "Ignore", "contact_limit", 0, "9"),
    ] {
        let root = spans
            .iter()
            .find(|span| {
                span.name == "game.command"
                    && has_attribute(span, "user.id", &actor.to_string())
                    && has_attribute(span, "input.request_id", request)
            })
            .unwrap();
        let trace: Vec<_> = spans
            .iter()
            .filter(|span| span.span_context.trace_id() == root.span_context.trace_id())
            .collect();
        let child = |parent: &SpanData, name: &str| {
            *trace
                .iter()
                .find(|span| {
                    span.name == name && span.parent_span_id == parent.span_context.span_id()
                })
                .unwrap_or_else(|| {
                    panic!("missing {name} under {} for request {request}", parent.name)
                })
        };
        let job = trace
            .iter()
            .find(|span| span.name == "player_sessions.social.social_job")
            .unwrap();
        let operation = child(job, "social.change");
        assert!(has_attribute(operation, "input.owner", &actor.to_string()));
        assert!(has_attribute(operation, "input.peer", &target.to_string()));
        assert!(has_attribute(operation, "output.outcome", outcome));
        let transaction = child(operation, "social.contacts.change");
        let decision = child(transaction, "social.contacts.decide");
        assert!(has_attribute(
            decision,
            "ddd.bounded_context.name",
            "social"
        ));
        assert!(has_attribute(decision, "input.change", change));
        assert!(has_attribute(decision, "output.outcome", outcome));
        if request == "1150" || request == "1151" {
            let other_contacts = if request == "1150" { "299" } else { "300" };
            assert!(has_attribute(
                decision,
                "input.roster.other_contacts",
                other_contacts
            ));
        }
        let queries = trace.iter().filter(|span| {
            span.parent_span_id == transaction.span_context.span_id()
                && span.name == "postgresql.query"
        });
        assert!(
            queries
                .clone()
                .any(|span| has_attribute(span, "db.query.text", "COMMIT"))
        );
        let writes_in_transaction = queries
            .filter(|span| {
                ["INSERT", "DELETE", "UPDATE"]
                    .iter()
                    .any(|name| has_attribute(span, "db.operation.name", name))
            })
            .count();
        assert_eq!(
            writes_in_transaction, writes,
            "directed writes for {request}"
        );
        let complete = trace
            .iter()
            .find(|span| span.name == "player_sessions.social.social_complete")
            .unwrap();
        assert!(has_attribute(complete, "output.outcome", outcome));
        assert!(!matches!(complete.status, Status::Error { .. }));
        assert!(!trace.iter().any(|span| span.name == "social.roster"
            && span.parent_span_id == operation.span_context.span_id()));
        if request == "1004" {
            let refresh = child(job, "player_sessions.social.refresh_presence");
            assert!(has_attribute(refresh, "output.outcome", "unavailable"));
            assert!(matches!(refresh.status, Status::Error { .. }));
        }
        let reply = trace
            .iter()
            .find(|span| {
                span.name == "player_sessions.social.send_chat"
                    && has_attribute(span, "input.request_id", request)
            })
            .unwrap();
        assert!(has_attribute(reply, "output.response", response));
        assert!(trace.iter().any(|span| span.name == "mercury.response"
            && has_attribute(span, "rpc.method", "onChatAction")
            && has_attribute(span, "output.delivery", "sent")));
    }
}

pub fn assert_private_chat_eligibility(owner: i64, peer: i64) {
    let spans = exporter().get_finished_spans().unwrap();
    let owner = owner.to_string();
    let peer = peer.to_string();
    for (request, outcome) in [
        ("1120", "allowed"),
        ("1121", "blocked"),
        ("1122", "blocked"),
        ("1125", "blocked"),
        ("1123", "allowed"),
    ] {
        let root = spans
            .iter()
            .find(|span| {
                span.name == "game.command"
                    && has_attribute(span, "user.id", &owner)
                    && has_attribute(span, "input.request_id", request)
            })
            .expect("private chat command");
        let trace: Vec<_> = spans
            .iter()
            .filter(|span| span.span_context.trace_id() == root.span_context.trace_id())
            .collect();
        let job = trace
            .iter()
            .find(|span| span.name == "player_sessions.social.social_job")
            .expect("bounded Social job");
        let policy = trace
            .iter()
            .find(|span| {
                span.name == "social.private_chat_eligibility"
                    && span.parent_span_id == job.span_context.span_id()
            })
            .expect("Social eligibility decision");
        assert!(has_attribute(policy, "ddd.bounded_context.name", "social"));
        assert!(has_attribute(policy, "input.owner", &owner));
        assert!(has_attribute(policy, "input.peer", &peer));
        assert!(has_attribute(policy, "output.outcome", outcome));
        let pair = trace
            .iter()
            .find(|span| {
                span.name == "social.conversations.lock_pair"
                    && span.parent_span_id == policy.span_context.span_id()
            })
            .expect("serialized participant check");
        assert!(trace.iter().any(|span| span.name == "postgresql.query"
            && span.parent_span_id == pair.span_context.span_id()
            && span.attributes.iter().any(|attr| {
                attr.key.as_str() == "db.query.text"
                    && attr
                        .value
                        .as_str()
                        .contains("social.social_contacts WHERE ignored")
            })));
        assert!(trace.iter().any(|span| span.name == "mercury.response"
            && has_attribute(span, "rpc.method", "onChatAction")
            && has_attribute(span, "output.delivery", "sent")));
    }
}

pub fn assert_xmpp_disconnect(peer: SocketAddr, account: i64, reason: &str) {
    let (connection, spans) = xmpp_connection_span(peer);
    assert_eq!(connection.status, Status::Unset);
    assert!(
        connection
            .events
            .iter()
            .all(|event| event.name != "exception")
    );
    assert!(has_attribute(&connection, "output.outcome", "disconnected"));
    assert!(has_attribute(
        &connection,
        "output.disconnect.reason",
        reason
    ));
    assert!(spans.iter().any(|span| {
        span.name == "player_sessions.presence"
            && span.span_context.trace_id() == connection.span_context.trace_id()
            && span.parent_span_id == connection.span_context.span_id()
            && has_attribute(span, "input.id", &account.to_string())
            && has_attribute(span, "input.available", "false")
    }));
}

pub fn assert_xmpp_connection_failure(peer: SocketAddr, reason: &str) {
    let (connection, _) = xmpp_connection_span(peer);
    assert_eq!(connection.status, Status::error(reason.to_owned()));
    assert!(
        connection
            .events
            .iter()
            .any(|event| event.name == "exception")
    );
    assert!(has_attribute(&connection, "output.outcome", "failed"));
}

pub fn assert_player_spans(account: i64, login: &str, display_name: &str) {
    let spans = exporter().get_finished_spans().unwrap();
    let has = |span: &opentelemetry_sdk::trace::SpanData, key: &str, expected: &str| {
        span.attributes.iter().any(|attribute| {
            attribute.key.as_str() == key && attribute.value.to_string() == expected
        })
    };
    assert!(spans.iter().any(|span| {
        span.name == "game.authenticate"
            && has(span, "ddd.bounded_context.name", "player_sessions")
            && has(span, "user.id", &account.to_string())
            && has(span, "user.name", display_name)
            && if login.contains('@') {
                has(span, "user.email", login)
            } else {
                !span
                    .attributes
                    .iter()
                    .any(|attribute| attribute.key.as_str() == "user.email")
            }
            && has(span, "outcome", "authenticated")
            && has(span, "wot.client.language", "en")
            && has(span, "wot.client.protocol_version", "0")
    }));
    assert!(spans.iter().any(|span| {
        span.name == "game.command"
            && has(span, "ddd.bounded_context.name", "player_sessions")
            && has(span, "user.id", &account.to_string())
            && span
                .attributes
                .iter()
                .any(|attribute| attribute.key.as_str() == "rpc.method")
    }));
    assert!(
        spans
            .iter()
            .filter(|span| span.name == "game.command" || span.name == "xmpp.request")
            .all(|span| {
                !span
                    .attributes
                    .iter()
                    .any(|attribute| matches!(attribute.key.as_str(), "user.name" | "user.email"))
            }),
        "requests without identity payloads must not inherit names or emails"
    );
    for name in ["game.authenticate", "game.command", "xmpp.request"] {
        let roots: Vec<_> = spans.iter().filter(|span| span.name == name).collect();
        assert!(!roots.is_empty(), "missing {name}");
        for span in roots {
            assert!(
                has(span, "client.address", "127.0.0.1"),
                "missing IP on {name}"
            );
            assert!(has(span, "network.peer.address", "127.0.0.1"));
            for key in ["client.port", "network.peer.port"] {
                assert!(span.attributes.iter().any(|a| {
                    a.key.as_str() == key
                        && a.value
                            .to_string()
                            .parse::<u16>()
                            .is_ok_and(|port| port != 0)
                }));
            }
        }
    }
    assert!(spans.iter().any(|span| has(span, "outcome", "rejected")));
    assert!(
        spans
            .iter()
            .filter(|span| has(span, "outcome", "rejected"))
            .all(|span| {
                !span
                    .attributes
                    .iter()
                    .any(|attribute| attribute.key.as_str().starts_with("user."))
            })
    );
}

pub fn assert_garage_bootstrap(visible: bool, version_property: &str, components_count: u8) {
    let spans = exporter().get_finished_spans().unwrap();
    let has = |span: &opentelemetry_sdk::trace::SpanData, key, expected: &str| {
        span.attributes.iter().any(|attribute| {
            attribute.key.as_str() == key && attribute.value.to_string() == expected
        })
    };
    assert!(
        spans.iter().any(|bootstrap| {
            bootstrap.name == "player_sessions.enable"
                && has(
                    bootstrap,
                    "output.account.version_property",
                    version_property,
                )
                && has(
                    bootstrap,
                    "output.account.static_components_count",
                    &components_count.to_string(),
                )
                && has(
                    bootstrap,
                    "output.training_room.visible",
                    &visible.to_string(),
                )
                && has(
                    bootstrap,
                    "output.training_room.description_enabled",
                    &visible.to_string(),
                )
                && spans.iter().any(|encode| {
                    encode.name == "player_sessions.encode_garage"
                        && encode.span_context.trace_id() == bootstrap.span_context.trace_id()
                        && encode.parent_span_id == bootstrap.span_context.span_id()
                        && has(encode, "output.outcome", "encoded")
                        && encode.attributes.iter().any(|attribute| {
                            attribute.key.as_str() == "output.account.settings_count"
                                && matches!(attribute.value, opentelemetry::Value::I64(count) if count > 0)
                        })
                })
                && spans.iter().any(|response| {
                    response.name == "mercury.response"
                        && response.span_context.trace_id() == bootstrap.span_context.trace_id()
                        && response.parent_span_id == bootstrap.span_context.span_id()
                        && has(response, "rpc.method", "showGUI")
                        && has(response, "output.delivery", "sent")
                })
        }),
        "Missing Account creation attributes on a delivered garage bootstrap trace"
    );
}

pub fn assert_equipment_traces(account: i64) {
    use opentelemetry_sdk::trace::SpanData;

    let spans = exporter().get_finished_spans().unwrap();
    let has = |span: &SpanData, key: &str, expected: &str| {
        span.attributes.iter().any(|attribute| {
            attribute.key.as_str() == key && attribute.value.to_string() == expected
        })
    };
    let child = |parent: &SpanData, name| {
        spans
            .iter()
            .find(|span| {
                span.name == name
                    && span.span_context.trace_id() == parent.span_context.trace_id()
                    && span.parent_span_id == parent.span_context.span_id()
            })
            .unwrap_or_else(|| panic!("Missing {name} under {}", parent.name))
    };
    let cases = [
        (
            "755",
            "304",
            "sell_vehicle",
            "accounts.vehicles.settle_sale",
            None,
        ),
        (
            "757",
            "304",
            "sell_vehicle",
            "accounts.vehicles.settle_sale",
            None,
        ),
        (
            "863",
            "310",
            "sell_items",
            "accounts.depot.sell_depot_stock",
            None,
        ),
        (
            "865",
            "305",
            "sell_items",
            "accounts.depot.sell_depot_stock",
            Some(("9", "1600", "14400", "14400")),
        ),
        (
            "867",
            "310",
            "sell_items",
            "accounts.depot.sell_depot_stock",
            Some(("1", "400", "400", "14900")),
        ),
        (
            "870",
            "10115",
            "disassemble_equipment",
            "accounts.equipment.apply",
            None,
        ),
        (
            "871",
            "10115",
            "disassemble_equipment",
            "accounts.equipment.apply",
            Some(("1", "1600", "1600", "16500")),
        ),
        (
            "874",
            "102",
            "change_equipment",
            "accounts.equipment.apply",
            Some(("1", "100", "100", "16600")),
        ),
    ];
    let upgrades = [
        (
            "888",
            "accounts.equipment.upgrade_depot",
            Some(("29689", "29945", "input.price.credits", "3000000")),
        ),
        ("889", "accounts.equipment.upgrade_depot", None),
        (
            "891",
            "accounts.equipment.upgrade_mounted",
            Some(("13049", "13305", "input.price.credits", "3000000")),
        ),
        ("892", "accounts.equipment.upgrade_mounted", None),
        (
            "894",
            "accounts.equipment.upgrade_depot",
            Some(("40953", "41209", "input.price.components", "400")),
        ),
        ("895", "accounts.equipment.upgrade_depot", None),
        (
            "897",
            "accounts.equipment.upgrade_mounted",
            Some(("41209", "41465", "input.price.components", "2000")),
        ),
        ("898", "accounts.equipment.upgrade_mounted", None),
    ];
    let upgrade_cases =
        upgrades.map(|(request, span, _)| (request, "10050", "upgrade_equipment", span, None));
    for (request, command, operation, use_case, payout) in cases.into_iter().chain(upgrade_cases) {
        let root = spans
            .iter()
            .find(|span| {
                span.name == "game.command"
                    && has(span, "user.id", &account.to_string())
                    && has(span, "input.command_id", command)
                    && has(span, "input.request_id", request)
            })
            .unwrap();
        let dispatch = child(root, "player_sessions.commands.command");
        let gateway = child(dispatch, "player_sessions.gateway.change_progression");
        assert!(has(gateway, "input.shop_revision", "1"));
        let plan = child(gateway, "accounts.progression.plan_progression");
        assert!(has(plan, "input.operation", operation));
        let completion = child(gateway, "player_sessions.gateway.progression_response");
        let response = spans
            .iter()
            .find(|span| {
                span.name == "mercury.response"
                    && span.parent_span_id == completion.span_context.span_id()
                    && has(span, "input.request_id", request)
            })
            .unwrap();
        assert!(has(response, "output.delivery", "sent"));

        let use_case = child(plan, use_case);
        if operation == "sell_vehicle" {
            assert!(has(use_case, "ddd.bounded_context.name", "accounts"));
            assert!(has(use_case, "input.inventory_id", "1"));
            assert!(has(use_case, "input.dismiss_crew", "false"));
            let (mounted, depot, outcome) = if request == "757" {
                ("1", "1", "sold")
            } else {
                ("2", "0", "rejected")
            };
            assert!(has(use_case, "input.mounted_items.count", mounted));
            assert!(has(use_case, "input.depot_items.count", depot));
            assert!(has(use_case, "output.outcome", outcome));
        }
        let upgrade_result = upgrades
            .iter()
            .find(|(id, _, _)| *id == request)
            .and_then(|(_, _, result)| *result);
        if let Some((item, target, price_attribute, amount)) = upgrade_result {
            assert!(has(use_case, "input.item", item));
            assert!(has(use_case, price_attribute, amount));
            assert!(has(use_case, "output.item", target));
            if request == "891" {
                assert!(has(use_case, "input.inventory_id", "3"));
                assert!(has(use_case, "input.slot", "1"));
            }
        }
        if let Some((count, unit_value, received, balance)) = payout {
            assert!(spans.iter().any(|span| {
                span.name == "accounts.equipment.credit_disassembly"
                    && span.parent_span_id == use_case.span_context.span_id()
                    && has(span, "input.count", count)
                    && has(span, "input.components.per_item", unit_value)
                    && has(span, "output.components.received", received)
                    && has(span, "output.components.balance", balance)
            }));
        }
        if payout.is_some() || upgrade_result.is_some() || request == "757" {
            let commit = child(gateway, "accounts.garage.commit_progression");
            let save = child(commit, "accounts.save_progression");
            let repository = child(save, "accounts.postgres.save_progression");
            assert!(spans.iter().any(|span| {
                span.name == "postgresql.query"
                    && span.parent_span_id == repository.span_context.span_id()
                    && has(span, "db.operation.name", "UPDATE")
            }));
            assert!(has(completion, "output.outcome", "committed"));
            assert!(has(response, "output.response_code", "0"));
            assert!(spans.iter().any(|span| {
                span.name == "mercury.response"
                    && span.parent_span_id == completion.span_context.span_id()
                    && has(span, "rpc.method", "update")
                    && has(span, "output.delivery", "sent")
            }));
        } else {
            assert!(matches!(
                plan.status,
                opentelemetry::trace::Status::Error { .. }
            ));
            assert!(has(completion, "output.outcome", "rejected"));
            assert!(has(response, "output.response_code", "-1"));
            assert!(!spans.iter().any(|span| {
                span.name == "accounts.postgres.save_progression"
                    && span.span_context.trace_id() == root.span_context.trace_id()
            }));
        }
    }
}

pub fn assert_operation_traces(account: i64, research_account: i64, online_players: usize) {
    let spans = exporter().get_finished_spans().unwrap();
    let has = |span: &opentelemetry_sdk::trace::SpanData, key: &str, expected: &str| {
        span.attributes.iter().any(|attribute| {
            attribute.key.as_str() == key && attribute.value.to_string() == expected
        })
    };
    let descendant = |span: &opentelemetry_sdk::trace::SpanData,
                      root: &opentelemetry_sdk::trace::SpanData| {
        if span.span_context.trace_id() != root.span_context.trace_id() {
            return false;
        }
        let mut parent = span.parent_span_id;
        for _ in 0..spans.len() {
            if parent == root.span_context.span_id() {
                return true;
            }
            let Some(ancestor) = spans
                .iter()
                .find(|candidate| candidate.span_context.span_id() == parent)
            else {
                break;
            };
            parent = ancestor.parent_span_id;
        }
        false
    };
    for span in &spans {
        assert!(
            [
                "player_sessions",
                "accounts",
                "battles",
                "bot_controller",
                "social",
                "player_administration",
                "store",
                "training_rooms",
                "server",
            ]
            .iter()
            .any(|context| has(span, "ddd.bounded_context.name", context)),
            "{} must identify its bounded context",
            span.name,
        );
    }
    for (outcome, response_code) in [("empty", "1"), ("invalid_request", "-1")] {
        let listing = spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.list_training_rooms"
                    && has(span, "input.args.count", "5")
                    && has(span, "output.outcome", outcome)
                    && spans.iter().any(|root| {
                        root.name == "game.command"
                            && has(root, "user.id", &account.to_string())
                            && has(root, "input.command_id", "520")
                            && has(root, "input.request_id", "200")
                            && descendant(span, root)
                    })
            })
            .unwrap_or_else(|| panic!("Missing Training Rooms list trace for {outcome}"));
        assert!(spans.iter().any(|span| {
            span.name == "mercury.response"
                && has(span, "output.response_code", response_code)
                && has(span, "output.delivery", "sent")
                && descendant(span, listing)
        }));
        let resource = spans
            .iter()
            .find(|span| span.name == "mercury.response.resource" && descendant(span, listing));
        if outcome == "empty" {
            assert!(has(listing, "output.rooms.count", "0"));
            assert_eq!(
                resource.unwrap().parent_span_id,
                listing.span_context.span_id()
            );
        } else {
            assert!(resource.is_none());
        }
    }
    let command = spans
        .iter()
        .find(|root| {
            root.name == "game.command"
                && has(root, "user.id", &research_account.to_string())
                && spans
                    .iter()
                    .any(|span| span.name == "accounts.modules.research" && descendant(span, root))
                && spans.iter().any(|span| {
                    span.name == "player_sessions.gateway.progression_response"
                        && has(span, "ddd.bounded_context.name", "player_sessions")
                        && descendant(span, root)
                })
                && spans.iter().any(|span| {
                    span.name == "accounts.postgres.save_progression" && descendant(span, root)
                })
        })
        .expect("command trace must include queued persistence and response");
    assert_eq!(
        command.parent_span_id,
        opentelemetry::trace::SpanId::INVALID
    );
    for operation in [
        "accounts.project_garage",
        "accounts.encode_garage",
        "accounts.save_progression",
        "accounts.postgres.save_progression",
        "accounts.modules.research",
    ] {
        assert!(
            spans
                .iter()
                .any(|span| span.name == operation && descendant(span, command)),
            "missing {operation} under command"
        );
    }
    assert!(
        spans
            .iter()
            .any(|span| span.name == "accounts.progression.plan_progression"
                && descendant(span, command)
                && has(span, "input.operation", "research"))
    );
    assert!(spans.iter().any(|span| span.name == "mercury.response"
        && descendant(span, command)
        && has(span, "rpc.method", "onCmdResponseExt")
        && has(span, "output.response_code", "0")
        && has(span, "output.delivery", "sent")));

    let command_root = |request: &str, id: &str| {
        spans
            .iter()
            .find(|root| {
                root.name == "game.command"
                    && has(root, "user.id", &account.to_string())
                    && has(root, "input.request_id", request)
                    && has(root, "input.command_id", id)
            })
            .unwrap_or_else(|| panic!("missing command {id} request {request}"))
    };
    let stats = command_root("2000", "501");
    let online_players = online_players.to_string();
    let read = spans
        .iter()
        .find(|span| {
            span.name == "player_sessions.server_stats"
                && descendant(span, stats)
                && has(span, "output.players.online", &online_players)
        })
        .expect("online count operation");
    assert!(spans.iter().any(|span| span.name == "mercury.response"
        && span.parent_span_id == read.span_context.span_id()
        && has(span, "rpc.method", "receiveServerStats")
        && has(span, "output.delivery", "sent")));
    assert!(
        !spans
            .iter()
            .any(|span| span.name == "postgresql.query" && descendant(span, stats))
    );

    let settings = command_root("225", "1600");
    let completion = spans
        .iter()
        .find(|span| {
            span.name == "player_sessions.settings.response"
                && descendant(span, settings)
                && has(span, "output.outcome", "committed")
        })
        .expect("settings completion");
    assert!(spans.iter().any(|span| {
        span.name == "postgresql.query"
            && descendant(span, settings)
            && has(span, "db.operation.name", "UPDATE")
            && span.attributes.iter().any(|attr| {
                attr.key.as_str() == "db.query.text" && attr.value.to_string().contains("$1")
            })
    }));
    assert!(spans.iter().any(|span| span.name == "mercury.response"
        && span.parent_span_id == completion.span_context.span_id()
        && has(span, "input.request_id", "225")
        && has(span, "output.delivery", "sent")));
    for (request, operation, code, outcome) in [
        (
            "229",
            "player_sessions.gateway.change_ammunition",
            "-2",
            "invalid_request",
        ),
        (
            "239",
            "player_sessions.gateway.ammunition_response",
            "0",
            "unchanged",
        ),
    ] {
        let root = command_root(request, "108");
        let action = spans
            .iter()
            .find(|span| {
                span.name == operation
                    && descendant(span, root)
                    && has(span, "output.outcome", outcome)
            })
            .expect(outcome);
        assert!(spans.iter().any(|span| span.name == "mercury.response"
            && span.parent_span_id == action.span_context.span_id()
            && has(span, "output.response_code", code)
            && has(span, "output.delivery", "sent")));
        assert!(!spans.iter().any(|span| {
            span.name == "accounts.postgres.save_ammunition" && descendant(span, root)
        }));
        assert_eq!(
            spans.iter().any(|span| {
                span.name == "accounts.postgres.snapshot" && descendant(span, root)
            }),
            outcome == "unchanged"
        );
    }

    let failed_request = command_root("8239", "108");
    let failed_completion = spans
        .iter()
        .find(|span| {
            span.name == "player_sessions.gateway.ammunition_response"
                && descendant(span, failed_request)
                && has(span, "output.outcome", "error")
                && has(span, "output.delivery", "queued")
        })
        .expect("failed ammunition write");
    assert!(matches!(
        failed_completion.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    assert!(spans.iter().any(|span| span.name == "mercury.response"
        && span.parent_span_id == failed_completion.span_context.span_id()
        && has(span, "output.response_code", "-1")
        && has(span, "output.delivery", "sent")));

    let replacement = spans
        .iter()
        .find(|admission| {
            admission.name == "player_sessions.admit"
                && has(admission, "user.id", &account.to_string())
                && has(admission, "output.outcome", "replaced")
                && spans.iter().any(|root| {
                    root.name == "game.authenticate"
                        && has(root, "user.id", &account.to_string())
                        && admission.parent_span_id == root.span_context.span_id()
                })
        })
        .expect("Expected a replacement admission");
    assert!(
        spans
            .iter()
            .any(|span| span.name == "mercury.login.response"
                && span.parent_span_id == replacement.span_context.span_id()
                && has(span, "output.response_code", "1")
                && has(span, "output.delivery", "sent"))
    );
    assert!(
        spans.iter().all(|span| {
            !span.name.split('.').any(|segment| {
                matches!(
                    segment,
                    "application" | "domain" | "infrastructure" | "presentation"
                )
            })
        }),
        "exported span names must omit architecture layer segments"
    );
    let message = spans
        .iter()
        .find(|root| {
            root.name == "xmpp.request"
                && has(root, "ddd.bounded_context.name", "player_sessions")
                && spans.iter().any(|span| {
                    span.name == "social.send_private_message"
                        && has(span, "output.outcome", "committed")
                        && descendant(span, root)
                })
                && spans.iter().any(|enqueue| {
                    enqueue.name == "player_sessions.enqueue"
                        && has(enqueue, "output.delivery", "queued")
                        && descendant(enqueue, root)
                        && spans.iter().any(|response| {
                            response.name == "xmpp.response"
                                && response.parent_span_id == enqueue.span_context.span_id()
                        })
                })
                && ["player_sessions.xmpp.handle", "xmpp.response"]
                    .iter()
                    .all(|operation| {
                        spans.iter().any(|span| {
                            span.name == *operation
                                && has(span, "ddd.bounded_context.name", "player_sessions")
                                && descendant(span, root)
                        })
                    })
        })
        .expect("XMPP message must retain its parent through database persistence and outgoing delivery");
    assert_eq!(
        message.parent_span_id,
        opentelemetry::trace::SpanId::INVALID
    );
    assert!(spans.iter().any(|span| {
        span.name == "postgresql.query"
            && descendant(span, message)
            && has(span, "ddd.bounded_context.name", "social")
            && has(
                span,
                "db.query.text",
                "INSERT INTO social.private_messages(conversation_id,sender_id,body) VALUES($1,$2,$3) RETURNING id,sent_at",
            )
            && has(span, "db.system.name", "postgresql")
    }));
    let send = spans
        .iter()
        .find(|span| {
            span.name == "social.conversations.send_private_message" && descendant(span, message)
        })
        .expect("Social must persist the message under the incoming request");
    let command = spans
        .iter()
        .find(|span| {
            span.name == "social.send_private_message"
                && span.span_context.span_id() == send.parent_span_id
        })
        .unwrap();
    assert!(command.attributes.iter().any(|attribute| {
        attribute.key.as_str() == "output.message.id"
            && attribute
                .value
                .to_string()
                .parse::<i64>()
                .is_ok_and(|id| id > 0)
    }));
    for boundary in ["BEGIN", "COMMIT"] {
        assert_eq!(
            spans
                .iter()
                .filter(|span| {
                    span.name == "postgresql.query"
                        && descendant(span, message)
                        && has(span, "ddd.bounded_context.name", "social")
                        && has(span, "db.query.text", boundary)
                })
                .count(),
            1
        );
    }
    assert!(
        !spans
            .iter()
            .any(|span| span.name == "social.conversations.load" && descendant(span, message))
    );
    let invalid = spans
        .iter()
        .find(|span| {
            span.name == "social.send_private_message"
                && has(span, "output.outcome", "invalid_body")
                && has(span, "input.owner", &account.to_string())
                && has(span, "input.text.bytes", "3")
        })
        .expect("Whitespace message should be rejected before persistence");
    let invalid_request = spans
        .iter()
        .find(|span| span.name == "xmpp.request" && descendant(invalid, span))
        .unwrap();
    assert!(
        spans
            .iter()
            .any(|span| span.name == "xmpp.response" && descendant(span, invalid_request))
    );
    assert!(
        !spans
            .iter()
            .any(|span| span.name == "postgresql.query" && descendant(span, invalid_request))
    );
    let blocked = spans
        .iter()
        .find(|span| {
            span.name == "social.send_private_message"
                && has(span, "output.outcome", "blocked")
                && has(span, "input.owner", &account.to_string())
        })
        .expect("A blocked message should roll back under the participant locks");
    assert!(spans.iter().any(|span| span.name == "postgresql.query"
        && descendant(span, blocked)
        && has(span, "ddd.bounded_context.name", "social")
        && has(span, "db.query.text", "ROLLBACK")));
    let directory = spans
        .iter()
        .find(|span| {
            span.name == "accounts.directory.find"
                && span.parent_span_id == send.span_context.span_id()
                && has(span, "ddd.bounded_context.name", "accounts")
                && has(span, "input.ids.count", "2")
        })
        .expect("Social must resolve both participants through Accounts");
    assert!(spans.iter().any(|span| {
        span.name == "postgresql.query"
            && span.parent_span_id == directory.span_context.span_id()
            && has(span, "ddd.bounded_context.name", "accounts")
            && has(
                span,
                "db.query.text",
                "SELECT id, display_name FROM accounts.accounts WHERE id = ANY($1)",
            )
    }));
    assert!(
        spans
            .iter()
            .filter(|span| descendant(span, message))
            .all(|span| {
                !span.attributes.iter().any(|attribute| {
                    attribute.key.as_str().contains("password")
                        || attribute.value.to_string().contains("Online reply")
                })
            })
    );
}

pub async fn assert_database_failure(url: &str) {
    use wot_accounts::test_support::{AccountRepository, PostgresAccounts};
    let repository = PostgresAccounts::new(
        wot_server_runtime::test_support::connect_database(url, 1)
            .await
            .unwrap(),
    );
    let pool = repository.connection_pool();
    let metric_exporter = InMemoryMetricExporter::default();
    let provider = SdkMeterProvider::builder()
        .with_periodic_exporter(metric_exporter.clone())
        .build();
    wot_server_runtime::test_support::configure_database_metrics(
        &provider.meter("database-test"),
        &pool,
    );
    assert!(
        repository
            .credentials("missing-metrics-test-player")
            .await
            .unwrap()
            .is_none()
    );
    let connection = pool.acquire().await.unwrap();
    let check_pool = |idle, non_idle| {
        provider.force_flush().unwrap();
        let exports = metric_exporter.get_finished_metrics().unwrap();
        assert_pool_metrics(exports.last().unwrap(), idle, non_idle);
    };
    check_pool(0, 1);
    drop(connection);
    tokio::time::timeout(Duration::from_secs(2), async {
        while pool.num_idle() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    check_pool(1, 0);

    pool.close().await;
    let before = exporter().get_finished_spans().unwrap().len();
    assert!(repository.snapshot(-1).await.is_err());
    let spans = exporter().get_finished_spans().unwrap();
    let snapshot = spans
        .iter()
        .skip(before)
        .find(|span| {
            span.name == "accounts.postgres.snapshot" && has_attribute(span, "input.id", "-1")
        })
        .unwrap();
    assert!(
        spans.iter().skip(before).any(|span| {
            span.name == "postgresql.query"
                && span.parent_span_id == snapshot.span_context.span_id()
                && span.span_context.trace_id() == snapshot.span_context.trace_id()
                && matches!(span.status, opentelemetry::trace::Status::Error { .. })
                && span.attributes.iter().any(|attribute| {
                    attribute.key.as_str() == "db.query.text"
                        && attribute.value.to_string() == "BEGIN"
                })
                && span
                    .attributes
                    .iter()
                    .any(|attribute| attribute.key.as_str() == "error.type")
        }),
        "database failure must retain SQL text and error status"
    );

    provider.force_flush().unwrap();
    let exports = metric_exporter.get_finished_metrics().unwrap();
    let export = exports.last().unwrap();
    assert_pool_metrics(export, 0, 0);
    let metric = export
        .scope_metrics()
        .flat_map(|scope| scope.metrics())
        .find(|metric| metric.name() == "wot.db.operation.duration")
        .unwrap();
    assert_eq!(metric.unit(), "s");
    let AggregatedMetrics::F64(MetricData::Histogram(histogram)) = metric.data() else {
        panic!("expected a database operation duration histogram");
    };
    for (operation, outcome) in [("SELECT", "success"), ("BEGIN", "error")] {
        assert!(
            histogram.data_points().any(|point| {
                point.count() > 0
                    && point.attributes().count() == 3
                    && [
                        ("ddd.bounded_context.name", "accounts"),
                        ("db.operation.name", operation),
                        ("outcome", outcome),
                    ]
                    .into_iter()
                    .all(|(key, value)| {
                        point.attributes().any(|attribute| {
                            attribute.key.as_str() == key && attribute.value.as_str() == value
                        })
                    })
            }),
            "missing database metric for {operation} with outcome {outcome}"
        );
    }
}

fn assert_pool_metrics(export: &ResourceMetrics, idle: u64, non_idle: u64) {
    let gauge = |name| {
        let metric = export
            .scope_metrics()
            .flat_map(|scope| scope.metrics())
            .find(|metric| metric.name() == name)
            .unwrap();
        assert_eq!(metric.unit(), "{connection}");
        let AggregatedMetrics::U64(MetricData::Gauge(gauge)) = metric.data() else {
            panic!("expected a connection gauge for {name}");
        };
        gauge
    };
    assert_eq!(
        gauge("wot.db.pool.capacity")
            .data_points()
            .next()
            .unwrap()
            .value(),
        1
    );
    let connections = gauge("wot.db.pool.connections");
    for (state, count) in [("idle", idle), ("non_idle", non_idle)] {
        let point = connections
            .data_points()
            .find(|point| {
                point.attributes().any(|attribute| {
                    attribute.key.as_str() == "state" && attribute.value.as_str() == state
                })
            })
            .unwrap();
        assert_eq!(point.value(), count);
    }
}
