use super::*;
use crate::infrastructure::telemetry::capture::{attribute, trace_capture};
use clap::Parser;
use opentelemetry_sdk::trace::SpanData;
use std::{path::Path, sync::LazyLock, time::Duration};
use wot_client as api;
use wot_screenplay::Actor;

const LAKEVILLE: i32 = (1 << 16) | 5;

fn full_bundle() -> ResourceBundle {
    ResourceBundle::open(Path::new(&std::env::var_os("WOT_RESOURCE_DIR").unwrap())).unwrap()
}

fn settings() -> Settings {
    crate::Options::parse_from(["bot-quickybaby"])
        .settings
        .into()
}

struct RangeSeat {
    seat: Seat,
    state: api::State,
    poses: api::Poses,
    reload_at: Option<u32>,
    aimed: bool,
    fired: bool,
    sender: Commands,
    actions: mpsc::Receiver<(Span, Action)>,
}

impl RangeSeat {
    fn new(bot_id: u32) -> Self {
        Self::with_state(
            bot_id,
            assignment(bot_id).state.unwrap(),
            aligned_poses(bot_id),
        )
    }

    fn with_state(bot_id: u32, state: api::State, poses: api::Poses) -> Self {
        let (sender, actions) = mpsc::channel(16);
        Self {
            seat: Seat {
                battle_id: 1,
                bot_id,
            },
            state,
            poses,
            reload_at: None,
            aimed: false,
            fired: false,
            sender,
            actions,
        }
    }

    async fn emit(&self, arena: &mut Arena<'_>, message: Message) {
        arena
            .observe(
                Event {
                    seat: self.seat,
                    message,
                },
                &self.sender,
            )
            .await;
    }

    async fn update(&self, arena: &mut Arena<'_>) {
        self.emit(
            arena,
            Message::StateChanged(api::StateChanged {
                tick: self.poses.tick,
                state: Some(self.state.clone()),
            }),
        )
        .await;
    }

    async fn pose(&mut self, arena: &mut Arena<'_>) {
        self.poses.tick += 1;
        if self.reload_at == Some(self.poses.tick) {
            let own = self.state.own.as_mut().unwrap();
            own.shells
                .iter_mut()
                .find(|round| round.shell == own.selected_shell)
                .unwrap()
                .loaded = 1;
            self.update(arena).await;
        }
        self.emit(arena, Message::Poses(self.poses.clone())).await;
    }

    async fn take_turn(&mut self, arena: &mut Arena<'_>) {
        self.pose(arena).await;
        let mut arcade_aim = None;
        while let Ok((_, action)) = self.actions.try_recv() {
            match action {
                Action::AimStrategic { point, zoom } => {
                    assert_eq!(self.seat.bot_id, 12);
                    assert_eq!(zoom, 40);
                    self.aim_at(point);
                }
                Action::AimWorld(point) => {
                    assert_eq!(self.seat.bot_id, 10);
                    arcade_aim = Some(point);
                    self.aim_at(point);
                }
                Action::RemoteCamera { point, zoom, mode } => {
                    assert_eq!((zoom, mode), (12, 0));
                    if let Some(aim) = arcade_aim.take() {
                        assert_eq!(point, aim);
                    }
                }
                Action::Fire => {
                    assert!(
                        self.aimed && self.reload_at.is_some_and(|at| self.poses.tick >= at),
                        "connector fired before the loaded-shell observation"
                    );
                    self.fired = true;
                    self.emit(arena, Message::Fired).await;
                }
                _ => {}
            }
        }
        assert!(arcade_aim.is_none(), "observer did not receive normal aim");
    }

