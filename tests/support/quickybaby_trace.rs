use clap::Parser;
use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider, SpanData};
use tokio_stream::{StreamExt, wrappers::TcpListenerStream};
use tracing::instrument::WithSubscriber;
use tracing_subscriber::prelude::*;
use wot_bot_protocol::{self as bot_api, bot_connector_client::BotConnectorClient, client_message};

#[derive(Clone)]
struct RejectFirstCommand(std::net::SocketAddr);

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

pub(super) struct TracedConnector {
    pub(super) connector: tokio::task::JoinHandle<anyhow::Result<()>>,
    pub(super) exporter: InMemorySpanExporter,
    pub(super) proxy_stop: tokio::sync::oneshot::Sender<()>,
    pub(super) proxy: tokio::task::JoinHandle<Result<(), tonic::transport::Error>>,
}

pub(super) fn start_traced_connector(
    runtime: &tokio::runtime::Handle,
    bot_address: std::net::SocketAddr,
    resources: wot_resources::ResourceBundle,
) -> TracedConnector {
    let (proxy_address, proxy_stop, proxy) = runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, shutdown) = tokio::sync::oneshot::channel();
        let proxy = tokio::spawn(
            tonic::transport::Server::builder()
                .add_service(bot_api::bot_connector_server::BotConnectorServer::new(
                    RejectFirstCommand(bot_address),
                ))
                .serve_with_incoming_shutdown(TcpListenerStream::new(listener), async {
                    let _ = shutdown.await;
                }),
        );
        (address, stop, proxy)
    });
    let exporter = InMemorySpanExporter::default();
    let service = bot_quickybaby::SERVICE_NAME;
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .with_resource(
            opentelemetry_sdk::Resource::builder()
                .with_service_name(service)
                .build(),
        )
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer(service)));
    let connector = runtime.spawn(
        async move {
            let result = bot_quickybaby::Options::parse_from([
                "bot-quickybaby",
                "--name",
                "Traced QuickyBaby",
                "--endpoint",
                &format!("http://{proxy_address}"),
            ])
            .connect(resources, opentelemetry::global::meter(service))
            .await;
            drop(provider);
            result
        }
        .with_subscriber(subscriber),
    );
    TracedConnector {
        connector,
        exporter,
        proxy_stop,
        proxy,
    }
}

pub(super) fn verify_connector_traces(
    connector: &[SpanData],
    server: &[SpanData],
    get: &impl Fn(&SpanData, &str) -> Option<String>,
) {
    let child =
        |spans: &[SpanData], name: &str, parent: &SpanData, remote: bool, request: Option<&str>| {
            let result = spans
                .iter()
                .position(|span| {
                    span.name == name
                        && span.parent_span_id == parent.span_context.span_id()
                        && request
                            .is_none_or(|id| get(span, "input.request_id").as_deref() == Some(id))
                })
                .unwrap_or_else(|| panic!("missing {name} child of {}", parent.name));
            let span = &spans[result];
            assert_eq!(
                span.span_context.trace_id(),
                parent.span_context.trace_id(),
                "{name}"
            );
            assert_eq!(span.parent_span_is_remote, remote, "{name}");
            result
        };
    let register = connector
        .iter()
        .find(|span| span.name == "bot.register")
        .unwrap();
    assert_eq!(
        get(register, "output.outcome").as_deref(),
        Some("registered")
    );
    child(server, "battles.bot.register", register, true, None);

    for outcome in ["accepted", "rejected"] {
        let receive = connector
            .iter()
            .find(|span| {
                span.name == "bot.command.receive"
                    && get(span, "output.outcome").as_deref() == Some(outcome)
            })
            .unwrap();
        let trace_id = receive.span_context.trace_id();
        let decision = connector
            .iter()
            .find(|span| span.name == "bot.decide" && span.span_context.trace_id() == trace_id)
            .unwrap();
        let request = get(receive, "input.request_id").unwrap();
        let sent = &connector[child(
            connector,
            "bot.command.send",
            decision,
            false,
            Some(&request),
        )];
        let submit = &server[child(server, "battles.bot.submit", sent, true, Some(&request))];
        let parent = if outcome == "accepted" {
            &server[child(server, "battles.bot.command", submit, false, Some(&request))]
        } else {
            assert_eq!(
                get(submit, "output.outcome").as_deref(),
                Some("invalid_command")
            );
            assert!(matches!(
                submit.status,
                opentelemetry::trace::Status::Error { .. }
            ));
            submit
        };
        let delivered = &server[child(
            server,
            "battles.bot.delivery",
            parent,
            false,
            Some(&request),
        )];
        assert_eq!(
            get(delivered, "output.outcome").as_deref(),
            Some("delivered")
        );
        assert_eq!(
            get(delivered, "input.bot.event").as_deref(),
            Some("command_result")
        );
        assert_eq!(receive.parent_span_id, delivered.span_context.span_id());
        assert!(receive.parent_span_is_remote);
    }
}
