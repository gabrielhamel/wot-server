use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use tokio::{
    net::TcpListener,
    sync::{Semaphore, mpsc, watch},
    task::JoinSet,
    time::{Instant, timeout},
};
use tokio_stream::{
    Stream, StreamExt,
    wrappers::{ReceiverStream, TcpListenerStream},
};
use tonic::{Request, Response, Status, Streaming, transport::Server};
use tracing::{Instrument, Span};
use wot_bot_protocol::{
    ClientMessage, Command, CommandResult, Registered, Seat, SeatClosed, ServerMessage,
    bot_connector_server::{BotConnector, BotConnectorServer},
    client_message,
    server_message::Message,
};
use wot_platform::observability::{set_remote_trace_parent, traceparent};

use super::{Assignment, BotConnectors, MAX_CONNECTORS, Registration, wire};
use crate::{
    application::bots::BotEvent,
    infrastructure::{BotControlError, bots::BotCommands},
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(2);
const COMMANDS_PER_SECOND: u32 = 640;
const RESPONSE_CAPACITY: usize = 64;
type ResponseSender = mpsc::Sender<Result<QueuedResponse, Status>>;
type ResponseStream = std::pin::Pin<Box<dyn Stream<Item = Result<ServerMessage, Status>> + Send>>;

struct QueuedResponse {
    message: ServerMessage,
    delivery: Span,
}

impl QueuedResponse {
    fn delivered(mut self) -> ServerMessage {
        self.delivery.record("output.outcome", "delivered");
        match self.message.message.as_mut() {
            Some(Message::CommandResult(result)) => {
                result.traceparent = traceparent(&self.delivery)
            }
            Some(Message::SceneryChanged(update)) => {
                update.traceparent = traceparent(&self.delivery)
            }
            _ => {}
        }
        self.message
    }
}

pub(super) struct ConnectorService {
    registry: BotConnectors,
    connections: Arc<Semaphore>,
    shutdown: watch::Receiver<bool>,
}

impl ConnectorService {
    pub(super) async fn serve(
        registry: BotConnectors,
        listener: TcpListener,
        shutdown: watch::Receiver<bool>,
    ) -> Result<(), tonic::transport::Error> {
        let service = Self {
            registry,
            connections: Arc::new(Semaphore::new(MAX_CONNECTORS)),
            shutdown: shutdown.clone(),
        };
        let sockets = Arc::new(Semaphore::new(MAX_CONNECTORS * 2));
        let incoming = TcpListenerStream::new(listener).filter_map(move |socket| match socket {
            Ok(socket) => {
                let permit = sockets.clone().try_acquire_owned().ok()?;
                Some(Ok(super::socket::LimitedSocket::new(socket, permit)))
            }
            Err(error) => Some(Err(error)),
        });
        Server::builder()
            .max_concurrent_streams(1)
            .http2_keepalive_interval(Some(Duration::from_secs(15)))
            .http2_keepalive_timeout(Some(Duration::from_secs(5)))
            .add_service(
                BotConnectorServer::new(service)
                    .max_decoding_message_size(1024)
                    .max_encoding_message_size(256 * 1024),
            )
            .serve_with_incoming_shutdown(incoming, shutdown_signal(shutdown))
            .await
    }
}

async fn shutdown_signal(mut shutdown: watch::Receiver<bool>) {
    let _ = shutdown.wait_for(|stop| *stop).await;
}

#[tonic::async_trait]
impl BotConnector for ConnectorService {
    type OpenStream = ResponseStream;

    async fn open(
        &self,
        request: Request<Streaming<ClientMessage>>,
    ) -> Result<Response<Self::OpenStream>, Status> {
        let span = tracing::info_span!(
            "battles.bot.register",
            ddd.bounded_context.name = "battles",
            network.peer.port = request
                .remote_addr()
                .map(|address: SocketAddr| address.port()),
            input.bot.display_name_bytes = tracing::field::Empty,
            output.bot.connector_id = tracing::field::Empty,
            output.outcome = tracing::field::Empty,
            otel.status_code = tracing::field::Empty,
        );
        wot_platform::http::set_remote_trace_parent(
            &span,
            &request.metadata().clone().into_headers(),
        );
        let result = async {
            let permit = self.connections.clone().try_acquire_owned()
                .map_err(|_| Status::resource_exhausted("Connector limit reached"))?;
            let mut input = request.into_inner();
            let first = tokio::select! {
                result = timeout(HANDSHAKE_TIMEOUT, input.message()) => {
                    result.map_err(|_| Status::deadline_exceeded("Registration timed out"))??
                }
                () = shutdown_signal(self.shutdown.clone()) => return Err(Status::unavailable("Server is stopping")),
            };
            let Some(client_message::Message::Register(register)) = first.and_then(|request| request.message) else {
                return Err(Status::invalid_argument("Send Register first"));
            };
            let name = register.display_name.trim();
            Span::current().record("input.bot.display_name_bytes", name.len());
            if name.is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
                return Err(Status::invalid_argument("Display name must contain 1 to 64 UTF-8 bytes and no control characters"));
            }

            let (registration, assignments) = self.registry.register(name)
                .ok_or_else(|| Status::already_exists("A bot connector with this display name is already connected"))?;
            Span::current().record("output.bot.connector_id", registration.id.as_str());
            let (outbound, output) = mpsc::channel(RESPONSE_CAPACITY);
            let message = Message::Registered(Registered { session_id: registration.id.as_str().to_owned() });
            outbound.try_send(Ok(QueuedResponse {
                message: ServerMessage { seat: None, message: Some(message) },
                delivery: Span::none(),
            }))
                .map_err(|_| Status::internal("Could not acknowledge registration"))?;
            let shutdown = self.shutdown.clone();
            let delivered = Arc::new(AtomicU64::new(0));
            let progress = delivered.clone();
            let session_span = tracing::info_span!(
                "battles.bot.connect",
                ddd.bounded_context.name = "battles",
                input.bot.connector_id = registration.id.as_str(),
                output.outcome = tracing::field::Empty,
                otel.status_code = tracing::field::Empty,
            );
            tokio::spawn(async move {
                let _permit = permit;
                run(input, outbound, registration, assignments, shutdown, progress).await;
            }.instrument(session_span));
            let stream: ResponseStream = Box::pin(ReceiverStream::new(output)
                .map(move |queued| queued.map(|queued| {
                    delivered.fetch_add(1, Ordering::Relaxed);
                    queued.delivered()
                })));
            Ok(Response::new(stream))
        }.instrument(span.clone()).await;
        match &result {
            Ok(_) => {
                span.record("output.outcome", "registered");
            }
            Err(error) if error.code() == tonic::Code::AlreadyExists => {
                record_error(&span, "duplicate_name", error);
            }
            Err(error) => record_error(&span, "rejected", error),
        }
        result
    }
}