    fn aim_at(&mut self, point: Vec3) {
        let close =
            |target: Vec3| (target.x - point.x).abs() < 4.0 && (point.z - target.z).abs() < 4.0;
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

fn follow_aim(own: &mut api::Pose, point: Vec3) {
    let vehicle = range_vehicle(own.vehicle);
    let hull = glam::Quat::from_euler(glam::EulerRot::YXZ, own.yaw, own.pitch, own.roll);
    (own.gun_yaw, own.gun_pitch) = wot_shared_kernel::ballistics::gun_aim_angles(
        point - own.position.unwrap() - hull * vehicle.pivot,
        hull,
        vehicle.shot_position,
        own.gun_yaw,
        vehicle.ballistics.speed_mps,
        vehicle.ballistics.gravity_mps2,
    );
}

struct RangeVehicle {
    stock: wot_resources::catalog::StockVehicle,
    shell: i32,
    pivot: glam::Vec3,
    shot_position: glam::Vec3,
    ballistics: crate::domain::ShellRange,
}

fn range_vehicle(bot_id: u32) -> &'static RangeVehicle {
    static VEHICLES: LazyLock<[RangeVehicle; 2]> = LazyLock::new(|| {
        let resources = full_bundle();
        let models = CombatModels::load(&resources).unwrap();
        ["A01_T1_Cunningham", "A18_M41"].map(|name| {
            let stock = resources.stock_vehicle("usa", name).unwrap();
            let compact =
                |id: u16, item| (i32::from(id) << 8) | (i32::from(stock.nation) << 4) | item;
            let shell = compact(stock.shells.first().unwrap().0, 10);
            let loadout = EquippedVehicle::from_loadout(&equipment(&stock))
                .unwrap()
                .read(&resources, &models)
                .unwrap();
            let ballistics = loadout
                .shell_ranges
                .iter()
                .find(|round| round.shell == shell)
                .unwrap()
                .clone();
            RangeVehicle {
                stock,
                shell,
                pivot: loadout.gun_pivot.unwrap(),
                shot_position: loadout.shot_position.unwrap(),
                ballistics,
            }
        })
    });
    &VEHICLES[usize::from(bot_id == 12)]
}

fn equipment(stock: &wot_resources::catalog::StockVehicle) -> api::Loadout {
    let compact = |id: u16, item| (i32::from(id) << 8) | (i32::from(stock.nation) << 4) | item;
    api::Loadout {
        vehicle_type_id: Some(i64::from(compact(stock.type_id, 1))),
        fittings: Some(api::InstalledFittings {
            chassis: Some(compact(stock.chassis, 2)),
            turret: Some(compact(stock.turret, 3)),
            gun: Some(compact(stock.gun, 4)),
        }),
    }
}

fn distant_target_z() -> f32 {
    range_vehicle(10)
        .ballistics
        .metres
        .max(range_vehicle(12).ballistics.metres)
        + 10.0
}

fn assignment(bot_id: u32) -> api::BattleStarted {
    static OBSERVER: LazyLock<i64> = LazyLock::new(|| {
        let resources = full_bundle();
        let (_, id) = resources
            .vehicle_catalog_with_id("ussr", "Observer")
            .unwrap();
        (id << 8) | 1
    });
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
        .chain([api::RosterEntry {
            vehicle: 14,
            vehicle_type_id: Some(*OBSERVER),
            team: 1,
            ready: true,
            ..Default::default()
        }])
        .collect();
    api::BattleStarted {
        map_id: LAKEVILLE,
        state: Some(api::State {
            phase: api::RoundPhase::Active,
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
                        nation: target.nation,
                        type_id: target.type_id,
                        chassis: target.chassis,
                        turret: target.turret,
                        gun: target.gun,
                    }),
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        }),
        loadout: Some(equipment(stock)),
        ..Default::default()
    }
}

