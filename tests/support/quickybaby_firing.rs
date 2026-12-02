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
                                own.shells.iter_mut().find(|round| round.shell == own.selected_shell).unwrap().loaded = 1;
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
                            Action::AimStrategic(aim) => {
                                assert_eq!(seat.bot_id, 12);
                                assert_eq!(aim.zoom, 40);
                                range.aim_at(aim.point.unwrap());
                                "accepted"
                            }
                            Action::AimWorld(point) => {
                                assert_eq!(seat.bot_id, 10);
                                range.aim_at(point);
                                "accepted"
                            }
                            Action::Fire(_) => {
                                assert!(range.aimed && range.reload_at.is_some_and(|at| range.poses.tick >= at),
                                    "connector fired before receiving the loaded-shell observation");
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

    fn aim_at(&mut self, point: api::Vector3) {
        let target = self.poses.visible[0].position.unwrap();
        assert!(
            (target.x - point.x).abs() < 4.0 && (point.z - target.z).abs() < 4.0,
            "both teammates should aim at the farther, lower-HP vehicle: {point:?}"
        );
        follow_aim(self.poses.own.as_mut().unwrap(), point);
        self.aimed = true;
        self.reload_at.get_or_insert(self.poses.tick + 3);
    }
}

fn follow_aim(own: &mut api::Pose, point: api::Vector3) {
    let origin = own.position.unwrap();
    let (x, y, z) = (point.x - origin.x, point.y - origin.y, point.z - origin.z);
    own.gun_yaw = x.atan2(z);
    own.gun_pitch = -y.atan2(x.hypot(z));
}

fn stock_vehicle(name: &str) -> wot_resources::catalog::StockVehicle {
    let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
    wot_resources::ResourceBundle::open(std::path::Path::new(&path))
        .unwrap()
        .stock_vehicle("usa", name)
        .unwrap()
}

