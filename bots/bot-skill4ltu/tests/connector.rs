#![forbid(unsafe_code)]
use bot_skill4ltu::{Policy, domain::Window, infrastructure::session::run};
use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
use std::time::Duration;
use tokio::{net::TcpListener, sync::mpsc};
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tonic::{Request, Response, Status, Streaming};
use tracing_subscriber::prelude::*;
use wot_bot_protocol::{
    self as wire,
    bot_connector_server::{BotConnector, BotConnectorServer},
    client_message,
    server_message::Message,
};

struct RecordedPolicy;
impl Policy for RecordedPolicy {
    fn predict(&self, window: &Window) -> anyhow::Result<[f32; 8]> {
        let moving = window.last().unwrap()[0] > 0.;
        Ok([0., 1., 0., 0., if moving { 2. } else { 0. }, 1., 0., 0.])
    }
}

type ServerStream = ReceiverStream<Result<wire::ServerMessage, Status>>;
type Link = (
    Streaming<wire::ClientMessage>,
    mpsc::Sender<Result<wire::ServerMessage, Status>>,
);
struct Arena(mpsc::Sender<Link>);

#[tonic::async_trait]
impl BotConnector for Arena {
    type OpenStream = ServerStream;
    async fn open(
        &self,
        request: Request<Streaming<wire::ClientMessage>>,
    ) -> Result<Response<ServerStream>, Status> {
        assert!(request.metadata().contains_key("traceparent"));
        let (tx, rx) = mpsc::channel(16);
        self.0.send((request.into_inner(), tx)).await.unwrap();
        Ok(Response::new(ReceiverStream::new(rx)))
    }
}

fn poses(tick: u32, z: f32) -> wire::Poses {
    wire::Poses {
        tick,
        own: Some(wire::Pose {
            position: Some(wire::Vector3 {
                z,
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

async fn exercise() -> anyhow::Result<Vec<String>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let (tx, mut rx) = mpsc::channel(1);
    let server = tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(BotConnectorServer::new(Arena(tx)))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    let client = tokio::spawn(run(
        endpoint,
        RecordedPolicy,
        opentelemetry::global::meter("test"),
    ));
    let (mut commands, events) = rx.recv().await.unwrap();
    assert!(
        matches!(commands.message().await?.unwrap().message,Some(client_message::Message::Register(r)) if r.display_name=="Skill4ltu")
    );
    let send = |battle, event| {
        events
            .try_send(Ok(wire::ServerMessage {
                seat: Some(wire::Seat {
                    battle_id: battle,
                    bot_id: 22,
                }),
                message: Some(event),
            }))
            .unwrap()
    };
    send(
        0,
        Message::Registered(wire::Registered {
            session_id: "a".repeat(32),
        }),
    );
    let state = |phase: wire::RoundPhase| {
        Some(wire::State {
            phase: phase.into(),
            own: Some(wire::OwnVehicle {
                health: 120,
                ..Default::default()
            }),
            ..Default::default()
        })
    };
    let mut parents = vec![];
    for (battle, tick, expected, outcome) in [
        (1, 0, 2, "accepted"),
        (1, 2, 1, "busy"),
        (2, 2, 2, "accepted"),
    ] {
        if battle == 2 || tick == 0 {
            send(
                battle,
                Message::BattleStarted(wire::BattleStarted {
                    state: state(wire::RoundPhase::Countdown),
                    poses: Some(poses(0, 100.)),
                    ..Default::default()
                }),
            );
            send(
                battle,
                Message::StateChanged(wire::StateChanged {
                    tick,
                    state: state(wire::RoundPhase::Active),
                }),
            );
        }
        send(battle, Message::Poses(poses(tick, tick as f32)));
        let Some(client_message::Message::Command(cmd)) =
            commands.message().await?.unwrap().message
        else {
            panic!("expected command")
        };
        assert_eq!(cmd.request_id, parents.len() as u64 + 1);
        assert_eq!(cmd.seat.unwrap().battle_id, battle);
        assert!(
            matches!(cmd.action,Some(wire::command::Action::Drive(d)) if d.throttle==1 && d.steering==expected)
        );
        let parent = cmd.traceparent.unwrap();
        let reply = format!("00-{}-1234567890abcdef-01", &parent[3..35]);
        parents.push(parent);
        send(
            battle,
            Message::CommandResult(wire::CommandResult {
                request_id: cmd.request_id,
                tick: Some(tick),
                outcome: outcome.into(),
                traceparent: Some(reply),
            }),
        );
        if tick == 0 {
            send(battle, Message::Poses(poses(1, 50.)));
        }
    }
    send(1, Message::BattleEnded(Default::default()));
    send(1, Message::Poses(poses(6, 123.)));
    drop(events);
    client.await??;
    assert!(commands.message().await?.is_none());
    server.abort();
    Ok(parents)
}

#[tokio::test]
async fn connector_traces_accepted_and_rejected_drives_and_isolates_battles() -> anyhow::Result<()>
{
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let _guard = tracing::subscriber::set_default(
        tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test"))),
    );
    let parents = tokio::time::timeout(Duration::from_secs(8), exercise()).await??;
    let spans = exporter.get_finished_spans()?;
    for (parent, outcome) in parents.iter().zip(["accepted", "busy", "accepted"]) {
        let sent = spans
            .iter()
            .find(|s| {
                s.name == "bot.skill4ltu.drive"
                    && s.span_context.span_id().to_string() == parent[36..52]
            })
            .unwrap();
        let reply = spans
            .iter()
            .find(|s| {
                s.name == "bot.command.receive"
                    && s.span_context.trace_id() == sent.span_context.trace_id()
            })
            .unwrap();
        assert_eq!(reply.parent_span_id.to_string(), "1234567890abcdef");
        for span in [sent, reply] {
            assert!(
                span.attributes
                    .iter()
                    .any(|a| a.key.as_str() == "output.outcome" && a.value.to_string() == outcome)
            );
            assert!(
                span.attributes
                    .iter()
                    .any(|a| a.key.as_str() == "input.request_id")
            );
        }
    }
    Ok(())
}