fn aligned_poses(bot_id: u32) -> api::Poses {
    let origin = Vec3 {
        x: if bot_id == 10 { -5.0 } else { 5.0 },
        y: 1000.0,
        z: 0.0,
    };
    let target = Vec3 {
        x: 0.0,
        z: distant_target_z(),
        ..origin
    };
    let closer = Vec3 { z: 65.0, ..origin };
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

#[tokio::test]
#[ignore = "Requires WOT_RESOURCE_DIR with Lakeville geometry"]
async fn teammates_focus_the_lower_hp_enemy_and_wait_for_reload() {
    let (_provider, exporter, _guard) = trace_capture();
    let metrics = Metrics::new(&opentelemetry::global::meter("test"));
    let arena = Arena::load(full_bundle(), settings(), &metrics)
        .await
        .unwrap();
    let mut referee = Actor::named("Firing range observer").who_can(arena);
    let mut seats = [10, 12].map(RangeSeat::new);
    for driver in &seats {
        referee
            .attempts_to_async(async |arena| {
                driver
                    .emit(
                        arena,
                        Message::BattleStarted(assignment(driver.seat.bot_id)),
                    )
                    .await
            })
            .await;
    }
    tokio::time::timeout(Duration::from_secs(30), async {
        while seats.iter().any(|driver| !driver.fired) {
            for driver in seats.iter_mut().filter(|driver| !driver.fired) {
                referee
                    .attempts_to_async(async |arena| driver.take_turn(arena).await)
                    .await;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("both clients must fire after observing reload");

    let target = &range_vehicle(10).stock;
    let spans = exporter.get_finished_spans().unwrap();
    let models: Vec<_> = spans
        .iter()
        .filter(|span| span.name == "bot.load_visible_model")
        .collect();
    assert_eq!(models.len(), 1, "both clients share one model");
    let model = models[0];
    for (field, value) in [
        ("input.vehicle.nation", u16::from(target.nation)),
        ("input.vehicle.type_id", target.type_id),
        ("input.vehicle.chassis_id", target.chassis),
        ("input.vehicle.turret_id", target.turret),
        ("input.vehicle.gun_id", target.gun),
    ] {
        assert_eq!(attribute(model, field), Some(value.to_string()), "{field}");
    }
    assert_eq!(
        attribute(model, "output.outcome").as_deref(),
        Some("loaded")
    );
    for driver in seats {
        let seat = driver.seat;
        let own =
            |span: &SpanData| attribute(span, "input.entity_id") == Some(seat.bot_id.to_string());
        let ammunition = spans
            .iter()
            .find(|span| span.name == "bot.load_ammunition" && own(span))
            .unwrap();
        assert_eq!(
            attribute(ammunition, "output.gun_geometry").as_deref(),
            Some("true")
        );
        assert_eq!(
            attribute(ammunition, "output.shells.count").as_deref(),
            Some("1")
        );
        assert_eq!(
            attribute(ammunition, "output.outcome").as_deref(),
            Some("loaded")
        );
        let fire = spans
            .iter()
            .find(|span| {
                span.name == "bot.command.send"
                    && own(span)
                    && attribute(span, "input.command.kind").as_deref() == Some("fire")
            })
            .unwrap();
        let decision = spans
            .iter()
            .find(|span| span.span_context.span_id() == fire.parent_span_id)
            .unwrap();
        assert_eq!(decision.name, "bot.decide");
        assert_eq!(
            decision.span_context.trace_id(),
            fire.span_context.trace_id()
        );
        assert_eq!(
            attribute(decision, "input.bot.artillery"),
            Some((seat.bot_id == 12).to_string())
        );
        for field in ["input.bot.gun_locked", "input.bot.aim_fixed"] {
            assert_eq!(attribute(decision, field).as_deref(), Some("false"));
        }
        assert_eq!(
            attribute(decision, "output.target.entity_id").as_deref(),
            Some("11")
        );
        assert_eq!(
            attribute(decision, "output.shell.compact_descr"),
            Some(range_vehicle(seat.bot_id).shell.to_string())
        );
        assert!(attribute(decision, "output.bot.shot_intent").is_some());
    }
}

#[path = "cover.rs"]
mod cover;
