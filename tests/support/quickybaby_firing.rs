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
            let event = |seat, message| {
                Ok(api::ServerMessage {
                    seat,
                    message: Some(message),
                })
            };
            output
                .send(event(
                    None,
                    Message::Registered(api::Registered {
                        session_id: "1".repeat(32),
                    }),
                ))
                .await
                .unwrap();
            let mut seats = [10, 12].map(RangeSeat::new);
            for range in &seats {
                output
                    .send(event(
                        Some(range.seat),
                        Message::BattleStarted(assignment(range.seat.bot_id)),
                    ))
                    .await
                    .unwrap();
            }
            let mut tick = tokio::time::interval(Duration::from_millis(100));
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        for range in seats.iter_mut().filter(|range| !range.fired) {
                            range.poses.tick += 1;
                            if range.reload_at == Some(range.poses.tick) {
                                let own = range.state.own.as_mut().unwrap();
                                own.shells.iter_mut().find(|round| round.shell == 2).unwrap().loaded = 1;
                                output.send(event(Some(range.seat), range.state_changed())).await.unwrap();
                            }
                            if output.send(event(Some(range.seat), Message::Poses(range.poses.clone()))).await.is_err() { return; }
                        }
                    }
                    command = input.message() => {
                        let Ok(Some(message)) = command else { break };
                        let Some(client_message::Message::Command(command)) = message.message else { continue };
                        let seat = command.seat.unwrap();
                        let range = seats.iter_mut().find(|range| range.seat == seat).unwrap();
                        let outcome = match command.action.unwrap() {
                            Action::InspectVehicle(target) => {
                                assert_eq!(target, 11, "both teammates should focus the lower HP enemy");
                                range.inspect();
                                "accepted"
                            }
                            Action::SelectShell(shell) => {
                                assert_eq!(shell, 2);
                                assert!(range.poses.visible[0].shot_options_evaluated);
                                let own = range.state.own.as_mut().unwrap();
                                own.selected_shell = shell;
                                for round in &mut own.shells { round.loaded = 0; }
                                range.reload_at = Some(range.poses.tick + 3);
                                output.send(event(Some(seat), range.state_changed())).await.unwrap();
                                "shell_change_started"
                            }
                            Action::AimStrategic(aim) => {
                                assert_eq!(seat.bot_id, 12);
                                assert_eq!(aim.point, range.poses.visible[0].position);
                                assert_eq!(aim.zoom, 40);
                                range.aimed = true;
                                "accepted"
                            }
                            Action::AimWorld(point) => {
                                assert_eq!(seat.bot_id, 10);
                                assert_eq!(Some(point), range.poses.visible[0].position);
                                range.aimed = true;
                                "accepted"
                            }
                            Action::Fire(_) => {
                                assert!(range.aimed && range.reload_at.is_some_and(|at| range.poses.tick >= at),
                                    "connector fired before inspection, aim, shell change and reload completed");
                                if !range.fired { fired.send(seat).await.unwrap(); }
                                range.fired = true;
                                "fired"
                            }
                            _ => "accepted",
                        };
                        output.send(event(Some(seat), Message::CommandResult(api::CommandResult {
                            request_id: command.request_id, tick: Some(range.poses.tick),
                            outcome: outcome.into(), ..Default::default()
                        }))).await.unwrap();
                        if seats.iter().all(|range| range.fired) { break; }
                    }
                }
            }
        });
        Ok(Response::new(ReceiverStream::new(stream)))
    }
}

struct RangeSeat {
    seat: api::Seat,
    state: api::State,
    poses: api::Poses,
    reload_at: Option<u32>,
    aimed: bool,
    fired: bool,
}

impl RangeSeat {
    fn new(bot_id: u32) -> Self {
        Self {
            seat: api::Seat {
                battle_id: 1,
                bot_id,
            },
            state: assignment(bot_id).state.unwrap(),
            poses: aligned_poses(bot_id),
            reload_at: None,
            aimed: false,
            fired: false,
        }
    }

    fn state_changed(&self) -> Message {
        Message::StateChanged(api::StateChanged {
            tick: self.poses.tick,
            state: Some(self.state.clone()),
        })
    }

    fn inspect(&mut self) {
        let target = &mut self.poses.visible[0];
        target.shot_options_evaluated = true;
        target.shot_options = [1, 2]
            .map(|shell| api::ShotOption {
                point: target.position,
                shell,
                penetration_chance: 0.9,
                hull: true,
                track: true,
                ..Default::default()
            })
            .to_vec();
    }
}

fn assignment(bot_id: u32) -> api::BattleStarted {
    let roster = [(10, 1), (12, 1), (11, 2), (13, 2)]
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
                shells: [1, 2]
                    .map(|shell| api::Shells {
                        shell,
                        remaining: 1,
                        loaded: u32::from(shell == 1),
                    })
                    .to_vec(),
                ..Default::default()
            }),
            visible: [(11, 40), (13, 600)]
                .map(|(vehicle, health)| api::VehicleContact {
                    vehicle,
                    health,
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        }),
        loadout: Some(api::Loadout {
            artillery: bot_id == 12,
            gun_pivot: Some(api::Vector3::default()),
            shot_position: Some(api::Vector3::default()),
            shell_ranges: [(1, api::ShellFamily::Ap), (2, api::ShellFamily::He)]
                .map(|(shell, family)| api::ShellRange {
                    shell,
                    family: family.into(),
                    metres: 100.0,
                    speed_mps: 200.0,
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn aligned_poses(bot_id: u32) -> api::Poses {
    let origin = api::Vector3 {
        x: if bot_id == 10 { -5.0 } else { 5.0 },
        y: 1000.0,
        z: 0.0,
    };
    let target = api::Vector3 {
        x: 0.0,
        z: 30.0,
        ..origin
    };
    let closer = api::Vector3 { z: 10.0, ..origin };
    api::Poses {
        own: Some(api::Pose {
            vehicle: bot_id,
            gun_yaw: (-origin.x).atan2(target.z - origin.z),
            position: Some(origin),
            ..Default::default()
        }),
        own_shot_origin: Some(origin),
        visible: [(11, target), (13, closer)]
            .map(|(vehicle, point)| api::Pose {
                vehicle,
                position: Some(point),
                aim_points: vec![point],
                ..Default::default()
            })
            .to_vec(),
        ..Default::default()
    }
}

#[test]
#[ignore = "Requires WOT_QUICKYBABY_BIN and WOT_RESOURCE_DIR with Lakeville geometry"]
fn packaged_quickybaby_teammates_focus_the_lower_hp_enemy_and_switch_shells_before_firing() {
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
    let mut seats = runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(30), async {
            [fired.recv().await.unwrap(), fired.recv().await.unwrap()]
        })
        .await
        .unwrap()
    });
    seats.sort_by_key(|seat| seat.bot_id);
    assert_eq!(
        seats,
        [10, 12].map(|bot_id| api::Seat {
            battle_id: 1,
            bot_id
        })
    );
}

#[path = "quickybaby_cover.rs"]
mod cover;
