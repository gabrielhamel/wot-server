use std::collections::HashMap;

use anyhow::Result;
use glam::{Vec2, Vec3};
use tokio::{sync::mpsc, task::JoinSet};
use tokio_stream::{StreamExt, wrappers::ReceiverStream};
use tonic::Request;
use tracing::{Instrument, Span};
use wot_battles::contract::bots::BotMap;
use wot_bot_protocol::{
    ClientMessage, CommandResult, MAX_SEATS_PER_CONNECTOR, Register, Seat,
    bot_connector_client::BotConnectorClient, client_message, server_message::Message,
};
use wot_platform::observability::{set_remote_trace_parent, traceparent};
use wot_resources::ResourceBundle;

use crate::{
    application::{Bot, Command, Metrics},
    domain::{Geometry, Settings},
};

use super::wire;

type SeatKey = (u32, u32);
type MapKey = (i32, String);

pub(crate) async fn run(
    endpoint: String,
    name: String,
    resources: ResourceBundle,
    settings: Settings,
    metrics: Metrics,
) -> Result<()> {
    let (mut input, outbound) = register(endpoint, name, &metrics).await?;
    let mut seats = ActiveSeats {
        bots: HashMap::<SeatKey, Bot>::new(),
        metrics: &metrics,
    };
    let mut maps = HashMap::<MapKey, MapGeometry>::new();
    let mut loaders = JoinSet::new();
    loop {
        tokio::select! {
            message = input.message() => {
                let Some(message) = message? else { break };
                let Some(event) = message.message else { continue };
                let Some(seat) = message.seat else { continue };
                let key = (seat.battle_id, seat.bot_id);
                match event {
                    Message::BattleStarted(started) => {
                        if seats.bots.len() >= MAX_SEATS_PER_CONNECTOR && !seats.bots.contains_key(&key) {
                            tracing::error!(battle = seat.battle_id, bot = seat.bot_id, "Bot seat capacity reached");
                            continue;
                        }
                        let assignment = match wire::assignment(started) {
                            Ok(assignment) => assignment,
                            Err(_) => {
                                tracing::error!(battle = seat.battle_id, bot = seat.bot_id, "Invalid battle assignment");
                                continue;
                            }
                        };
                        if !maps.contains_key(&assignment.map) {
                            if maps.len() >= MAX_SEATS_PER_CONNECTOR {
                                tracing::error!(battle = seat.battle_id, bot = seat.bot_id, "Bot map capacity reached");
                                continue;
                            }
                            let (id, geometry) = assignment.map.clone();
                            let resources = resources.clone();
                            let span = tracing::info_span!("bot.load_map", ddd.bounded_context.name = "bot_controller", input.arena_type_id = id, output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty);
                            loaders.spawn_blocking(move || span.in_scope(|| {
                                let result = BotMap::load(&resources, &geometry, id);
                                span.record("output.outcome", if result.is_ok() { "loaded" } else { "failed" });
                                if result.is_err() {
                                    span.record("otel.status_code", "ERROR");
                                    tracing::error!("Could not load QuickyBaby map geometry");
                                }
                                ((id, geometry), result)
                            }));
                            maps.insert(assignment.map.clone(), MapGeometry::Loading);
                        }
                        if seats.bots.insert(key, Bot::new(assignment)).is_none() {
                            metrics.seat_changed(1);
                        }
                        tracing::info!(battle = seat.battle_id, bot = seat.bot_id, "Received battle assignment");
                    }
                    Message::StateChanged(update) => {
                        if let Some(bot) = seats.bots.get_mut(&key) && let Some(state) = update.state {
                            bot.assignment.state = state.into();
                        }
                    }
                    Message::Poses(poses) => {
                        if let Some(bot) = seats.bots.get_mut(&key)
                            && let Some(MapGeometry::Ready(map)) = maps.get(&bot.assignment.map)
                        {
                            bot.update(key, map.as_ref(), poses.into(), &settings, &metrics, |command| {
                                queue_command(command, &outbound, &metrics)
                            });
                        }
                    }
                    Message::BattleEnded(_) | Message::SeatClosed(_) => {
                        if seats.bots.remove(&key).is_some() {
                            metrics.seat_changed(-1);
                        }
                        maps.retain(|map, loaded| matches!(loaded, MapGeometry::Loading) || seats.bots.values().any(|bot| &bot.assignment.map == map));
                    }
                    Message::CommandResult(result) => {
                        record_response(seat, result, &metrics, seats.bots.get_mut(&key));
                    }
                    Message::Registered(_) | Message::Combat(_) => {}
                }
            }
            Some(loaded) = loaders.join_next() => {
                let (key, geometry) = loaded?;
                if seats.bots.values().any(|bot| bot.assignment.map == key) {
                    let geometry = match geometry {
                        Ok(map) => MapGeometry::Ready(Box::new(map)),
                        Err(_) => MapGeometry::Unavailable,
                    };
                    maps.insert(key, geometry);
                } else {
                    maps.remove(&key);
                }
            }
        }
    }
    Ok(())
}

