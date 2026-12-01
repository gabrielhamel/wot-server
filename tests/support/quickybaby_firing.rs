use super::PackagedBot;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tonic::{Request, Response, Status, Streaming};
use wot_bot_protocol::{
    self as api,
    bot_connector_server::{BotConnector, BotConnectorServer},
    client_message,
    command::Action,
    server_message::Message,
};

struct FiringRange(mpsc::Sender<api::Seat>);

#[tonic::async_trait]
impl BotConnector for FiringRange {
    type OpenStream = ReceiverStream<Result<api::ServerMessage, Status>>;

    async fn open(
        &self,
        request: Request<Streaming<api::ClientMessage>>,
    ) -> Result<Response<Self::OpenStream>, Status> {
        let mut input = request.into_inner();
        let first = input.message().await?.and_then(|message| message.message);
        assert!(
            matches!(first, Some(client_message::Message::Register(register)) if register.display_name == "QuickyBaby")
        );
        let (output, stream) = mpsc::channel(8);
        let fired = self.0.clone();
        tokio::spawn(async move {
            let seat = api::Seat {
                battle_id: 1,
                bot_id: 10,
            };
            let event = |message| {
                Ok(api::ServerMessage {
                    seat: Some(seat),
                    message: Some(message),
                })
            };
            let registered = api::Registered {
                session_id: "1".repeat(32),
            };
            output
                .send(event(Message::Registered(registered)))
                .await
                .unwrap();
            output
                .send(event(Message::BattleStarted(assignment())))
                .await
                .unwrap();
            let mut tick = tokio::time::interval(Duration::from_millis(100));
            let mut poses = aligned_poses();
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        poses.tick += 1;
                        if output.send(event(Message::Poses(poses.clone()))).await.is_err() { break; }
                    }
                    command = input.message() => {
                        let Ok(Some(message)) = command else { break };
                        if let Some(client_message::Message::Command(command)) = message.message
                            && matches!(command.action, Some(Action::Fire(_)))
                        {
                            fired.send(command.seat.unwrap()).await.unwrap();
                            break;
                        }
                    }
                }
            }
        });
        Ok(Response::new(ReceiverStream::new(stream)))
    }
}

fn assignment() -> api::BattleStarted {
    let roster = [(10, 1), (11, 2)]
        .into_iter()
        .map(|(vehicle, team)| api::RosterEntry {
            vehicle,
            team,
            ready: true,
            ..Default::default()
        })
        .collect();
    api::BattleStarted {
        map_id: crate::training_room_flow::BATTLE_ARENA_TYPE,
        map_resource: crate::training_room_flow::BATTLE_GEOMETRY.into(),
        layout: Some(api::MapLayout {
            min: Some(api::Vector3 {
                x: -100.0,
                y: 0.0,
                z: -100.0,
            }),
            max: Some(api::Vector3 {
                x: 100.0,
                y: 0.0,
                z: 100.0,
            }),
            team_spawns: vec![api::Vector3::default(); 2],
        }),
        state: Some(api::State {
            phase: api::RoundPhase::Active.into(),
            roster,
            own: Some(api::OwnVehicle {
                health: 600,
                selected_shell: 1,
                shells: vec![api::Shells {
                    shell: 1,
                    remaining: 1,
                    loaded: 1,
                }],
                ..Default::default()
            }),
            visible: vec![api::VehicleContact {
                vehicle: 11,
                health: 600,
                ..Default::default()
            }],
            ..Default::default()
        }),
        loadout: Some(api::Loadout {
            gun_pivot: Some(api::Vector3::default()),
            shot_position: Some(api::Vector3::default()),
            shell_ranges: vec![api::ShellRange {
                shell: 1,
                metres: 100.0,
                speed_mps: 200.0,
                gravity_mps2: 0.0,
            }],
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn aligned_poses() -> api::Poses {
    let origin = api::Vector3 {
        x: 0.0,
        y: 1000.0,
        z: 0.0,
    };
    let target = api::Vector3 { z: 30.0, ..origin };
    api::Poses {
        own: Some(api::Pose {
            vehicle: 10,
            position: Some(origin),
            ..Default::default()
        }),
        own_shot_origin: Some(origin),
        visible: vec![api::Pose {
            vehicle: 11,
            position: Some(target),
            aim_points: vec![target],
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[test]
#[ignore = "Requires WOT_QUICKYBABY_BIN and WOT_RESOURCE_DIR with Lakeville geometry"]
fn packaged_quickybaby_fires_at_an_aligned_visible_target() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let address = listener.local_addr().unwrap();
    let (observed, mut fired) = mpsc::channel(1);
    runtime.spawn(
        tonic::transport::Server::builder()
            .add_service(BotConnectorServer::new(FiringRange(observed)))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    let _connector = PackagedBot::start(address, None);
    let seat = runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(30), fired.recv())
            .await
            .unwrap()
            .unwrap()
    });
    assert_eq!(
        seat,
        api::Seat {
            battle_id: 1,
            bot_id: 10
        }
    );
}
