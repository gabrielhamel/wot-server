use std::{
    collections::BTreeSet,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{StatusCode, Uri},
};
use opentelemetry_proto::tonic::{
    collector::{
        logs::v1::ExportLogsServiceRequest, metrics::v1::ExportMetricsServiceRequest,
        trace::v1::ExportTraceServiceRequest,
    },
    common::v1::{KeyValue, any_value::Value},
    resource::v1::Resource,
    trace::v1::{Span, SpanFlags},
};
use opentelemetry_sdk::trace::SpanData;
use prost::Message;

#[derive(Default)]
struct Exported {
    spans: Vec<Span>,
    metrics: BTreeSet<String>,
    registered_log: bool,
}

async fn collect(
    State(exported): State<Arc<Mutex<Exported>>>,
    uri: Uri,
    bytes: Bytes,
) -> StatusCode {
    let mut exported = exported.lock().unwrap();
    match uri.path() {
        "/v1/traces" => {
            for group in ExportTraceServiceRequest::decode(bytes)
                .unwrap()
                .resource_spans
            {
                assert_service(group.resource);
                exported
                    .spans
                    .extend(group.scope_spans.into_iter().flat_map(|scope| scope.spans));
            }
        }
        "/v1/metrics" => {
            for group in ExportMetricsServiceRequest::decode(bytes)
                .unwrap()
                .resource_metrics
            {
                assert_service(group.resource);
                exported.metrics.extend(
                    group
                        .scope_metrics
                        .into_iter()
                        .flat_map(|scope| scope.metrics.into_iter().map(|metric| metric.name)),
                );
            }
        }
        "/v1/logs" => {
            for group in ExportLogsServiceRequest::decode(bytes)
                .unwrap()
                .resource_logs
            {
                assert_service(group.resource);
                exported.registered_log |= group
                    .scope_logs
                    .iter()
                    .flat_map(|scope| &scope.log_records)
                    .any(|record| {
                        matches!(
                            record.body.as_ref().and_then(|body| body.value.as_ref()),
                            Some(Value::StringValue(body)) if body == "Registered QuickyBaby"
                        )
                    });
            }
        }
        _ => return StatusCode::NOT_FOUND,
    }
    StatusCode::OK
}

fn assert_service(resource: Option<Resource>) {
    let resource = resource.unwrap();
    assert_eq!(
        attribute(&resource.attributes, "service.name"),
        Some(&Value::StringValue("wot-bot-quickybaby".into()))
    );
}

pub(super) struct TracedConnector {
    bot: PackagedBot,
    exported: Arc<Mutex<Exported>>,
    collector: tokio::task::JoinHandle<std::io::Result<()>>,
}

fn stage_package_file(source: &Path, destination: &Path) {
    if source.is_dir() {
        fs::create_dir(destination).unwrap();
        for entry in source.read_dir().unwrap() {
            let entry = entry.unwrap();
            stage_package_file(&entry.path(), &destination.join(entry.file_name()));
        }
    } else if fs::hard_link(source, destination).is_err() {
        fs::copy(source, destination).unwrap();
    }
}

struct PackagedBot {
    child: Child,
    _installation: tempfile::TempDir,
}

impl PackagedBot {
    fn start(endpoint: SocketAddr, collector: Option<SocketAddr>) -> Self {
        let resources = PathBuf::from(std::env::var_os("WOT_RESOURCE_DIR").unwrap());
        Self::start_with_resources(endpoint, collector, &resources)
    }

