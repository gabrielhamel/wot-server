use super::*;
use crate::application::{BattleParticipant, VehicleCommand, VehicleControl};
use delivery::QueuedDelivery;
use glam::Vec3Swizzles;
use projectile_tests::profile;
use wot_screenplay::Actor;

type LaunchArena = fn(u32) -> (u32, BattleSimulation);

fn arena_host() -> Actor<LaunchArena> {
    Actor::named("Arena host").who_can(prepare)
}

struct DriverSeat<'a> {
    battle: &'a mut Battle,
    driver: ParticipantId,
}

fn take_control(battle: &mut Battle, driver: ParticipantId) -> Actor<DriverSeat<'_>> {
    Actor::named("Test driver").who_can(DriverSeat { battle, driver })
}

fn drive_for(ticks: std::ops::RangeInclusive<u32>) -> impl FnOnce(&mut DriverSeat) {
    move |seat| {
        for tick in ticks {
            seat.battle.advance_world(0.1, f64::from(tick) / 10.0);
        }
    }
}

fn control(flags: u8) -> impl FnOnce(&mut DriverSeat) -> bool {
    move |seat| {
        seat.battle
            .players
            .get_mut(&seat.driver)
            .unwrap()
            .tank
            .drive(flags)
    }
}

fn set_velocity(velocity: Vec3, yaw_rate: f32) -> impl FnOnce(&mut DriverSeat) {
    move |seat| {
        seat.battle.physics.seed_vehicle_velocity(
            &mut seat.battle.players,
            seat.driver,
            velocity,
            yaw_rate,
        );
    }
}

fn vehicle_position(seat: &DriverSeat) -> Vec3 {
    seat.battle.players[&seat.driver].vehicle.position
}

fn prepare(count: u32) -> (u32, BattleSimulation) {
    prepare_on("47_canada_a", count)
}

fn prepare_on(geometry: &str, count: u32) -> (u32, BattleSimulation) {
    let resources = ResourceBundle::open(std::path::Path::new(
        &std::env::var_os("WOT_RESOURCE_DIR").expect("extracted resources"),
    ))
    .unwrap();
    let dispatch = Arc::new(ScriptDispatch::new(
        wot_platform::mercury::script::load(&resources).unwrap(),
    ));
    let mut runtime = BattleRuntime::load(dispatch, &resources).unwrap();
    let arena = runtime
        .maps
        .iter()
        .filter_map(|(id, map)| {
            map.as_ref()
                .filter(|map| map.geometry.ends_with(geometry))
                .map(|_| *id)
        })
        .min()
        .expect("Training arena in the extracted resource bundle");
    let BattlePreparation::Ready(prepared) = runtime
        .prepare(
            BattleLaunch {
                arena_type: arena,
                parameters: BattleParameters::default(),
                duration: Duration::from_secs(600),
                mode: BattleMode::Training,
                participants: (1..=count)
                    .map(|i| {
                        let mut vehicle = Entrant::sample().vehicle;
                        vehicle.performance = Some(profile());
                        BattleParticipant {
                            id: ParticipantId(u64::from(i)),
                            account_id: i64::from(i),
                            name: format!("Driver {i}"),
                            team: if i % 2 == 1 { 1 } else { 2 },
                            tactical_unit: None,
                            is_host: i == 1,
                            observer: false,
                            bot_behavior: None,
                            customization_display_type: 0,
                            vehicle,
                        }
                    })
                    .collect(),
            },
            (1..=count)
                .map(|i| BattleEntityIds {
                    avatar: 10 * i + 1,
                    vehicle: 10 * i + 2,
                    info: 10 * i + 3,
                })
                .collect(),
        )
        .unwrap()
    else {
        panic!("expected prepared arena")
    };
    let id = prepared.id;
    let mut simulation = BattleSimulation {
        active: Default::default(),
        engagements: Default::default(),
        wire: runtime.wire,
    };
    simulation.start(*prepared);
    let arena = simulation.active.get_mut(&id).unwrap();
    for player in arena.players.values_mut() {
        player.ready = true;
        player.entered = true;
    }
    arena.round.phase = RoundPhase::Battle;
    arena.round.deadline = arena.started_at + Duration::from_secs(600);
    (id, simulation)
}

