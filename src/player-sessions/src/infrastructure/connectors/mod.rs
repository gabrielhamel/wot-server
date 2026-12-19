//! Management stream for reservations. Gameplay never travels on this connection.
mod socket;

use crate::application::connectors::{BotConnectors, Instruction, MAX_CONNECTORS, Registration};
use anyhow::{Context, Result, ensure};
use std::{sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, mpsc, watch},
    time::{Instant, timeout},
};
use tokio_stream::{
    StreamExt,
    wrappers::{ReceiverStream, TcpListenerStream},
};
use tonic::{
    Request, Response, Status, Streaming,
    transport::{Certificate, Identity, Server, ServerTlsConfig},
};
use tracing::{Instrument, Span};
use wot_bot_protocol::{
    Cancel, ClientMessage, Connect, MAX_SEATS_PER_CONNECTOR, Registered, ServerMessage,
    bot_connector_server::{BotConnector, BotConnectorServer},
    client_message,
    server_message::Message,
};
use wot_platform::observability::traceparent;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(2);

struct Service {
    registry: BotConnectors,
    connections: Arc<Semaphore>,
    shutdown: watch::Receiver<bool>,
}

impl BotConnectors {
    pub async fn serve(self, listener: TcpListener, shutdown: watch::Receiver<bool>) -> Result<()> {
        let mut server = Server::builder();
        match ["WOT_BOT_TLS_CA", "WOT_BOT_TLS_CERT", "WOT_BOT_TLS_KEY"].map(std::env::var_os) {
            [Some(ca), Some(cert), Some(key)] => {
                let _ = rustls::crypto::ring::default_provider().install_default();
                let tls = ServerTlsConfig::new()
                    .identity(Identity::from_pem(
                        std::fs::read(cert).context("Read connector server certificate")?,
                        std::fs::read(key).context("Read connector server key")?,
                    ))
                    .client_ca_root(Certificate::from_pem(
                        std::fs::read(ca).context("Read connector client CA")?,
                    ))
                    .timeout(HANDSHAKE_TIMEOUT);
                server = server.tls_config(tls)?;
            }
            [None, None, None] => ensure!(
                listener.local_addr()?.ip().is_loopback(),
                "Remote bot connectors require mutual TLS. Set WOT_BOT_TLS_CA, WOT_BOT_TLS_CERT and WOT_BOT_TLS_KEY or bind --bot-bind to loopback"
            ),
            _ => anyhow::bail!(
                "Set all three of WOT_BOT_TLS_CA, WOT_BOT_TLS_CERT and WOT_BOT_TLS_KEY"
            ),
        }
        let service = Service {
            registry: self,
            connections: Arc::new(Semaphore::new(MAX_CONNECTORS)),
            shutdown: shutdown.clone(),
        };
        let sockets = Arc::new(Semaphore::new(MAX_CONNECTORS * 2));
        let incoming = TcpListenerStream::new(listener).filter_map(move |socket| {
            let permit = sockets.clone().try_acquire_owned().ok()?;
            Some(socket.map(|socket| socket::LimitedSocket::new(socket, permit)))
        });
        server
            .max_concurrent_streams(1)
            .http2_keepalive_interval(Some(Duration::from_secs(15)))
            .add_service(
                BotConnectorServer::new(service)
                    .max_decoding_message_size(1024)
                    .max_encoding_message_size(8192),
            )
            .serve_with_incoming_shutdown(incoming, shutdown_signal(shutdown))
            .await?;
        Ok(())
    }
}

async fn shutdown_signal(mut shutdown: watch::Receiver<bool>) {
    let _ = shutdown.wait_for(|stop| *stop).await;
}

fn envelope(message: Message) -> ServerMessage {
    ServerMessage {
        message: Some(message),
    }
}

type Output = mpsc::Sender<Result<ServerMessage, Status>>;
#[tonic::async_trait]
impl BotConnector for Service {
    type OpenStream = ReceiverStream<Result<ServerMessage, Status>>;

    async fn open(
        &self,
        request: Request<Streaming<ClientMessage>>,
    ) -> Result<Response<Self::OpenStream>, Status> {
        let span = tracing::info_span!(
            "player_sessions.bot.register",
            ddd.bounded_context.name = "player_sessions",
            network.peer.port = request.remote_addr().map(|addr| addr.port()),
            input.bot.display_name_bytes = tracing::field::Empty,
            output.bot.connector_id = tracing::field::Empty,
            output.outcome = tracing::field::Empty,
            otel.status_code = tracing::field::Empty,
        );
        wot_platform::http::set_remote_trace_parent(
            &span,
            &request.metadata().clone().into_headers(),
        );
        let result = self.register(request).instrument(span.clone()).await;
        match &result {
            Ok(_) => {
                span.record("output.outcome", "registered");
            }
            Err(status) if status.code() == tonic::Code::AlreadyExists => {
                span.record("output.outcome", "duplicate_name");
            }
            Err(status) => record_error(&span, "rejected", status),
        }
        result
    }
}