    fn start_with_resources(
        endpoint: SocketAddr,
        collector: Option<SocketAddr>,
        resources: &Path,
    ) -> Self {
        let binary = PathBuf::from(std::env::var_os("WOT_QUICKYBABY_BIN").expect(
            "Run cargo e2e to build QuickyBaby and run the cross-process trace regression",
        ));
        let installation = tempfile::tempdir().unwrap();
        let package = installation.path().join("quickybaby");
        fs::create_dir(&package).unwrap();
        let executable = package.join(binary.file_name().unwrap());
        stage_package_file(&binary, &executable);
        stage_package_file(resources, &package.join("resources"));
        let working_directory = installation.path().join("empty");
        fs::create_dir(&working_directory).unwrap();
        let mut command = Command::new(executable);
        for (key, _) in
            std::env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("OTEL_"))
        {
            command.env_remove(key);
        }
        if let Some(collector) = collector {
            command
                .env("OTEL_EXPORTER_OTLP_ENDPOINT", format!("http://{collector}"))
                .env("OTEL_BSP_SCHEDULE_DELAY", "100")
                .env("OTEL_BLRP_SCHEDULE_DELAY", "100")
                .env("OTEL_METRIC_EXPORT_INTERVAL", "100");
        }
        let child = command
            .current_dir(working_directory)
            .args([
                "--endpoint",
                &format!("http://localhost:{}", endpoint.port()),
            ])
            .spawn()
            .unwrap();
        Self {
            child,
            _installation: installation,
        }
    }
}

impl Drop for PackagedBot {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl TracedConnector {
    pub(super) fn start(runtime: &tokio::runtime::Handle, bot_address: SocketAddr) -> Self {
        let exported = Arc::new(Mutex::new(Exported::default()));
        let collector_state = exported.clone();
        let (collector_address, collector) = runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let collector_address = listener.local_addr().unwrap();
            let collector = tokio::spawn(async move {
                axum::serve(
                    listener,
                    Router::new().fallback(collect).with_state(collector_state),
                )
                .await
            });
            (collector_address, collector)
        });
        Self {
            bot: PackagedBot::start(bot_address, Some(collector_address)),
            exported,
            collector,
        }
    }

    pub(super) fn running(&mut self) -> bool {
        self.bot.child.try_wait().unwrap().is_none()
    }

    pub(super) fn pending_export(&self, expected_peers: &[(u32, u32)]) -> Option<String> {
        let exported = self.exported.lock().unwrap();
        if !exported.registered_log {
            return Some("QuickyBaby registration log".into());
        }
        let commanded_seats: BTreeSet<_> = exported
            .spans
            .iter()
            .filter(|span| {
                span.name == "client.command"
                    && string_attribute(span, "input.method") == Some("vehicle_moveWith")
                    && string_attribute(span, "output.outcome") == Some("sent")
                    && exported.spans.iter().any(|parent| {
                        parent.name == "bot.command.send"
                            && parent.span_id == span.parent_span_id
                            && exported.spans.iter().any(|ancestor| {
                                ancestor.name == "bot.decide"
                                    && ancestor.span_id == parent.parent_span_id
                            })
                    })
            })
            .filter_map(|span| unsigned_attribute(span, "input.entity_id"))
            .collect();
        for &(seat, peers) in expected_peers {
            if !commanded_seats.contains(&seat) {
                return Some(format!("drive command for seat {seat}"));
            }
            if !exported.spans.iter().any(|span| {
                span.name == "bot.decide"
                    && unsigned_attribute(span, "input.entity_id") == Some(seat)
                    && unsigned_attribute(span, "input.bot.teammates") == Some(peers)
                    && string_attribute(span, "output.outcome") != Some("idle")
            }) {
                return Some(format!(
                    "seat {seat} deciding with {peers} connector teammates"
                ));
            }
        }
        if exported
            .spans
            .iter()
            .filter(|s| s.name == "bot.connect")
            .count()
            < expected_peers.len()
        {
            return Some("QuickyBaby native session startup traces".into());
        }
        [
            "wot.bot.registrations",
            "wot.bot.active_seats",
            "wot.bot.decision.duration",
            "wot.bot.commands",
            "wot.bot.connections",
            "wot.bot.connection.events",
        ]
        .into_iter()
        .find(|metric| !exported.metrics.contains(*metric))
        .map(str::to_owned)
    }

    pub(super) fn spans(&self) -> Vec<Span> {
        self.exported.lock().unwrap().spans.clone()
    }
}

