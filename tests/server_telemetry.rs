use axum::{Router, body::Bytes, extract::State, http::Uri};
use opentelemetry_proto::tonic::{
    collector::{
        logs::v1::ExportLogsServiceRequest, metrics::v1::ExportMetricsServiceRequest,
        trace::v1::ExportTraceServiceRequest,
    },
    common::v1::any_value::Value,
    resource::v1::Resource,
};
use prost::Message;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpListener, sync::mpsc};
use wot_screenplay::Actor;

struct ServerHome(PathBuf);

impl ServerHome {
    fn new() -> Self {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = Self(std::env::temp_dir().join(format!(
            "wot-server-telemetry-{}-{suffix}",
            std::process::id()
        )));
        fs::create_dir(&home.0).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_wot-server"), home.executable()).unwrap();
        fs::create_dir(home.0.join("resources")).unwrap();
        fs::write(
            home.0.join("resources/manifest.json"),
            r#"{"format_version":1,"component_client_classes":[],"game_version":"synthetic-client-build"}"#,
        )
        .unwrap();
        home
    }

    fn executable(&self) -> PathBuf {
        self.0
            .join(format!("wot-server{}", std::env::consts::EXE_SUFFIX))
    }

    async fn run(&self, args: &[&str], endpoint: Option<String>) -> Output {
        let mut command = Command::new(self.executable());
        command
            .current_dir(&self.0)
            .args(["--resource-dir", "resources", "--private-key", "login.pem"])
            .args(args)
            .env("WOT_DATABASE_URL", "invalid")
            .env("NO_PROXY", "127.0.0.1");
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("OTEL_") {
                command.env_remove(name);
            }
        }
        if let Some(endpoint) = endpoint {
            command
                .env("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint)
                .env("OTEL_EXPORTER_OTLP_TIMEOUT", "2000");
        }
        let output = tokio::task::spawn_blocking(move || command.output())
            .await
            .unwrap()
            .unwrap();
        assert!(
            !output.status.success(),
            "fixture intentionally fails startup"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Server stopped with an error"),
            "{output:?}"
        );
        output
    }
}

impl Drop for ServerHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn execute<'a>(
    args: &'a [&str],
    database_url: Option<&'a str>,
) -> impl FnOnce(&mut &str) -> Output {
    move |executable| {
        let mut command = Command::new(*executable);
        command.args(args).env_remove("WOT_DATABASE_URL");
        if let Some(url) = database_url {
            command.env("WOT_DATABASE_URL", url);
        }
        command.output().unwrap()
    }
}

fn start_with(
    level: &str,
    endpoint: Option<String>,
) -> impl AsyncFnOnce(&mut ServerHome) -> Output {
    async move |home| home.run(&["--log-level", level], endpoint).await
}

#[test]
fn cli_requires_startup_inputs_and_hides_the_database_environment_value() {
    let mut operator = Actor::named("Server operator").who_can(env!("CARGO_BIN_EXE_wot-server"));
    let missing = operator.attempts_to(execute(&[], None));
    assert_eq!(missing.status.code(), Some(2));
    let diagnostics = String::from_utf8(missing.stderr).unwrap();
    for flag in ["--resource-dir", "--database-url", "--private-key"] {
        assert!(diagnostics.contains(flag), "{diagnostics}");
    }

    let credential = "postgresql://example:private-password@localhost/example";
    let help = operator.attempts_to(execute(&["--help"], Some(credential)));
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).unwrap();
    assert!(help.contains("WOT_DATABASE_URL"));
    assert!(!help.contains(credential));
}

