use crate::{
    Policy,
    application::Driver,
    domain::{Decision, Pose},
};
use anyhow::{Result, ensure};
use opentelemetry::{
    KeyValue,
    metrics::{Counter, Meter},
};
use std::{collections::HashMap, time::Duration};
use tokio::{sync::mpsc, time::Instant};
use tokio_stream::wrappers::ReceiverStream;
use tracing::{Instrument, Span, field::Empty};
use wot_bot_protocol::{
    self as wire, bot_connector_client::BotConnectorClient, client_message, server_message::Message,
};
use wot_telemetry::{set_remote_trace_parent, traceparent};

struct Pending {
    id: u64,
    span: Span,
    sent: Instant,
}

impl Pending {
    fn fail(&self, reason: &'static str) {
        self.span.record("output.outcome", reason);
        self.span.record("otel.status_code", "ERROR");
        tracing::error!(parent: &self.span, reason, "Drive command did not complete");
    }
}

#[derive(Default)]
struct Seat {
    driver: Driver,
    pending: Option<Pending>,
}

impl Drop for Seat {
    fn drop(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.fail("abandoned");
        }
    }
}

impl Seat {
    fn state(&mut self, state: Option<wire::State>) {
        self.driver.set_active(state.is_some_and(|s| {
            s.phase() == wire::RoundPhase::Active && s.own.is_some_and(|own| own.health > 0)
        }));
    }

    fn result(&mut self, result: wire::CommandResult, commands: &Counter<u64>) {
        let Some(pending) = self.pending.take_if(|p| p.id == result.request_id) else {
            return;
        };
        let outcome = match result.outcome.as_str() {
            "accepted" => "accepted",
            "busy" => "busy",
            "stale_request" => "stale_request",
            "round_inactive" => "round_inactive",
            "vehicle_unavailable" => "vehicle_unavailable",
            "vehicle_overturned" => "vehicle_overturned",
            "invalid_flags" => "invalid_flags",
            "invalid_command" => "invalid_command",
            "seat_unavailable" => "seat_unavailable",
            _ => "unavailable",
        };
        let response = tracing::info_span!(parent: &pending.span, "bot.command.receive",
            ddd.bounded_context.name = "bot_controller", input.request_id = result.request_id,
            input.arena.tick = result.tick, output.outcome = outcome, otel.status_code = Empty);
        if let Some(parent) = result.traceparent.as_deref() {
            set_remote_trace_parent(&response, parent);
        }
        pending.span.record("output.outcome", outcome);
        if outcome == "unavailable" {
            response.record("otel.status_code", "ERROR");
            pending.fail(outcome);
        }
        commands.add(1, &[KeyValue::new("outcome", outcome)]);
    }
}