async fn run(
    mut input: Streaming<ClientMessage>,
    outbound: ResponseSender,
    registration: Registration,
    mut assignments: mpsc::Receiver<Assignment>,
    shutdown: watch::Receiver<bool>,
    delivered: Arc<AtomicU64>,
) {
    let mut seats = HashMap::new();
    let mut jobs = JoinSet::new();
    let mut window = Instant::now();
    let mut requests = 0;
    let result = loop {
        tokio::select! {
            () = shutdown_signal(shutdown.clone()) => break Ok("shutdown"),
            () = outbound.closed() => break Ok("disconnected"),
            assignment = assignments.recv() => {
                let Some(assignment) = assignment else { break Ok("unregistered") };
                let key = (assignment.battle, assignment.bot.0);
                seats.insert(key, assignment.session.commands());
                jobs.spawn(forward(assignment, outbound.clone(), delivered.clone()));
            }
            Some(completion) = jobs.join_next() => match completion {
                Ok((key, Ok(()))) => { seats.remove(&key); }
                Ok((_, Err(error))) => break Err(error),
                Err(_) => break Err(Status::internal("Bot seat delivery task failed")),
            },
            request = input.message() => {
                let request = match request {
                    Ok(Some(request)) => request,
                    Ok(None) => break Ok("disconnected"),
                    Err(error) => break Err(error),
                };
                if window.elapsed() >= Duration::from_secs(1) {
                    window = Instant::now();
                    requests = 0;
                }
                requests += 1;
                if requests > COMMANDS_PER_SECOND {
                    break Err(Status::resource_exhausted("Connector command rate exceeded"));
                }
                let Some(client_message::Message::Command(command)) = request.message else {
                    break Err(Status::invalid_argument("Expected a Command"));
                };
                if let Err(error) = submit(registration.id.as_str(), command, &seats, &outbound) {
                    break Err(error);
                }
            }
        }
    };
    drop(assignments);
    drop(registration);
    jobs.shutdown().await;
    let span = Span::current();
    match result {
        Ok(outcome) => {
            span.record("output.outcome", outcome);
        }
        Err(error) => {
            record_error(&span, "stream_closed", &error);
            let _ = outbound.try_send(Err(error));
        }
    }
}

