use super::{Exported, PackagedBot, collect};
use std::{net::SocketAddr, sync::Mutex};
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};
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
use wot_screenplay::Actor;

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
        let close = |target: api::Vector3| {
            (target.x - point.x).abs() < 4.0 && (point.z - target.z).abs() < 4.0
        };
        follow_aim(self.poses.own.as_mut().unwrap(), point);
        if close(self.poses.visible[1].position.unwrap()) {
            assert!(!self.aimed, "returned to the full-HP target");
            self.poses.visible[0].position.as_mut().unwrap().z = 150.0;
            return;
        }
        let target = self.poses.visible[0].position.unwrap();
        assert_eq!(target.z, 150.0, "aimed at an enemy beyond this gun's range");
        assert!(
            close(target),
            "expected the farther, lower-HP vehicle once it was within range: {point:?}"
        );
        self.aimed = true;
        self.reload_at.get_or_insert(self.poses.tick + 3);
    }
}

fn follow_aim(own: &mut api::Pose, point: api::Vector3) {
    let vector = |point: api::Vector3| glam::Vec3::new(point.x, point.y, point.z);
    let vehicle = range_vehicle(own.vehicle);
    let hull = glam::Quat::from_euler(glam::EulerRot::YXZ, own.yaw, own.pitch, own.roll);
    (own.gun_yaw, own.gun_pitch) = wot_shared_kernel::ballistics::gun_aim_angles(
        vector(point) - vector(own.position.unwrap()) - hull * vehicle.pivot,
        hull,
        vehicle.shot_position,
        own.gun_yaw,
        vehicle.ballistics.speed,
        vehicle.ballistics.gravity,
    );
}

struct RangeVehicle {
    stock: wot_resources::catalog::StockVehicle,
    shell: i32,
    pivot: glam::Vec3,
    shot_position: glam::Vec3,
    ballistics: wot_shared_kernel::ShellBallistics,
    range_metres: f32,
}

fn range_vehicle(bot_id: u32) -> &'static RangeVehicle {
    use wot_accounts::test_support::{GarageCatalog, garage_queries};
    static VEHICLES: LazyLock<[RangeVehicle; 2]> = LazyLock::new(|| {
        let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = wot_resources::ResourceBundle::open(std::path::Path::new(&path)).unwrap();
        let names = ["A01_T1_Cunningham", "A18_M41"];
        let keys = names.map(|name| format!("usa:{name}"));
        let garage = garage_queries(Arc::new(
            GarageCatalog::load(resources.clone(), &keys).unwrap(),
        ));
        names.map(|name| {
            let stock = resources.stock_vehicle("usa", name).unwrap();
            let compact =
                |id: u16, item| (i32::from(id) << 8) | (i32::from(stock.nation) << 4) | item;
            let shell = compact(stock.shells.first().unwrap().0, 10);
            let loadout =
                serde_json::from_value(serde_json::json!({ "vehicle": compact(stock.type_id, 1) }))
                    .unwrap();
            let equipped = garage
                .custom_battle_vehicle(&loadout, None)
                .unwrap()
                .unwrap();
            let ballistics = equipped.performance.gun.shell_ballistics[&shell];
            let range_metres =
                equipped.performance.gun.shell_ranges[&shell].min(ballistics.damage_limited_range);
            RangeVehicle {
                stock,
                shell,
                pivot: equipped.performance.turret_pivot.unwrap(),
                shot_position: equipped.performance.gun.shot_position.unwrap_or_default(),
                ballistics,
                range_metres,
            }
        })
    });
    &VEHICLES[usize::from(bot_id == 12)]
}

fn distant_target_z() -> f32 {
    range_vehicle(10)
        .range_metres
        .max(range_vehicle(12).range_metres)
        + 10.0
}

fn assignment(bot_id: u32) -> api::BattleStarted {
    let target = &range_vehicle(10).stock;
    let RangeVehicle { stock, shell, .. } = range_vehicle(bot_id);
    let shell = *shell;
    let compact = |id: u16, item| (i32::from(id) << 8) | (i32::from(stock.nation) << 4) | item;
    let roster = [(10, 1), (12, 1), (11, 2), (13, 2)]
        .into_iter()
        .map(|(vehicle, team)| api::RosterEntry {
            vehicle,
            vehicle_type_id: Some(i64::from(compact(range_vehicle(vehicle).stock.type_id, 1))),
            team,
            ready: true,
            ..Default::default()
        })
        .collect();
    api::BattleStarted {
        map_id: crate::training_room_flow::BATTLE_ARENA_TYPE,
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
                chassis: Some(compact(stock.chassis, 2)),
                turret: Some(compact(stock.turret, 3)),
                gun: Some(compact(stock.gun, 4)),
                ..Default::default()
            }),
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
        z: distant_target_z(),
        ..origin
    };
    let closer = api::Vector3 { z: 65.0, ..origin };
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

async fn start_collector() -> (Arc<Mutex<Exported>>, SocketAddr) {
    let exported = Arc::new(Mutex::new(Exported::default()));
    let collector = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let collector_address = collector.local_addr().unwrap();
    let router = axum::Router::new()
        .fallback(collect)
        .with_state(exported.clone());
    tokio::spawn(async move { axum::serve(collector, router).await.unwrap() });

    (exported, collector_address)
}

struct FiringObserver {
    fired: mpsc::Receiver<api::Seat>,
    connector: PackagedBot,
    exported: Arc<Mutex<Exported>>,
}

async fn wait_for_both_shots(observer: &mut FiringObserver) -> [api::Seat; 2] {
    let fired = &mut observer.fired;
    let mut seats = tokio::time::timeout(Duration::from_secs(30), async {
        [fired.recv().await.unwrap(), fired.recv().await.unwrap()]
    })
    .await
    .unwrap();
    seats.sort_by_key(|seat| seat.bot_id);
    seats
}

async fn await_export(observer: &mut FiringObserver) {
    // The firing range closes the stream after both shots. QuickyBaby flushes OTLP before exiting.
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(status) = observer.connector.child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("connector must finish exporting after the server closes the stream");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires WOT_QUICKYBABY_BIN and WOT_RESOURCE_DIR with Lakeville geometry"]
async fn packaged_quickybaby_teammates_focus_the_lower_hp_enemy_and_wait_for_reload() {
    use super::{Value, attribute, string_attribute, unsigned_attribute};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (observed, fired) = mpsc::channel(1);
    tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(BotConnectorServer::new(FiringRange(observed)))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    let (exported, collector_address) = start_collector().await;
    let mut referee = Actor::named("Firing range observer").who_can(FiringObserver {
        fired,
        connector: PackagedBot::start(address, Some(collector_address)),
        exported,
    });
    let seats = referee.attempts_to_async(wait_for_both_shots).await;
    assert_eq!(
        seats,
        [10, 12].map(|bot_id| api::Seat {
            battle_id: 1,
            bot_id
        })
    );
    referee.attempts_to_async(await_export).await;
    let exported = referee.asks(|observer| observer.exported.lock().unwrap());
    let spans = &exported.spans;
    let target = &range_vehicle(10).stock;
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
        let shell = u32::try_from(range_vehicle(seat.bot_id).shell).unwrap();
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
            attribute(&ammunition.attributes, "output.gun_geometry"),
            Some(&Value::BoolValue(true))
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
        for field in ["input.bot.gun_locked", "input.bot.aim_fixed"] {
            assert_eq!(
                attribute(&decision.attributes, field),
                Some(&Value::BoolValue(false))
            );
        }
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