pub async fn run(endpoint: String, policy: impl Policy, meter: Meter) -> Result<()> {
    let (outbound, receiver) = mpsc::channel(wire::MAX_SEATS_PER_CONNECTOR);
    let registration = tracing::info_span!(
        "bot.register",
        ddd.bounded_context.name = "bot_controller",
        input.bot.name = "Skill4ltu",
        output.outcome = Empty,
        otel.status_code = Empty
    );
    let mut input = async {
        let mut client = BotConnectorClient::connect(endpoint).await?;
        outbound
            .send(wire::ClientMessage {
                message: Some(client_message::Message::Register(wire::Register {
                    display_name: "Skill4ltu".into(),
                })),
            })
            .await?;
        let mut request = tonic::Request::new(ReceiverStream::new(receiver));
        if let Some(value) = traceparent(&registration) {
            request.metadata_mut().insert("traceparent", value.parse()?);
        }
        let mut stream = client.open(request).await?.into_inner();
        ensure!(
            matches!(
                stream.message().await?.and_then(|r| r.message),
                Some(Message::Registered(_))
            ),
            "registration failed"
        );
        registration.record("output.outcome", "registered");
        tracing::info!("Registered Skill4ltu");
        Ok::<_, anyhow::Error>(stream)
    }
    .instrument(registration.clone())
    .await
    .inspect_err(|_| {
        registration.record("otel.status_code", "ERROR");
        registration.record("output.outcome", "failed");
        tracing::error!(parent: &registration, "Registration failed");
    })?;
    drop(registration);
    let commands = meter.u64_counter("bot.skill4ltu.commands").build();
    let mut seats = HashMap::<(u32, u32), Seat>::new();
    let mut sequence = 0u64;
    let mut timeout = tokio::time::interval(Duration::from_millis(250));
    loop {
        let message = tokio::select! {
            message = input.message() => message?,
            _ = timeout.tick() => {
                for seat in seats.values_mut() {
                    if let Some(p) = seat.pending.take_if(|p| p.sent.elapsed() >= Duration::from_secs(2)) {
                        p.fail("timeout");
                    }
                }
                continue;
            }
        };
        let Some(message) = message else {
            return Ok(());
        };
        let (Some(id), Some(event)) = (message.seat, message.message) else {
            continue;
        };
        let key = (id.battle_id, id.bot_id);
        let poses = match event {
            Message::BattleStarted(start) => {
                if !seats.contains_key(&key) && seats.len() >= wire::MAX_SEATS_PER_CONNECTOR {
                    continue;
                }
                let mut seat = Seat::default();
                seat.state(start.state);
                seats.insert(key, seat);
                start.poses
            }
            Message::StateChanged(update) => {
                if let Some(s) = seats.get_mut(&key) {
                    s.state(update.state);
                }
                None
            }
            Message::Poses(poses) => Some(poses),
            Message::CommandResult(result) => {
                if let Some(s) = seats.get_mut(&key) {
                    s.result(result, &commands);
                }
                None
            }
            Message::BattleEnded(_) | Message::SeatClosed(_) => {
                seats.remove(&key);
                None
            }
            _ => None,
        };
        let (Some(seat), Some(poses)) = (seats.get_mut(&key), poses) else {
            continue;
        };
        let Some(own) = poses.own else { continue };
        let Some(position) = own.position else {
            continue;
        };
        let pose = Pose {
            x: position.x,
            z: position.z,
            yaw: own.yaw,
            pitch: own.pitch,
            roll: own.roll,
        };
        let Some(window) = seat.driver.sample(poses.tick, pose) else {
            continue;
        };
        if seat.pending.is_some() {
            continue;
        }
        let Some(next) = sequence.checked_add(1) else {
            anyhow::bail!("request IDs exhausted")
        };
        sequence = next;
        let span = tracing::info_span!(
            "bot.skill4ltu.drive",
            ddd.bounded_context.name = "bot_controller",
            input.battle.id = id.battle_id,
            input.entity_id = id.bot_id,
            input.arena.tick = poses.tick,
            input.request_id = next,
            output.throttle = Empty,
            output.steering = Empty,
            output.outcome = Empty,
            otel.status_code = Empty
        );
        let pending = Pending {
            id: next,
            span,
            sent: Instant::now(),
        };
        let Some(decision) = pending
            .span
            .in_scope(|| policy.predict(window).ok().and_then(Decision::from_output))
        else {
            pending.fail("inference_failed");
            continue;
        };
        pending.span.record("output.throttle", decision.throttle);
        pending.span.record("output.steering", decision.steering);
        let drive = wire::Drive {
            throttle: i32::from(decision.throttle),
            steering: i32::from(decision.steering),
            ..Default::default()
        };
        let command = wire::Command {
            seat: Some(id),
            request_id: next,
            traceparent: traceparent(&pending.span),
            action: Some(wire::command::Action::Drive(drive)),
        };
        if outbound
            .try_send(wire::ClientMessage {
                message: Some(client_message::Message::Command(command)),
            })
            .is_ok()
        {
            seat.pending = Some(pending);
        } else {
            pending.fail("queue_unavailable");
        }
    }
}