impl Service {
    async fn register(
        &self,
        request: Request<Streaming<ClientMessage>>,
    ) -> Result<Response<ReceiverStream<Result<ServerMessage, Status>>>, Status> {
        let permit = self
            .connections
            .clone()
            .try_acquire_owned()
            .map_err(|_| Status::resource_exhausted("Connector limit reached"))?;
        let endpoint = request
            .remote_addr()
            .ok_or_else(|| Status::unavailable("Missing peer address"))?;
        let mut input = request.into_inner();
        let first = tokio::select! {
            result = timeout(HANDSHAKE_TIMEOUT,input.message()) => result.map_err(|_|Status::deadline_exceeded("Registration timed out"))??,
            () = shutdown_signal(self.shutdown.clone()) => return Err(Status::unavailable("Server is stopping")),
        };
        let Some(client_message::Message::Register(register)) = first.and_then(|m| m.message)
        else {
            return Err(Status::invalid_argument("Send Register first"));
        };
        let name = register.display_name.trim();
        Span::current().record("input.bot.display_name_bytes", name.len());
        if name.is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
            return Err(Status::invalid_argument(
                "Display name must contain 1 to 64 UTF-8 bytes and no control characters",
            ));
        }
        let (sender, instructions) = mpsc::channel(2 * MAX_SEATS_PER_CONNECTOR);
        let registration = self
            .registry
            .register(name, endpoint, sender)
            .ok_or_else(|| {
                Status::already_exists(
                    "A bot connector with this display name is already connected",
                )
            })?;
        Span::current().record("output.bot.connector_id", registration.id.as_str());
        let (outbound, output) = mpsc::channel(MAX_SEATS_PER_CONNECTOR);
        outbound
            .try_send(Ok(envelope(Message::Registered(Registered {
                session_id: registration.id.as_str().to_owned(),
            }))))
            .map_err(|_| Status::internal("Could not acknowledge registration"))?;
        let shutdown = self.shutdown.clone();
        let connection = tracing::info_span!(
            "player_sessions.bot.connect",
            ddd.bounded_context.name = "player_sessions",
            input.bot.connector_id = registration.id.as_str(),
            output.outcome = tracing::field::Empty,
            otel.status_code = tracing::field::Empty
        );
        tokio::spawn(
            async move {
                let _permit = permit;
                match run(input, &outbound, registration, instructions, shutdown).await {
                    Ok(()) => {
                        Span::current().record("output.outcome", "disconnected");
                    }
                    Err(status) => {
                        record_error(&Span::current(), "stream_failed", &status);
                        let _ = outbound.try_send(Err(status));
                    }
                }
            }
            .instrument(connection),
        );
        Ok(Response::new(ReceiverStream::new(output)))
    }
}

async fn deliver(instruction: Instruction, outbound: &Output) -> Result<(), Status> {
    let (message, parent) = match instruction {
        Instruction::Connect {
            id,
            address,
            username,
            password,
            key,
            parent,
        } => {
            let traceparent = traceparent(&parent);
            let request = Connect {
                assignment_id: id,
                login_address: address.to_string(),
                username,
                password,
                public_key_der: key,
                traceparent,
            };
            (Message::Connect(request), parent)
        }
        Instruction::Cancel(assignment_id) => {
            (Message::Cancel(Cancel { assignment_id }), Span::current())
        }
    };
    timeout(DELIVERY_TIMEOUT, outbound.send(Ok(envelope(message))))
        .instrument(parent)
        .await
        .map_err(|_| Status::deadline_exceeded("Connector stopped reading"))?
        .map_err(|_| Status::cancelled("Connector unavailable"))
}

async fn run(
    mut input: Streaming<ClientMessage>,
    outbound: &Output,
    registration: Registration,
    mut instructions: mpsc::Receiver<Instruction>,
    shutdown: watch::Receiver<bool>,
) -> Result<(), Status> {
    let mut window = Instant::now();
    let mut failures = 0;
    loop {
        tokio::select! {
            () = shutdown_signal(shutdown.clone()) => return Ok(()),
            () = outbound.closed() => return Ok(()),
            next = instructions.recv() => {
                let Some(next) = next else { return Ok(()) };
                deliver(next, outbound).await?;
            }
            request = input.message() => {
                let Some(request) = request? else { return Ok(()) };
                if window.elapsed() >= Duration::from_secs(1) {
                    window = Instant::now();
                    failures = 0;
                }
                failures += 1;
                if failures > MAX_SEATS_PER_CONNECTOR {
                    return Err(Status::resource_exhausted("Failure report limit exceeded"));
                }
                let Some(client_message::Message::ConnectFailed(failure)) = request.message else {
                    return Err(Status::invalid_argument("Expected a ConnectFailed"));
                };
                registration.fail(&failure.assignment_id);
            }
        }
    }
}

fn record_error(span: &Span, outcome: &'static str, error: &Status) {
    span.record("output.outcome", outcome);
    span.record("otel.status_code", "ERROR");
    span.in_scope(|| tracing::error!(code = ?error.code(), "Bot connector operation failed"));
}