fn submit(
    connector: &str,
    command: Command,
    seats: &HashMap<(u32, u32), BotCommands>,
    outbound: &ResponseSender,
) -> Result<(), Status> {
    let request_id = command.request_id;
    let span = tracing::info_span!(
        "battles.bot.submit",
        ddd.bounded_context.name = "battles",
        input.bot.connector_id = connector,
        input.battle.id = command.seat.map(|seat| seat.battle_id),
        input.entity_id = command.seat.map(|seat| seat.bot_id),
        input.request_id = request_id,
        output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    );
    if let Some(parent) = command.traceparent.as_deref() {
        set_remote_trace_parent(&span, parent);
    }
    span.in_scope(|| {
        let Some(seat) = command.seat else {
            let error = Status::invalid_argument("Command requires a seat");
            record_error(&span, "invalid_command", &error);
            return Err(error);
        };
        let outcome = match (
            seats.get(&(seat.battle_id, seat.bot_id)),
            wire::command(command),
        ) {
            (None, _) => "seat_unavailable",
            (_, None) => "invalid_command",
            (Some(commands), Some(command)) => match commands.try_command(command) {
                Ok(()) => {
                    span.record("output.outcome", "queued");
                    return Ok(());
                }
                Err(BotControlError::Full) => "busy",
                Err(_) => "seat_closed",
            },
        };
        span.record("output.outcome", outcome);
        if outcome == "invalid_command" {
            span.record("otel.status_code", "ERROR");
            tracing::error!("Invalid bot command");
        }
        let message = Message::CommandResult(CommandResult {
            request_id,
            tick: None,
            outcome: outcome.into(),
            traceparent: None,
        });
        let delivery = tracing::info_span!(
            "battles.bot.delivery",
            ddd.bounded_context.name = "battles",
            input.battle.id = seat.battle_id,
            input.entity_id = seat.bot_id,
            input.bot.event = "command_result",
            input.request_id = request_id,
            output.outcome = tracing::field::Empty,
            otel.status_code = tracing::field::Empty,
        );
        let result = outbound
            .try_send(Ok(QueuedResponse {
                message: ServerMessage {
                    seat: Some(seat),
                    message: Some(message),
                },
                delivery: delivery.clone(),
            }))
            .map_err(|_| Status::resource_exhausted("Connector stopped reading command results"));
        if let Err(error) = &result {
            record_error(&delivery, "delivery_failed", error);
        }
        result
    })
}

async fn forward(
    mut assignment: Assignment,
    outbound: ResponseSender,
    delivered: Arc<AtomicU64>,
) -> ((u32, u32), Result<(), Status>) {
    let battle_id = assignment.battle;
    let bot_id = assignment.bot.0;
    let seat = Seat { battle_id, bot_id };
    let span = tracing::info_span!(parent: &assignment.parent, "battles.bot.notify",
        ddd.bounded_context.name = "battles", input.battle.id = battle_id, input.entity_id = bot_id,
        output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    );
    let result = async {
        let mut ended = false;
        let mut slow_since: Option<(u64, Instant)> = None;
        while let Some((event, delivery)) = assignment.session.recv_traced().await {
            let pose = matches!(event, BotEvent::Poses(_));
            let started = matches!(event, BotEvent::Snapshot(_));
            ended = matches!(event, BotEvent::BattleEnded { .. });
            if pose && outbound.capacity() <= RESPONSE_CAPACITY / 2 {
                delivery.record("output.outcome", "coalesced");
                delivery.record("output.coalesced", true);
                let progress = delivered.load(Ordering::Relaxed);
                match slow_since {
                    Some((previous, since)) if previous == progress => {
                        if since.elapsed() > DELIVERY_TIMEOUT {
                            return Err(Status::resource_exhausted(
                                "Connector stopped reading poses",
                            ));
                        }
                    }
                    _ => slow_since = Some((progress, Instant::now())),
                }
                continue;
            }
            slow_since = None;
            let response = QueuedResponse {
                message: ServerMessage {
                    seat: Some(seat),
                    message: Some(wire::event(event)),
                },
                delivery,
            };
            if pose {
                if let Err(error) = outbound.try_send(Ok(response))
                    && let Ok(dropped) = error.into_inner()
                {
                    dropped.delivery.record("output.outcome", "coalesced");
                    dropped.delivery.record("output.coalesced", true);
                }
            } else {
                send(&outbound, response).await?;
                if started {
                    span.record("output.outcome", "start_queued");
                }
            }
            if ended {
                break;
            }
        }
        if !ended {
            send(
                &outbound,
                QueuedResponse {
                    message: ServerMessage {
                        seat: Some(seat),
                        message: Some(Message::SeatClosed(SeatClosed {
                            outcome: "seat_closed".into(),
                        })),
                    },
                    delivery: Span::none(),
                },
            )
            .await?;
        }
        Ok(())
    }
    .await;
    if let Err(error) = &result {
        record_error(&span, "delivery_failed", error);
    }
    ((battle_id, bot_id), result)
}

