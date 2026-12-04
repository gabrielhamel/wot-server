use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use anyhow::Result;
use glam::{Vec2, Vec3};
use tokio::{
    sync::mpsc,
    task::JoinSet,
    time::{Instant, MissedTickBehavior},
};
use tokio_stream::{StreamExt, wrappers::ReceiverStream};
use tonic::Request;
use tracing::{Instrument, Span};
use tracing_opentelemetry::OpenTelemetrySpanExt;
use wot_bot_protocol::{
    ClientMessage, CommandResult, MAX_SEATS_PER_CONNECTOR, Register, Seat,
    bot_connector_client::BotConnectorClient, client_message, server_message::Message,
};
use wot_resources::ResourceBundle;
use wot_resources::maps::{
    MapGeometry, ShotPath,
    collision::{Fragment, Object},
};
use wot_telemetry::{set_remote_trace_parent, traceparent};

use crate::{
    application::{Bot, Command, Metrics, team_view},
    domain::{Geometry, Poses, Settings},
};

use super::{ammunition::EquippedVehicle, pending::PendingCommands, wire};

type SeatKey = (u32, u32);

pub(crate) async fn run(
    endpoint: String,
    name: String,
    resources: ResourceBundle,
    settings: Settings,
    metrics: Metrics,
) -> Result<()> {
    let files = resources.clone();
    let arena_layouts: HashMap<_, _> =
        tokio::task::spawn_blocking(move || files.arena_definitions())
            .await??
            .into_iter()
            .filter_map(|arena| Some((arena.id, arena.layout?)))
            .collect();
    let files = resources.clone();
    let stock_models =
        tokio::task::spawn_blocking(move || wot_resources::catalog::CombatModels::load(&files))
            .await?
            .map(std::sync::Arc::new)
            .map_err(|error| {
                tracing::warn!(%error, "Stock combat models unavailable");
            })
            .ok();
    let mut visible_models = super::armor::VisibleModels::default();
    let (mut input, outbound) = register(endpoint, name, &metrics).await?;
    metrics.connection(1, "registered");
    let mut connection = Connection {
        metrics: &metrics,
        reason: "shutdown",
    };
    let mut pending = PendingCommands::new(&metrics);
    let mut expiry = tokio::time::interval(Duration::from_millis(100));
    expiry.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut seats = ActiveSeats {
        bots: HashMap::<SeatKey, Bot>::new(),
        metrics: &metrics,
    };
    let mut maps = HashMap::<i32, LoadedMap>::new();
    let mut loadouts = HashMap::new();
    let mut scenery = HashMap::<SeatKey, HashSet<(u32, u32)>>::new();
    let mut loaders = JoinSet::new();
    loop {
        tokio::select! {
            message = input.message() => {
                let message = match message {
                    Ok(Some(message)) => message,
                    Ok(None) => {
                        connection.reason = "stream_eof";
                        break;
                    }
                    Err(error) => {
                        connection.reason = grpc_reason(error.code());
                        return Err(error.into());
                    }
                };
                let Some(event) = message.message else { continue };
                let Some(seat) = message.seat else { continue };
                let key = (seat.battle_id, seat.bot_id);
                match event {
                    Message::BattleStarted(mut started) => {
                        if seats.bots.len() >= MAX_SEATS_PER_CONNECTOR && !seats.bots.contains_key(&key) {
                            tracing::error!(battle = seat.battle_id, bot = seat.bot_id, "Bot seat capacity reached");
                            continue;
                        }
                        let destroyed = std::mem::take(&mut started.destroyed_fragments);
                        let initial_poses = started.poses.take();
                        let equipped = started.loadout.as_ref().and_then(EquippedVehicle::from_loadout);
                        let id = started.map_id;
                        let Some(layout) = arena_layouts.get(&id) else {
                            tracing::error!(battle = seat.battle_id, bot = seat.bot_id, input.arena_type_id = id, "Bot arena layout unavailable in client resources");
                            continue;
                        };
                        let mut assignment = match wire::assignment(started, layout) {
                            Ok(assignment) => assignment,
                            Err(_) => {
                                tracing::error!(battle = seat.battle_id, bot = seat.bot_id, "Invalid battle assignment");
                                continue;
                            }
                        };
                        let (Some(equipped), Some(models)) = (equipped, stock_models.as_ref()) else {
                            tracing::warn!(battle = key.0, bot = key.1, "Bot equipment unavailable in client resources");
                            continue;
                        };
                        if !loadouts.contains_key(&equipped) {
                            if loadouts.len() >= MAX_SEATS_PER_CONNECTOR {
                                loadouts.clear();
                            }
                            let files = resources.clone();
                            let models = models.clone();
                            let span = tracing::debug_span!("bot.load_ammunition",
                                ddd.bounded_context.name = "bot_controller",
                                input.battle.id = key.0, input.entity_id = key.1,
                                output.shells.count = tracing::field::Empty, output.gun_geometry = tracing::field::Empty,
                                output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty);
                            let worker = span.clone();
                            let stock = tokio::task::spawn_blocking(move || worker.in_scope(|| {
                                equipped.read(&files, &models)
                                    .inspect_err(|error| tracing::warn!(%error, "Could not resolve equipped vehicle"))
                                    .ok()
                            })).await.unwrap_or_else(|error| {
                                tracing::error!(parent: &span, %error, "Ammunition catalog loader failed");
                                None
                            });
                            let stocked = assignment.state.own.as_ref().map_or(&[][..], |own| own.available_shells.as_slice());
                            span.record("output.shells.count", stock.as_ref().map_or(0, |catalog| catalog.stocked_count(stocked)));
                            span.record("output.gun_geometry", stock.as_ref().is_some_and(|catalog| catalog.gun_pivot.is_some() && catalog.shot_position.is_some()));
                            span.record("output.outcome", if stock.is_some() { "loaded" } else { "unavailable" });
                            if stock.is_none() {
                                span.record("otel.status_code", "ERROR");
                            }
                            loadouts.insert(equipped, stock);
                        }
                        let Some(Some(stock)) = loadouts.get(&equipped) else {
                            tracing::warn!(battle = key.0, bot = key.1, "Bot vehicle configuration unavailable in client resources");
                            continue;
                        };
                        assignment.loadout = stock.clone();
                        if !maps.contains_key(&id) {
                            if maps.len() >= MAX_SEATS_PER_CONNECTOR {
                                tracing::error!(battle = seat.battle_id, bot = seat.bot_id, "Bot map capacity reached");
                                continue;
                            }
                            let geometry = layout.geometry.clone();
                            let resources = resources.clone();
                            let span = tracing::info_span!("bot.load_map", ddd.bounded_context.name = "bot_controller", input.arena_type_id = id, output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty);
                            loaders.spawn_blocking(move || span.in_scope(|| {
                                let result = MapGeometry::load(&resources, &geometry, id);
                                span.record("output.outcome", if result.is_ok() { "loaded" } else { "failed" });
                                if result.is_err() {
                                    span.record("otel.status_code", "ERROR");
                                    tracing::error!("Could not load QuickyBaby map geometry");
                                }
                                (id, result)
                            }));
                            maps.insert(id, LoadedMap::Loading);
                        }
                        scenery.insert(key, destroyed.into_iter().map(|part| (part.native, part.part)).collect());
                        let mut bot = Bot::new(assignment);
                        if let Some(frame) = initial_poses {
                            bot.observe_hull(key.1, &mut Poses::from(frame));
                        }
                        if seats.bots.insert(key, bot).is_none() {
                            metrics.seat_changed(1);
                        }
                        tracing::info!(battle = seat.battle_id, bot = seat.bot_id, "Received battle assignment");
                    }
                    Message::StateChanged(update) => {
                        if let Some(bot) = seats.bots.get_mut(&key) && let Some(state) = update.state {
                            bot.assignment.state = state.into();
                        }
                    }
                    Message::SceneryChanged(update) => {
                        if let Some(parts) = scenery.get_mut(&key) {
                            apply_scenery(seat, update, parts);
                        }
                    }
                    Message::Poses(poses) => {
                        let mut poses = Poses::from(poses);
                        poses.teammates = team_view(&seats.bots, key, poses.tick);
                        if let Some(bot) = seats.bots.get_mut(&key)
                            && let Some(LoadedMap::Ready(map)) = maps.get(&bot.assignment.map_id)
                        {
                            let Some(parts) = scenery.get(&key) else { continue };
                            let geometry = BattleGeometry { map: map.as_ref(), scenery: parts };
                            visible_models.attach(&resources, stock_models.as_ref(), &bot.assignment.state, &mut poses.visible);
                            bot.update(key, &geometry, poses, &settings, &metrics, |command| {
                                queue_command(command, &outbound, &metrics, &mut pending)
                            });
                        }
                    }
                    Message::BattleEnded(_) | Message::SeatClosed(_) => {
                        pending.close_seat(key);
                        if seats.bots.remove(&key).is_some() {
                            metrics.seat_changed(-1);
                        }
                        scenery.remove(&key);
                        maps.retain(|id, loaded| matches!(loaded, LoadedMap::Loading) || seats.bots.values().any(|bot| bot.assignment.map_id == *id));
                    }
                    Message::CommandResult(result) => {
                        let duration = pending.response((key.0, key.1, result.request_id), Instant::now());
                        record_response(seat, result, duration, &metrics, seats.bots.get_mut(&key));
                    }
                    Message::Registered(_) | Message::Combat(_) => {}
                }
            }
            _ = expiry.tick() => pending.expire(Instant::now()),
            Some(loaded) = loaders.join_next() => {
                let (key, geometry) = loaded.inspect_err(|_| connection.reason = "map_task_failed")?;
                if seats.bots.values().any(|bot| bot.assignment.map_id == key) {
                    let geometry = match geometry {
                        Ok(map) => LoadedMap::Ready(Box::new(map)),
                        Err(_) => LoadedMap::Unavailable,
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

struct BattleGeometry<'a> {
    map: &'a MapGeometry,
    scenery: &'a HashSet<(u32, u32)>,
}

impl BattleGeometry<'_> {
    fn destroyed(&self, fragment: Fragment) -> bool {
        matches!(fragment.object, Object::Native(native) if self.scenery.contains(&(native, fragment.part)))
    }
}

impl Geometry for BattleGeometry<'_> {
    fn height_at(&self, position: Vec2) -> Option<f32> {
        self.map.height_at(position)
    }

    fn vehicle_path(
        &self,
        start: Vec2,
        end: Vec2,
        max_grade: f32,
        half_width: f32,
    ) -> wot_resources::maps::VehiclePath {
        self.map
            .vehicle_path(start, end, max_grade, half_width, |fragment| {
                self.destroyed(fragment)
            })
    }

    fn shot_path(&self, start: Vec3, end: Vec3) -> ShotPath {
        self.map
            .shot_path(start, end, |fragment| self.destroyed(fragment))
    }
}

fn apply_scenery(
    seat: Seat,
    update: wot_bot_protocol::SceneryChanged,
    parts: &mut HashSet<(u32, u32)>,
) {
    let span = tracing::info_span!(
        "bot.observe_scenery",
        ddd.bounded_context.name = "bot_controller",
        input.battle.id = seat.battle_id,
        input.entity_id = seat.bot_id,
        input.arena.tick = update.tick,
        input.scenery.fragments.count = update.fragments.len(),
        output.scenery.fragments.count = tracing::field::Empty,
        otel.kind = "consumer"
    );
    if let Some(parent) = update.traceparent.as_deref() {
        set_remote_trace_parent(&span, parent);
    }
    span.in_scope(|| {
        let changed = update
            .fragments
            .into_iter()
            .filter(|part| parts.insert((part.native, part.part)))
            .count();
        span.record("output.scenery.fragments.count", changed);
    });
}

enum LoadedMap {
    Loading,
    Ready(Box<MapGeometry>),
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
        output.reason = tracing::field::Empty,
        output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    );
    let mut reason = "connect_failed";
    let result = async {
        let mut client = BotConnectorClient::connect(endpoint)
            .await?
            .max_decoding_message_size(256 * 1024);
        reason = "registration_setup_failed";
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
        let mut input = client
            .open(request)
            .await
            .inspect_err(|error| reason = grpc_reason(error.code()))?
            .into_inner();
        let reply = input
            .message()
            .await
            .inspect_err(|error| reason = grpc_reason(error.code()))?
            .and_then(|message| message.message);
        reason = "missing_registration_ack";
        let Some(Message::Registered(registration)) = reply else {
            anyhow::bail!("Bot stream closed without a registration acknowledgement");
        };
        reason = "invalid_connector_id";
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
        span.record("output.reason", reason);
        failed(&span, "failed");
        metrics.registration("failed");
        metrics.connection(0, reason);
    }
    result
}

fn queue_command(
    command: Command,
    outbound: &mpsc::Sender<QueuedMessage>,
    metrics: &Metrics,
    pending: &mut PendingCommands<'_>,
) -> bool {
    let started = Instant::now();
    let key = (command.battle, command.bot, command.request);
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
    if pending.full() {
        metrics.command("pending_full", "pending_capacity");
        failed(&span, "pending_full");
        return false;
    }
    let mut command = wot_bot_protocol::Command::from(command);
    command.traceparent = traceparent(&span);
    match outbound.try_send(QueuedMessage {
        message: ClientMessage {
            message: Some(client_message::Message::Command(command)),
        },
        span: span.clone(),
    }) {
        Ok(()) => {
            pending.insert(key, started, span.context());
            true
        }
        Err(error) => {
            let outcome = match error {
                mpsc::error::TrySendError::Full(_) => "queue_full",
                mpsc::error::TrySendError::Closed(_) => "queue_closed",
            };
            metrics.command(outcome, outcome);
            failed(&span, outcome);
            false
        }
    }
}

fn record_response(
    seat: Seat,
    result: CommandResult,
    duration: Option<Duration>,
    metrics: &Metrics,
    bot: Option<&mut Bot>,
) {
    let span = tracing::info_span!(
        "bot.command.receive",
        ddd.bounded_context.name = "bot_controller",
        input.battle.id = seat.battle_id,
        input.entity_id = seat.bot_id,
        input.request_id = result.request_id,
        input.arena.tick = result.tick,
        output.duration_seconds = duration.map(|elapsed| elapsed.as_secs_f64()),
        output.reason = tracing::field::Empty,
        otel.kind = "consumer",
        output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    );
    if let Some(parent) = result.traceparent.as_deref() {
        set_remote_trace_parent(&span, parent);
    }
    if let Some(bot) = bot {
        bot.command_result(result.request_id, &result.outcome);
    }
    let reason = command_reason(&result.outcome);
    span.record("output.reason", reason);
    let outcome = if matches!(
        reason,
        "accepted" | "fired" | "shell_selected" | "shell_change_started"
    ) {
        "accepted"
    } else {
        "rejected"
    };
    if let Some(duration) = duration {
        metrics.round_trip(duration, outcome);
        metrics.command(outcome, reason);
    } else {
        metrics.command("untracked_result", reason);
    }
    if outcome == "accepted" {
        span.record("output.outcome", reason);
    } else {
        failed(&span, "rejected");
    }
}

fn command_reason(value: &str) -> &'static str {
    match value {
        "accepted" => "accepted",
        "fired" => "fired",
        "shell_selected" => "shell_selected",
        "shell_change_started" => "shell_change_started",
        "shell_unavailable" => "shell_unavailable",
        "target_unavailable" => "target_unavailable",
        "busy" => "busy",
        "invalid_command" => "invalid_command",
        "invalid_aim" => "invalid_aim",
        "strategic_aim_unavailable" => "strategic_aim_unavailable",
        "round_inactive" => "round_inactive",
        "seat_unavailable" => "seat_unavailable",
        "seat_closed" => "seat_closed",
        "stale_request" => "stale_request",
        "vehicle_unavailable" => "vehicle_unavailable",
        "vehicle_overturned" => "vehicle_overturned",
        "barrel_under_water" => "barrel_under_water",
        "loading" => "loading",
        "gun_reloading" => "gun_reloading",
        "empty_ammo" => "empty_ammo",
        "unavailable" => "unavailable",
        _ => "other",
    }
}

struct Connection<'a> {
    metrics: &'a Metrics,
    reason: &'static str,
}

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        self.metrics.connection(-1, self.reason);
        let span = tracing::info_span!(
            "bot.connection.closed",
            ddd.bounded_context.name = "bot_controller",
            output.reason = self.reason,
            output.outcome = tracing::field::Empty,
            otel.status_code = tracing::field::Empty,
        );
        if self.reason == "shutdown" {
            span.record("output.outcome", "shutdown");
        } else {
            failed(&span, "disconnected");
        }
    }
}

fn grpc_reason(code: tonic::Code) -> &'static str {
    use tonic::Code;
    match code {
        Code::Cancelled => "grpc_cancelled",
        Code::DeadlineExceeded => "grpc_deadline_exceeded",
        Code::InvalidArgument => "grpc_invalid_argument",
        Code::PermissionDenied => "grpc_permission_denied",
        Code::Unauthenticated => "grpc_unauthenticated",
        Code::ResourceExhausted => "grpc_resource_exhausted",
        Code::Unavailable => "grpc_unavailable",
        Code::Internal => "grpc_internal",
        Code::Unknown => "grpc_unknown",
        _ => "grpc_other",
    }
}

fn failed(span: &Span, outcome: &'static str) {
    span.record("output.outcome", outcome);
    span.record("otel.status_code", "ERROR");
    span.in_scope(|| tracing::error!(outcome, "Bot connector operation failed"));
}