#[tokio::test]
async fn console_filter_is_independent_of_otlp() {
    let mut operator = Actor::named("Server operator").who_can(ServerHome::new());
    let info = operator.attempts_to_async(start_with("info", None)).await;
    assert!(String::from_utf8_lossy(&info.stderr).contains("Starting server"));
    let invalid = operator
        .attempts_to_async(start_with("warn", Some("invalid endpoint".into())))
        .await;
    let stderr = String::from_utf8_lossy(&invalid.stderr);
    assert!(stderr.contains("OpenTelemetry export disabled"), "{stderr}");
    assert!(!stderr.contains("Starting server"), "{stderr}");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (send, mut receive) = mpsc::unbounded_channel();
    let app =
        Router::new()
            .fallback(
                |State(send): State<mpsc::UnboundedSender<(String, Bytes)>>,
                 uri: Uri,
                 bytes: Bytes| async move {
                    let _ = send.send((uri.path().into(), bytes));
                },
            )
            .with_state(send);
    let collector = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let exported = operator
        .attempts_to_async(start_with("warn", Some(endpoint)))
        .await;
    assert!(!String::from_utf8_lossy(&exported.stderr).contains("Starting server"));

    collector.abort();
    let requests: Vec<_> = std::iter::from_fn(|| receive.try_recv().ok()).collect();
    for (path, payload) in &requests {
        match path.as_str() {
            "/v1/logs" => {
                for logs in ExportLogsServiceRequest::decode(payload.clone())
                    .unwrap()
                    .resource_logs
                {
                    assert_resource(logs.resource);
                }
            }
            "/v1/traces" => {
                for traces in ExportTraceServiceRequest::decode(payload.clone())
                    .unwrap()
                    .resource_spans
                {
                    assert_resource(traces.resource);
                }
            }
            "/v1/metrics" => {
                for metrics in ExportMetricsServiceRequest::decode(payload.clone())
                    .unwrap()
                    .resource_metrics
                {
                    assert_resource(metrics.resource);
                }
            }
            _ => panic!("unexpected export {path}"),
        }
    }
    for (path, marker) in [
        ("/v1/logs", &b"Starting server"[..]),
        ("/v1/traces", &b"server.load_resources"[..]),
        ("/v1/metrics", &b"wot.server.uptime"[..]),
    ] {
        assert!(
            requests.iter().any(|(received_path, payload)| {
                received_path == path && payload.windows(marker.len()).any(|bytes| bytes == marker)
            }),
            "missing {path} export"
        );
    }
}

#[test]
fn resource_bundle_preserves_source_version_and_reads_legacy_manifests() {
    let mut publisher = Actor::named("Resource publisher").who_can(ServerHome::new());
    assert_eq!(
        publisher.asks(game_version_in("resources")).as_deref(),
        Some("synthetic-client-build")
    );

    publisher.attempts_to(write_legacy_manifest);
    assert_eq!(publisher.asks(game_version_in("resources")), None);

    publisher.attempts_to(publish_bundle("new-bundle", "source-version"));
    assert_eq!(
        publisher.asks(game_version_in("new-bundle")).as_deref(),
        Some("source-version")
    );
}

fn game_version_in(directory: &str) -> impl FnOnce(&ServerHome) -> Option<String> {
    move |home| {
        wot_resources::ResourceBundle::open(&home.0.join(directory))
            .unwrap()
            .game_version()
            .map(str::to_owned)
    }
}

fn write_legacy_manifest(home: &mut ServerHome) {
    fs::write(
        home.0.join("resources/manifest.json"),
        r#"{"format_version":1,"component_client_classes":[]}"#,
    )
    .unwrap();
}

fn publish_bundle(directory: &str, version: &str) -> impl FnOnce(&mut ServerHome) {
    move |home| {
        let output = home.0.join(directory);
        fs::create_dir(&output).unwrap();
        wot_resources::ResourceBundle::write_manifest_with_version(
            &output,
            Default::default(),
            Some(version.into()),
        )
        .unwrap();
    }
}

fn assert_resource(resource: Option<Resource>) {
    let attributes = resource.unwrap().attributes;
    if let Some(version) = option_env!("WOT_GAME_VERSION").filter(|value| !value.is_empty()) {
        assert!(attributes.iter().any(|attribute| {
            attribute.key == "wot.game.build_version"
                && attribute
                    .value
                    .as_ref()
                    .and_then(|value| value.value.as_ref())
                    == Some(&Value::StringValue(version.into()))
        }));
    }
    for (key, expected) in [
        ("service.name", "wot-server"),
        (
            "service.version",
            option_env!("WOT_SERVER_VERSION")
                .filter(|version| !version.is_empty())
                .unwrap_or(env!("CARGO_PKG_VERSION")),
        ),
        ("wot.game.version", "synthetic-client-build"),
    ] {
        assert!(
            attributes.iter().any(|attribute| {
                attribute.key == key
                    && attribute
                        .value
                        .as_ref()
                        .and_then(|value| value.value.as_ref())
                        == Some(&Value::StringValue(expected.into()))
            }),
            "missing {key}={expected}"
        );
    }
}