impl Geometry for BotMap {
    fn path_clear(&self, start: Vec2, end: Vec2, max_grade: f32, half_width: f32) -> bool {
        self.path_clear(start, end, max_grade, half_width)
    }

    fn shot_clear(&self, start: Vec3, end: Vec3) -> bool {
        self.shot_clear(start, end)
    }
}

enum MapGeometry {
    Loading,
    Ready(Box<BotMap>),
    Unavailable,
}

struct ActiveSeats<'a> {
    bots: HashMap<SeatKey, Bot>,
    metrics: &'a Metrics,
}

impl Drop for ActiveSeats<'_> {
    fn drop(&mut self) {
        self.metrics.seat_changed(-(self.bots.len() as i64));
    }
}

struct QueuedMessage {
    message: ClientMessage,
    span: Span,
}

impl QueuedMessage {
    fn sent(self) -> ClientMessage {
        self.span.record("output.outcome", "sent");
        self.message
    }
}

async fn register(
    endpoint: String,
    name: String,
    metrics: &Metrics,
) -> Result<(
    tonic::Streaming<wot_bot_protocol::ServerMessage>,
    mpsc::Sender<QueuedMessage>,
)> {
    let span = tracing::info_span!(
        "bot.register",
        ddd.bounded_context.name = "bot_controller",
        otel.kind = "client",
        input.bot.display_name_bytes = name.len(),
        output.bot.connector_id = tracing::field::Empty,
        output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    );
    let result = async {
        let mut client = BotConnectorClient::connect(endpoint)
            .await?
            .max_decoding_message_size(256 * 1024);
        let (outbound, receiver) = mpsc::channel(128);
        outbound.try_send(QueuedMessage {
            message: ClientMessage {
                message: Some(client_message::Message::Register(Register {
                    display_name: name,
                })),
            },
            span: Span::none(),
        })?;
        let mut request = Request::new(ReceiverStream::new(receiver).map(QueuedMessage::sent));
        if let Some(parent) = traceparent(&span) {
            request
                .metadata_mut()
                .insert("traceparent", parent.parse()?);
        }
        let mut input = client.open(request).await?.into_inner();
        let reply = input.message().await?.and_then(|message| message.message);
        let Some(Message::Registered(registration)) = reply else {
            anyhow::bail!("Bot stream closed without a registration acknowledgement");
        };
        if registration.session_id.len() != 32
            || !registration
                .session_id
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            anyhow::bail!("Server returned an invalid connector ID");
        }
        span.record("output.bot.connector_id", registration.session_id.as_str());
        tracing::info!(connector = %registration.session_id, "Registered QuickyBaby");
        Ok((input, outbound))
    }
    .instrument(span.clone())
    .await;
    if result.is_ok() {
        span.record("output.outcome", "registered");
        metrics.registration("registered");
    } else {
        failed(&span, "failed");
        metrics.registration("failed");
    }
    result
}

fn queue_command(
    command: Command,
    outbound: &mpsc::Sender<QueuedMessage>,
    metrics: &Metrics,
) -> bool {
    let span = tracing::info_span!(
        "bot.command.send",
        ddd.bounded_context.name = "bot_controller",
        input.battle.id = command.battle,
        input.entity_id = command.bot,
        input.request_id = command.request,
        input.command.kind = command.action.name(),
        otel.kind = "producer",
        output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    );
    let mut command = wot_bot_protocol::Command::from(command);
    command.traceparent = traceparent(&span);
    match outbound.try_send(QueuedMessage {
        message: ClientMessage {
            message: Some(client_message::Message::Command(command)),
        },
        span: span.clone(),
    }) {
        Ok(()) => true,
        Err(error) => {
            let outcome = match error {
                mpsc::error::TrySendError::Full(_) => "queue_full",
                mpsc::error::TrySendError::Closed(_) => "queue_closed",
            };
            metrics.command(outcome);
            failed(&span, outcome);
            false
        }
    }
}

fn record_response(seat: Seat, result: CommandResult, metrics: &Metrics, bot: Option<&mut Bot>) {
    let span = tracing::info_span!(
        "bot.command.receive",
        ddd.bounded_context.name = "bot_controller",
        input.battle.id = seat.battle_id,
        input.entity_id = seat.bot_id,
        input.request_id = result.request_id,
        input.arena.tick = result.tick,
        otel.kind = "consumer",
        output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    );
    if let Some(parent) = result.traceparent.as_deref() {
        set_remote_trace_parent(&span, parent);
    }
    if result.tick.is_none()
        && let Some(bot) = bot
    {
        bot.retry_inputs();
    }
    match result.outcome.as_str() {
        "accepted" | "fired" => {
            span.record("output.outcome", result.outcome.as_str());
            metrics.command("accepted");
        }
        _ => {
            failed(&span, "rejected");
            metrics.command("rejected");
        }
    }
}

fn failed(span: &Span, outcome: &'static str) {
    span.record("output.outcome", outcome);
    span.record("otel.status_code", "ERROR");
    span.in_scope(|| tracing::error!(outcome, "Bot connector operation failed"));
}
