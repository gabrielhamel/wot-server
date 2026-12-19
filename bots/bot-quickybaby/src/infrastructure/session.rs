use std::collections::HashMap;

use anyhow::Result;
use tokio::{
    sync::{mpsc, watch},
    task::{Id, JoinSet},
};
use tokio_stream::{StreamExt, StreamMap, wrappers::ReceiverStream};
use tracing::{Instrument, Span, field::Empty};
use tracing_opentelemetry::OpenTelemetrySpanExt;
use wot_bot_protocol::{
    ClientMessage, Connect, ConnectFailed, MAX_SEATS_PER_CONNECTOR, client_message,
    server_message::Message,
};
use wot_client::{Client, Event, Seat};
use wot_resources::ResourceBundle;
use wot_telemetry::set_remote_trace_parent;

use crate::{application::Metrics, domain::Settings};

use super::{
    arena::{Arena, Commands},
    management::{self, Connection, failed},
};

#[cfg(test)]
mod tests;

struct Participant {
    assignment_id: String,
    cancel: watch::Sender<bool>,
    commands: Commands,
    seat: Option<Seat>,
    span: Span,
}

#[derive(Default)]
struct Sessions {
    clients: JoinSet<Result<()>>,
    participants: HashMap<Id, Participant>,
    observations: StreamMap<Id, ReceiverStream<Event>>,
}

impl Sessions {
    fn connect(
        &mut self,
        client: &Client,
        request: Connect,
        outbound: &mpsc::Sender<ClientMessage>,
    ) {
        let span = tracing::info_span!(
            "bot.connect",
            ddd.bounded_context.name = "bot_controller",
            input.active_sessions = self.clients.len(),
            input.encrypted_login = !request.public_key_der.is_empty(),
            otel.kind = "consumer",
            output.outcome = Empty,
            otel.status_code = Empty,
        );
        if let Some(parent) = request.traceparent.as_deref() {
            set_remote_trace_parent(&span, parent);
        }
        let assignment_id = request.assignment_id.clone();
        if self
            .participants
            .values()
            .any(|session| session.assignment_id == assignment_id)
        {
            span.record("output.outcome", "duplicate");
            return;
        }
        if self.clients.len() >= MAX_SEATS_PER_CONNECTOR {
            failed(&span, "capacity");
            report_failure(outbound, assignment_id);
            return;
        }
        let Ok(login) = management::login(request) else {
            failed(&span, "invalid_assignment");
            report_failure(outbound, assignment_id);
            return;
        };
        let (cancel, cancelled) = watch::channel(false);
        let (commands, actions) = mpsc::channel(16);
        let (observations, events) = mpsc::channel(256);
        let client = client.clone();
        let participant = tracing::debug_span!(
            "bot.participant",
            ddd.bounded_context.name = "bot_controller",
            input.encrypted_login = login.public_key.is_some(),
            output.outcome = Empty,
            otel.status_code = Empty,
        );
        let _ = participant.set_parent(span.context());
        let task = self.clients.spawn(
            async move {
                let result = client.run(login, cancelled, observations, actions).await;
                if result.is_ok() {
                    Span::current().record("output.outcome", "closed");
                } else {
                    failed(&Span::current(), "failed");
                }
                result
            }
            .instrument(participant.clone()),
        );
        self.observations
            .insert(task.id(), ReceiverStream::new(events));
        self.participants.insert(
            task.id(),
            Participant {
                assignment_id,
                cancel,
                commands,
                seat: None,
                span: participant,
            },
        );
        span.record("output.outcome", "started");
    }

    fn cancel(&self, assignment_id: &str) {
        if let Some(session) = self
            .participants
            .values()
            .find(|session| session.assignment_id == assignment_id && session.seat.is_none())
        {
            let _ = session.cancel.send(true);
        }
    }

    async fn observe(&mut self, arena: &mut Arena<'_>, id: Id, event: Event) {
        let Some(session) = self.participants.get_mut(&id) else {
            return;
        };
        if *session.cancel.borrow() {
            return;
        }
        let starting = matches!(event.message, wot_client::Message::BattleStarted(_));
        match (session.seat, starting) {
            (None, true) if !arena.contains(event.seat) => session.seat = Some(event.seat),
            (Some(seat), false) if seat == event.seat => {}
            _ => {
                tracing::error!("Native session returned a conflicting arena identity");
                let _ = session.cancel.send(true);
                return;
            }
        }
        arena
            .observe(event, &session.commands)
            .instrument(session.span.clone())
            .await;
    }

    fn remove(&mut self, arena: &mut Arena<'_>, id: Id, outbound: &mpsc::Sender<ClientMessage>) {
        self.observations.remove(&id);
        if let Some(session) = self.participants.remove(&id) {
            if let Some(seat) = session.seat {
                arena.remove(seat);
            } else if !*session.cancel.borrow() {
                report_failure(outbound, session.assignment_id);
            }
        }
    }
}

fn report_failure(outbound: &mpsc::Sender<ClientMessage>, assignment_id: String) {
    if outbound
        .try_send(ClientMessage {
            message: Some(client_message::Message::ConnectFailed(ConnectFailed {
                assignment_id,
            })),
        })
        .is_err()
    {
        tracing::error!("Connector could not report a failed assignment");
    }
}

pub(crate) async fn run(
    endpoint: String,
    name: String,
    resources: ResourceBundle,
    settings: Settings,
    metrics: Metrics,
) -> Result<()> {
    let files = resources.clone();
    let client = tokio::task::spawn_blocking(move || Client::load(&files)).await??;
    let mut arena = Arena::load(resources, settings, &metrics).await?;
    let (mut input, outbound) = management::register(endpoint, name, &metrics).await?;
    metrics.connection(1, "registered");
    let mut connection = Some(Connection {
        metrics: &metrics,
        reason: "shutdown",
    });
    let mut sessions = Sessions::default();
    let mut result = Ok(());
    while connection.is_some() || !sessions.clients.is_empty() {
        tokio::select! {
            message = input.message(), if connection.is_some() => {
                match message {
                    Ok(Some(message)) => match message.message {
                        Some(Message::Connect(connect)) => sessions.connect(&client, connect, &outbound),
                        Some(Message::Cancel(cancel)) => sessions.cancel(&cancel.assignment_id),
                        Some(Message::Registered(_)) | None => {}
                    },
                    closed => {
                        if let Some(mut control) = connection.take() {
                            control.reason = if let Err(error) = closed {
                                let reason = management::grpc_reason(error.code());
                                result = Err(error.into());
                                reason
                            } else {
                                "stream_eof"
                            };
                        }
                    }
                }
            }
            Some((id, event)) = sessions.observations.next(), if !sessions.observations.is_empty() => {
                sessions.observe(&mut arena, id, event).await;
            }
            Some(ended) = sessions.clients.join_next_with_id() => {
                let id = match ended {
                    Ok((id, _)) => id,
                    Err(error) => {
                        tracing::error!("Native participant task failed");
                        error.id()
                    }
                };
                sessions.remove(&mut arena, id, &outbound);
            }
        }
    }
    result
}