impl Drop for TracedConnector {
    fn drop(&mut self) {
        self.collector.abort();
    }
}

pub(super) fn verify_connector_traces(connector: &[Span], server: &[SpanData]) {
    let map_loads: Vec<_> = connector
        .iter()
        .filter(|span| span.name == "bot.load_map")
        .collect();
    assert_eq!(
        map_loads.len(),
        1,
        "all three assigned seats share the loaded map"
    );
    assert_eq!(
        string_attribute(map_loads[0], "output.outcome"),
        Some("loaded")
    );
    let server: Vec<_> = server
        .iter()
        .filter(|span| span.name.starts_with("player_sessions.bot."))
        .cloned()
        .map(Span::from)
        .collect();
    let register = connector
        .iter()
        .find(|span| span.name == "bot.register")
        .unwrap();
    assert_eq!(
        string_attribute(register, "output.outcome"),
        Some("registered")
    );
    let registered = server
        .iter()
        .find(|span| {
            span.name == "player_sessions.bot.register" && span.parent_span_id == register.span_id
        })
        .unwrap();
    assert_eq!(registered.trace_id, register.trace_id);
    assert!(remote_parent(registered));

    let mut admitted = BTreeSet::new();
    for startup in connector.iter().filter(|span| span.name == "bot.connect") {
        assert!(remote_parent(startup));
        assert_eq!(string_attribute(startup, "output.outcome"), Some("started"));
        let assignment = server
            .iter()
            .find(|span| {
                span.name == "player_sessions.bot.assign" && span.span_id == startup.parent_span_id
            })
            .expect("each headless client should be linked to its own server assignment");
        assert_eq!(assignment.trace_id, startup.trace_id);
        assert!(admitted.insert(assignment.span_id.clone()));
    }
    assert_eq!(admitted.len(), 3);

    let mut driven = BTreeSet::new();
    for sent in connector.iter().filter(|span| {
        span.name == "client.command"
            && string_attribute(span, "input.method") == Some("vehicle_moveWith")
    }) {
        let Some(command) = connector
            .iter()
            .find(|span| span.span_id == sent.parent_span_id)
        else {
            continue;
        };
        assert_eq!(command.name, "bot.command.send");
        assert_eq!(string_attribute(command, "output.outcome"), Some("queued"));
        assert_eq!(
            string_attribute(command, "input.command.kind"),
            Some("drive")
        );
        let Some(decision) = connector
            .iter()
            .find(|span| span.span_id == command.parent_span_id)
        else {
            continue;
        };
        assert_eq!(decision.name, "bot.decide");
        assert_eq!(decision.trace_id, sent.trace_id);
        assert_eq!(command.trace_id, sent.trace_id);
        assert!(!remote_parent(sent));
        assert_eq!(string_attribute(sent, "output.outcome"), Some("sent"));
        let entity = unsigned_attribute(sent, "input.entity_id").unwrap();
        assert_eq!(unsigned_attribute(command, "input.entity_id"), Some(entity));
        assert_eq!(
            unsigned_attribute(decision, "input.entity_id"),
            Some(entity)
        );
        driven.insert(entity);
    }
    assert_eq!(driven.len(), 3);
}

fn remote_parent(span: &Span) -> bool {
    span.flags & SpanFlags::ContextIsRemoteMask as u32 != 0
}

fn unsigned_attribute(span: &Span, key: &str) -> Option<u32> {
    match attribute(&span.attributes, key)? {
        Value::IntValue(value) => u32::try_from(*value).ok(),
        Value::StringValue(value) => value.parse().ok(),
        _ => None,
    }
}

fn string_attribute<'a>(span: &'a Span, key: &str) -> Option<&'a str> {
    match attribute(&span.attributes, key)? {
        Value::StringValue(value) => Some(value),
        _ => None,
    }
}

fn attribute<'a>(attributes: &'a [KeyValue], key: &str) -> Option<&'a Value> {
    attributes
        .iter()
        .find(|attribute| attribute.key == key)?
        .value
        .as_ref()?
        .value
        .as_ref()
}