fn assignment(bot_id: u32) -> api::BattleStarted {
    let target = stock_vehicle("A01_T1_Cunningham");
    let stock = if bot_id == 12 {
        stock_vehicle("A18_M41")
    } else {
        stock_vehicle("A01_T1_Cunningham")
    };
    let compact = |id: u16, item| (i32::from(id) << 8) | (i32::from(stock.nation) << 4) | item;
    let shell = compact(stock.shells.first().unwrap().0, 10);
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
                selected_shell: shell,
                shells: vec![api::Shells {
                    shell,
                    remaining: 3,
                    loaded: 0,
                }],
                ..Default::default()
            }),
            visible: [(11, 40), (13, 600)]
                .map(|(vehicle, health)| api::VehicleContact {
                    vehicle,
                    health,
                    appearance: Some(api::VehicleAppearance {
                        nation: target.nation.into(),
                        type_id: target.type_id.into(),
                        chassis: target.chassis.into(),
                        turret: target.turret.into(),
                        gun: target.gun.into(),
                    }),
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        }),
        loadout: Some(api::Loadout {
            vehicle_type_id: Some(i64::from(compact(stock.type_id, 1))),
            fittings: Some(api::InstalledFittings {
                turret: Some(compact(stock.turret, 3)),
                gun: Some(compact(stock.gun, 4)),
                ..Default::default()
            }),
            gun_min_pitch: vec![api::PitchLimit {
                yaw_fraction: 0.0,
                radians: -0.5,
            }],
            gun_max_pitch: vec![api::PitchLimit {
                yaw_fraction: 0.0,
                radians: 0.5,
            }],
            gun_pivot: Some(api::Vector3::default()),
            shot_position: Some(api::Vector3::default()),
            shell_ranges: vec![api::ShellRange {
                shell,
                metres: 100.0,
                speed_mps: 200.0,
                ..Default::default()
            }],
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
        visible: [(11, target), (13, closer)]
            .map(|(vehicle, point)| api::Pose {
                vehicle,
                position: Some(point),
                ..Default::default()
            })
            .to_vec(),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires WOT_QUICKYBABY_BIN and WOT_RESOURCE_DIR with Lakeville geometry"]
async fn packaged_quickybaby_teammates_focus_the_lower_hp_enemy_and_wait_for_reload() {
    use super::{Exported, Value, attribute, collect, string_attribute, unsigned_attribute};
    use std::sync::{Arc, Mutex};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (observed, mut fired) = mpsc::channel(1);
    tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(BotConnectorServer::new(FiringRange(observed)))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    let exported = Arc::new(Mutex::new(Exported::default()));
    let collector = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let collector_address = collector.local_addr().unwrap();
    let router = axum::Router::new()
        .fallback(collect)
        .with_state(exported.clone());
    tokio::spawn(async move { axum::serve(collector, router).await.unwrap() });

    let mut connector = PackagedBot::start(address, Some(collector_address));
    let mut seats = tokio::time::timeout(Duration::from_secs(30), async {
        [fired.recv().await.unwrap(), fired.recv().await.unwrap()]
    })
    .await
    .unwrap();
    seats.sort_by_key(|seat| seat.bot_id);
    assert_eq!(
        seats,
        [10, 12].map(|bot_id| api::Seat {
            battle_id: 1,
            bot_id
        })
    );
    // The firing range closes the stream after both shots. QuickyBaby flushes OTLP before exiting.
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(status) = connector.child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("connector must finish exporting after the server closes the stream");
    let exported = exported.lock().unwrap();
    let spans = &exported.spans;
    let target = stock_vehicle("A01_T1_Cunningham");
    let model_loads: Vec<_> = spans
        .iter()
        .filter(|s| s.name == "bot.load_visible_model")
        .collect();
    assert_eq!(
        model_loads.len(),
        1,
        "both seats share the same visible stock model"
    );
    let model = model_loads[0];
    assert_eq!(
        string_attribute(model, "ddd.bounded_context.name"),
        Some("bot_controller")
    );
    assert_eq!(string_attribute(model, "output.outcome"), Some("loaded"));
    for (field, value) in [
        ("input.vehicle.nation", u32::from(target.nation)),
        ("input.vehicle.type_id", target.type_id.into()),
        ("input.vehicle.chassis_id", target.chassis.into()),
        ("input.vehicle.turret_id", target.turret.into()),
        ("input.vehicle.gun_id", target.gun.into()),
    ] {
        assert_eq!(unsigned_attribute(model, field), Some(value), "{field}");
    }
    for seat in seats {
        let own_loadout = assignment(seat.bot_id).loadout.unwrap();
        let shell = u32::try_from(own_loadout.shell_ranges[0].shell).unwrap();
        let ammunition = spans
            .iter()
            .find(|s| {
                s.name == "bot.load_ammunition"
                    && unsigned_attribute(s, "input.entity_id") == Some(seat.bot_id)
            })
            .unwrap();
        assert_eq!(
            string_attribute(ammunition, "ddd.bounded_context.name"),
            Some("bot_controller")
        );
        assert_eq!(
            unsigned_attribute(ammunition, "input.battle.id"),
            Some(seat.battle_id)
        );
        assert_eq!(
            string_attribute(ammunition, "output.outcome"),
            Some("loaded")
        );

        assert_eq!(
            unsigned_attribute(ammunition, "output.shells.count"),
            Some(1),
            "the fixture stocks exactly one supported shell type per seat"
        );

        let fire = spans
            .iter()
            .find(|s| {
                s.name == "bot.command.send"
                    && unsigned_attribute(s, "input.entity_id") == Some(seat.bot_id)
                    && string_attribute(s, "input.command.kind") == Some("fire")
            })
            .unwrap();
        let decision = spans
            .iter()
            .find(|s| s.span_id == fire.parent_span_id)
            .unwrap();
        assert_eq!(decision.name, "bot.decide");
        assert_eq!(decision.trace_id, fire.trace_id);
        assert_eq!(
            attribute(&decision.attributes, "input.bot.artillery"),
            Some(&Value::BoolValue(seat.bot_id == 12))
        );
        assert_eq!(
            unsigned_attribute(decision, "output.target.entity_id"),
            Some(11)
        );
        assert_eq!(
            unsigned_attribute(decision, "output.shell.compact_descr"),
            Some(shell)
        );
        assert!(string_attribute(decision, "output.bot.shot_intent").is_some());
    }
}

#[path = "quickybaby_cover.rs"]
mod cover;
