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
    trace::v1::{Span, SpanFlags, status},
};
use opentelemetry_sdk::trace::SpanData;
use prost::Message;
use tokio_stream::{StreamExt, wrappers::TcpListenerStream};
use wot_bot_protocol::{self as bot_api, bot_connector_client::BotConnectorClient, client_message};

#[path = "quickybaby_firing.rs"]
mod quickybaby_firing;

#[derive(Clone)]
struct RejectFirstCommand(SocketAddr);

#[tonic::async_trait]
impl bot_api::bot_connector_server::BotConnector for RejectFirstCommand {
    type OpenStream = tonic::Streaming<bot_api::ServerMessage>;

    async fn open(
        &self,
        request: tonic::Request<tonic::Streaming<bot_api::ClientMessage>>,
    ) -> Result<tonic::Response<Self::OpenStream>, tonic::Status> {
        let mut server = BotConnectorClient::connect(format!("http://{}", self.0))
            .await
            .map_err(|error| tonic::Status::unavailable(error.to_string()))?;
        let (metadata, _, input) = request.into_parts();
        let mut reject = true;
        let mut request =
            tonic::Request::new(input.take_while(Result::is_ok).filter_map(move |message| {
                let mut message = message.ok()?;
                if let Some(client_message::Message::Command(command)) = &mut message.message
                    && std::mem::take(&mut reject)
                {
                    command.action = None;
                }
                Some(message)
            }));
        *request.metadata_mut() = metadata;
        server.open(request).await
    }
}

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
    proxy: tokio::task::JoinHandle<Result<(), tonic::transport::Error>>,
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
            .args(["--endpoint", &format!("http://{endpoint}")])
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
        let (proxy_address, proxy, collector_address, collector) = runtime.block_on(async {
            let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy_address = proxy_listener.local_addr().unwrap();
            let proxy = tokio::spawn(
                tonic::transport::Server::builder()
                    .add_service(bot_api::bot_connector_server::BotConnectorServer::new(
                        RejectFirstCommand(bot_address),
                    ))
                    .serve_with_incoming(TcpListenerStream::new(proxy_listener)),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let collector_address = listener.local_addr().unwrap();
            let collector = tokio::spawn(async move {
                axum::serve(
                    listener,
                    Router::new().fallback(collect).with_state(collector_state),
                )
                .await
            });
            (proxy_address, proxy, collector_address, collector)
        });
        Self {
            bot: PackagedBot::start(proxy_address, Some(collector_address)),
            exported,
            proxy,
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
                span.name == "bot.command.send"
                    && string_attribute(span, "input.command.kind") == Some("drive")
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
        for (outcome, reason) in [("accepted", "accepted"), ("rejected", "invalid_command")] {
            if command_receipt(&exported.spans, outcome, reason).is_none() {
                return Some(format!("QuickyBaby {outcome} command trace for {reason}"));
            }
        }
        [
            "wot.bot.registrations",
            "wot.bot.active_seats",
            "wot.bot.decision.duration",
            "wot.bot.commands",
            "wot.bot.command.round_trip",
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
        self.proxy.abort();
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
        .filter(|span| span.name.starts_with("battles.bot."))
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
    child(&server, "battles.bot.register", register, true, None);

    for (outcome, reason) in [("accepted", "accepted"), ("rejected", "invalid_command")] {
        let receive = command_receipt(connector, outcome, reason).unwrap();
        let decision = connector
            .iter()
            .find(|span| span.name == "bot.decide" && span.trace_id == receive.trace_id)
            .unwrap();
        let request = attribute(&receive.attributes, "input.request_id").unwrap();
        let sent = child(
            connector,
            "bot.command.send",
            decision,
            false,
            Some(request),
        );
        let submit = child(&server, "battles.bot.submit", sent, true, Some(request));
        let parent = if outcome == "accepted" {
            child(&server, "battles.bot.command", submit, false, Some(request))
        } else {
            assert_eq!(
                string_attribute(submit, "output.outcome"),
                Some("invalid_command")
            );
            assert_eq!(
                submit.status.as_ref().unwrap().code,
                status::StatusCode::Error as i32
            );
            submit
        };
        let delivery = child(
            &server,
            "battles.bot.delivery",
            parent,
            false,
            Some(request),
        );
        assert_eq!(
            string_attribute(delivery, "output.outcome"),
            Some("delivered")
        );
        assert_eq!(
            string_attribute(delivery, "input.bot.event"),
            Some("command_result")
        );
        assert_eq!(receive.parent_span_id, delivery.span_id);
        assert!(remote_parent(receive));
    }
}

fn command_receipt<'a>(spans: &'a [Span], outcome: &str, reason: &str) -> Option<&'a Span> {
    spans.iter().find(|span| {
        span.name == "bot.command.receive"
            && string_attribute(span, "output.outcome") == Some(outcome)
            && string_attribute(span, "output.reason") == Some(reason)
    })
}

fn child<'a>(
    spans: &'a [Span],
    name: &str,
    parent: &Span,
    remote: bool,
    request: Option<&Value>,
) -> &'a Span {
    let span = spans
        .iter()
        .find(|span| {
            span.name == name
                && span.parent_span_id == parent.span_id
                && request
                    .is_none_or(|id| attribute(&span.attributes, "input.request_id") == Some(id))
        })
        .unwrap_or_else(|| panic!("missing {name} child of {}", parent.name));
    assert_eq!(span.trace_id, parent.trace_id, "{name}");
    assert_eq!(remote_parent(span), remote, "{name}");
    span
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