fn place(player: &mut Participant, position: Vec3, yaw: f32) {
    player.tank.position = position;
    player.tank.yaw = yaw;
    let direction = Vec3::Z * yaw;
    player.tank.set_hull_tilt(direction);
    player.vehicle.position = position;
    player.vehicle.direction = direction;
}

fn drive(simulation: &mut BattleSimulation, delivery: &mut QueuedDelivery, id: u32, flags: u8) {
    simulation.vehicle_control_with_delivery(
        delivery,
        VehicleControl {
            participant: ParticipantId(u64::from(id)),
            entity_id: id * 10 + 1,
            method: "vehicle_moveWith".into(),
            argument_count: 1,
            command: VehicleCommand::Drive(flags),
        },
    );
}

mod acceptance {
    mod breakage;
    mod el_halluf;
    mod malinovka;
    mod obstacle_climb;
    mod pushing;
    mod westfield;
    use super::*;
    use crate::infrastructure::test_telemetry::*;

    use opentelemetry_sdk::trace::SpanData;

    fn child_of(child: &SpanData, parent: &SpanData) -> bool {
        child.parent_span_id == parent.span_context.span_id()
            && child.span_context.trace_id() == parent.span_context.trace_id()
    }

    fn has(span: &SpanData, key: &str, value: &str) -> bool {
        span.attributes
            .iter()
            .any(|a| a.key.as_str() == key && a.value.to_string() == value)
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR"]
    fn flat_ground_retains_acceleration_braking_and_pivots() {
        let (id, mut simulation) = prepare(2);
        let mut acceleration_distances = Vec::new();
        for material in [0, 2] {
            let battle = simulation.active.get_mut(&id).unwrap();
            battle.ground = Arc::new(terrain::Terrain::flat_with_material(material));
            battle.obstacles = obstacles::Scenery::default();
            battle.physics = physics::ArenaPhysics::new(
                &battle.ground,
                &battle.obstacles,
                battle.map.bounds,
                battle.parameters,
            )
            .unwrap();
            let id = ParticipantId(1);
            battle.players.get_mut(&ParticipantId(2)).unwrap().observer = true;
            let driver = battle.players.get_mut(&id).unwrap();
            let mut entrant = Entrant::sample();
            entrant.vehicle.performance = Some(profile());
            driver.tank = entrant.tank();
            place(driver, Vec3::ZERO, 0.0);
            let mut crew = take_control(battle, id);
            crew.attempts_to(drive_for(1..=10));
            crew.attempts_to(control(1));
            crew.attempts_to(drive_for(11..=30));
            let at_speed = crew.asks(vehicle_position).z;
            crew.attempts_to(control(64));
            crew.attempts_to(drive_for(31..=40));
            let stopped = crew.asks(vehicle_position);
            crew.attempts_to(control(8));
            crew.attempts_to(drive_for(41..=50));
            let player = &battle.players[&id];
            let braking = stopped.z - at_speed;
            let rotation = player.vehicle.direction.z;
            eprintln!(
                "material={material} acceleration distance={at_speed:.3} metres, braking distance={braking:.3} metres, pivot={rotation:.3} radians"
            );
            assert!(at_speed > 1.0 && braking >= 0.0 && rotation > 0.1);
            assert!(stopped.xz().distance(player.vehicle.position.xz()) < 0.35);
            let (expected_distance, expected_braking, expected_rotation) = if material == 0 {
                (8.54_f32, 0.95_f32, 0.91_f32)
            } else {
                (3.95, 0.29, 0.45)
            };
            assert!((at_speed - expected_distance).abs() < 0.25);
            assert!((braking - expected_braking).abs() < 0.15);
            assert!((rotation - expected_rotation).abs() < 0.10);
            acceleration_distances.push(at_speed);
        }
        assert!(acceleration_distances[0] > acceleration_distances[1]);
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with Serene Coast collision data"]
    fn serene_coast_bridge_and_underpass_replicate_the_solved_hulls() {
        let (id, mut simulation) = prepare(2);
        let battle = simulation.active.get_mut(&id).unwrap();
        // This bridge has a level channel and an opening between its piers 8 m from its midpoint.
        let center = Vec2::new(269.27103, -124.133965);
        let along = Vec2::new(0.57964814, 0.81486684);
        let across = Vec2::new(along.y, -along.x);
        let deck = -10.53;
        for (id, start, heading, on_deck) in [
            (1, center - along * 25.0, along, true),
            (2, center - along * 8.0 - across * 10.0, across, false),
        ] {
            let yaw = heading.x.atan2(heading.y);
            let player = battle.players.get_mut(&ParticipantId(id)).unwrap();
            let support = |point| {
                let floor = battle.ground.height_at(point).unwrap();
                let ceiling = if on_deck { deck + 0.5 } else { deck - 1.5 };
                battle
                    .obstacles
                    .support_height(point, floor, ceiling)
                    .unwrap_or(floor)
            };
            let (spawn, direction) = terrain::pose_from_samples(
                start,
                yaw,
                player.tank.collision_extents().0.xz(),
                support(start),
                support,
            );
            place(player, spawn, yaw);
            player.tank.set_hull_tilt(direction);
            player.vehicle.direction = direction;
        }
        let start = battle.started_at;
        let (outbox, mut rx) = tokio::sync::mpsc::channel(512);
        let mut delivery = QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
        let mut analyst = telemetry_analyst();
        let subscriber = analyst.attempts_to(listen_for("hull-physics"));
        let mut delivered = Vec::new();
        tracing::dispatcher::with_default(&subscriber, || {
            for tick in 1..=95 {
                if tick == 6 {
                    for participant in [1, 2] {
                        tracing::info_span!("game.command")
                            .in_scope(|| drive(&mut simulation, &mut delivery, participant, 1));
                    }
                }
                simulation.tick_with_delivery(&mut delivery, start + TICK * tick);
                while let Ok(message) = rx.try_recv() {
                    if let BattleOutput::Positions(snapshot) = message {
                        delivered.push(snapshot);
                    }
                }
            }
        });
        let players = &simulation.active[&id].players;
        let top = players[&ParticipantId(1)].vehicle.position;
        let below = players[&ParticipantId(2)].vehicle.position;
        eprintln!(
            "bridge final upper {top:?}, lower {below:?}; longitudinal progress {:.2}, perpendicular progress {:.2}",
            (top.xz() - center).dot(along),
            (below.xz() - center).dot(across)
        );
        assert!((top.xz() - center).dot(along) > 25.0);
        assert!((below.xz() - center).dot(across) > 6.5);
        for (entity, upper) in [(12, true), (22, false)] {
            let center = if upper { center } else { center - along * 8.0 };
            let pose = delivered
                .iter()
                .flat_map(|snap| &snap.vehicles)
                .filter(|v| v.entity_id == entity)
                .min_by(|a, b| {
                    a.position
                        .xz()
                        .distance_squared(center)
                        .total_cmp(&b.position.xz().distance_squared(center))
                })
                .unwrap()
                .position;
            eprintln!("center witness {entity} {pose:?}");
            assert!(pose.xz().distance(center) < 4.0);
            if upper {
                assert!((pose.y - deck).abs() < 0.8);
            } else {
                assert!(pose.y < deck - 2.0);
            }
        }
        assert!(
            delivered
                .last()
                .unwrap()
                .vehicles
                .iter()
                .any(|v| v.entity_id == 12 && v.position == top)
        );
        assert!(
            delivered
                .last()
                .unwrap()
                .vehicles
                .iter()
                .any(|v| v.entity_id == 22 && v.position == below)
        );
        drop(delivered);
        drop(simulation);
        analyst.attempts_to(flush);
        let spans = analyst.asks(finished_spans);
        for entity in ["12", "22"] {
            assert!(spans.iter().any(|motion| {
                motion.name == "battles.world_motion"
                    && motion.attributes.iter().any(|a| {
                        a.key.as_str() == "input.entity_id" && a.value.to_string() == entity
                    })
                    && spans.iter().any(|control| {
                        control.name == "battles.control"
                            && control.span_context.span_id() == motion.parent_span_id
                            && spans.iter().any(|command| {
                                command.name == "game.command"
                                    && command.span_context.span_id() == control.parent_span_id
                            })
                    })
                    && spans.iter().any(|response| {
                        response.name == "battles.replication"
                            && response.parent_span_id == motion.span_context.span_id()
                    })
            }));
        }
        assert!(spans.iter().any(|step| step.name == "battles.hull_physics"
            && step.attributes.iter().any(
                |a| a.key.as_str() == "output.physics.substeps" && a.value.to_string() == "6"
            )));
    }
}

#[test]
#[ignore = "Local release benchmark with WOT_RESOURCE_DIR"]
fn measure_thirty_driver_arena_ticks() {
    arena_host().attempts_to(benchmark_ticks(Deployment::AtSpawn));
}

#[test]
#[ignore = "Local release benchmark with WOT_RESOURCE_DIR"]
fn measure_thirty_dispersed_driver_arena_ticks() {
    arena_host().attempts_to(benchmark_ticks(Deployment::Dispersed));
}

enum Deployment {
    AtSpawn,
    Dispersed,
}

fn benchmark_ticks(deployment: Deployment) -> impl FnOnce(&mut LaunchArena) {
    move |launch| {
        let (id, mut simulation) = launch(30);
        let dispersed = matches!(deployment, Deployment::Dispersed);
        for player in simulation.active.get_mut(&id).unwrap().players.values_mut() {
            let vehicle = player.tank.performance.as_mut().unwrap();
            vehicle.turret_bounds = Some([Vec3::new(-1.0, 0.0, -1.25), Vec3::new(1.0, 1.0, 1.5)]);
        }
        if dispersed {
            let battle = simulation.active.get_mut(&id).unwrap();
            for i in 0..30 {
                let [min, max] = battle.map.bounds;
                let location = min
                    + (max - min)
                        * Vec2::new(((i % 6) as f32 + 0.5) / 6.0, ((i / 6) as f32 + 0.5) / 5.0);
                let yaw = if i % 2 == 0 { 0.7 } else { -0.7 };
                let (position, direction) = battle.ground.vehicle_pose(location, yaw).unwrap();
                let player = battle.players.get_mut(&ParticipantId(i + 1)).unwrap();
                place(player, position, yaw);
                player.tank.set_hull_tilt(direction);
                player.vehicle.direction = direction;
            }
        }
        let start = simulation.active[&id].started_at;
        let (outbox, mut rx) = tokio::sync::mpsc::channel(2048);
        let mut delivery = QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
        for id in 1..=30 {
            drive(&mut simulation, &mut delivery, id, 1);
        }
        let mut samples = Vec::new();
        let mut snapshots = 0;
        for tick in 1..=320 {
            if tick % 50 == 0 {
                for id in 1..=30 {
                    simulation.vehicle_control_with_delivery(
                        &mut delivery,
                        VehicleControl {
                            participant: ParticipantId(u64::from(id)),
                            entity_id: id * 10 + 1,
                            method: "vehicle_stopTrackingWithGun".into(),
                            argument_count: 2,
                            command: VehicleCommand::AimAngles {
                                yaw: if tick % 100 == 0 { 1.5 } else { -1.5 },
                                pitch: 0.0,
                            },
                        },
                    );
                    drive(
                        &mut simulation,
                        &mut delivery,
                        id,
                        if tick % 100 == 0 { 1 } else { 1 | 8 },
                    );
                }
            }
            let now = Instant::now();
            simulation.tick_with_delivery(&mut delivery, start + TICK * tick);
            if tick > 20 {
                samples.push(now.elapsed());
            }
            while let Ok(message) = rx.try_recv() {
                if let BattleOutput::Positions(snapshot) = message {
                    assert_eq!(snapshot.recipients.len(), 30);
                    snapshots += 1;
                }
            }
        }
        assert_eq!(snapshots, 320);
        samples.sort_unstable();
        eprintln!(
            "30 drivers, dispersed={dispersed}, {} arena ticks: p50 {:?}, p95 {:?}, max {:?}",
            samples.len(),
            samples[150],
            samples[284],
            samples.last().unwrap()
        );
    }
}