async fn send(outbound: &ResponseSender, response: QueuedResponse) -> Result<(), Status> {
    let delivery = response.delivery.clone();
    let result = match timeout(DELIVERY_TIMEOUT, outbound.send(Ok(response))).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(Status::cancelled("Connector disconnected")),
        Err(_) => Err(Status::resource_exhausted(
            "Connector stopped reading battle events",
        )),
    };
    if let Err(error) = &result {
        record_error(&delivery, "delivery_failed", error);
    }
    result
}

fn record_error(span: &Span, outcome: &'static str, error: &Status) {
    span.record("output.outcome", outcome);
    span.record("otel.status_code", "ERROR");
    span.in_scope(|| tracing::error!(code = ?error.code(), "Bot connector operation failed"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentelemetry::trace::{SpanId, Status as TraceStatus, TracerProvider};
    use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
    use tracing_subscriber::prelude::*;
    use wot_bot_protocol::{Register, bot_connector_client::BotConnectorClient};

    #[tokio::test]
    async fn duplicate_connector_name_is_rejected_until_disconnect() {
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("bot-register")));
        let _untraced = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
        let _subscriber = tracing::subscriber::set_default(subscriber);

        timeout(Duration::from_secs(10), async {
            let registry = BotConnectors::default();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            let (stop, shutdown) = watch::channel(false);
            let server = tokio::spawn(registry.clone().serve(listener, shutdown));
            let mut first = BotConnectorClient::connect(endpoint.clone()).await.unwrap();
            let (first_input, request) = registration("Controller").await;
            let mut first_events = first.open(request).await.unwrap().into_inner();
            let first_id = session_id(&mut first_events).await;

            let mut second = BotConnectorClient::connect(endpoint).await.unwrap();
            let (second_input, request) = registration("  Controller  ").await;
            let error = second.open(request).await.unwrap_err();
            assert_eq!(error.code(), tonic::Code::AlreadyExists);
            assert_eq!(
                error.message(),
                "A bot connector with this display name is already connected"
            );
            drop(second_input);
            let choices = registry.choices();
            assert_eq!(choices.len(), 1);
            assert_eq!(choices[0].id.as_str(), first_id);

            drop(first_input);
            drop(first_events);
            while !registry.choices().is_empty() {
                tokio::task::yield_now().await;
            }
            let (reconnected_input, request) = registration("Controller").await;
            let mut reconnected_events = second.open(request).await.unwrap().into_inner();
            assert_ne!(session_id(&mut reconnected_events).await, first_id);
            drop(reconnected_input);
            drop(reconnected_events);
            stop.send(true).unwrap();
            server.await.unwrap().unwrap();
        })
        .await
        .unwrap();

        let spans = exporter.get_finished_spans().unwrap();
        let attempts: Vec<_> = spans
            .iter()
            .filter(|span| span.name == "battles.bot.register")
            .collect();
        assert_eq!(attempts.len(), 3);
        for span in attempts {
            let attribute = |key| {
                span.attributes
                    .iter()
                    .find(|attribute| attribute.key.as_str() == key)
                    .map(|attribute| attribute.value.to_string())
            };
            assert_eq!(
                span.parent_span_id,
                SpanId::from_hex("1234567890abcdef").unwrap()
            );
            assert_eq!(
                attribute("ddd.bounded_context.name").as_deref(),
                Some("battles")
            );
            assert_eq!(
                attribute("input.bot.display_name_bytes").as_deref(),
                Some("10")
            );
            if matches!(span.status, TraceStatus::Error { .. }) {
                assert_eq!(
                    attribute("output.outcome").as_deref(),
                    Some("duplicate_name")
                );
                assert!(attribute("output.bot.connector_id").is_none());
                assert!(!span.events.events.is_empty());
            } else {
                assert_eq!(attribute("output.outcome").as_deref(), Some("registered"));
                assert!(attribute("output.bot.connector_id").is_some());
            }
        }
    }

    async fn registration(
        name: &str,
    ) -> (
        mpsc::Sender<ClientMessage>,
        Request<ReceiverStream<ClientMessage>>,
    ) {
        let (sender, receiver) = mpsc::channel(1);
        sender
            .send(ClientMessage {
                message: Some(client_message::Message::Register(Register {
                    display_name: name.into(),
                })),
            })
            .await
            .unwrap();
        let mut request = Request::new(ReceiverStream::new(receiver));
        request.metadata_mut().insert(
            "traceparent",
            "00-abcdef0123456789abcdef0123456789-1234567890abcdef-01"
                .parse()
                .unwrap(),
        );
        (sender, request)
    }

    async fn session_id(events: &mut Streaming<ServerMessage>) -> String {
        let Some(Message::Registered(registered)) =
            events.message().await.unwrap().unwrap().message
        else {
            panic!("expected registration");
        };
        registered.session_id
    }
}
