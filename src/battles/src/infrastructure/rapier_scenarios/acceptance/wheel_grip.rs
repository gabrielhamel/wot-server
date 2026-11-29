use super::*;
use wot_shared_kernel::{Wheel, WheelDimensions};

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn wheeled_hull_slips_and_recovers_from_the_munich_impact_spin() {
    let (id, mut simulation) = prepare(2);
    let battle = simulation.active.get_mut(&id).unwrap();
    battle.ground = Arc::new(terrain::Terrain::flat_with_material(0));
    battle.obstacles = obstacles::Scenery::default();
    battle.physics = physics::ArenaPhysics::new(
        &battle.ground,
        &battle.obstacles,
        battle.map.bounds,
        battle.parameters,
    )
    .unwrap();
    let driver = ParticipantId(1);
    let player = battle.players.get_mut(&driver).unwrap();
    place(player, Vec3::ZERO, 0.0);
    let performance = player.tank.performance.as_mut().unwrap();
    performance.forward_speed = 22.0;
    performance.hull_traverse = 1.4;
    performance.mobility.turns_in_place = false;
    for x in [-1.25, 1.25] {
        for z in [-2.0_f32, -0.70474, 0.70474, 2.0] {
            performance.mobility.wheels.push(Wheel {
                center: Vec3::new(x, 0.59, z),
                dimensions: Some(WheelDimensions {
                    radius: 0.59,
                    width: 0.4,
                }),
                steering_limit: (z.abs() > 1.0).then_some(0.35),
            });
        }
    }
    place(
        battle.players.get_mut(&ParticipantId(2)).unwrap(),
        Vec3::X * 40.0,
        0.0,
    );
    let start = battle.started_at;
    let (outbox, mut messages) = tokio::sync::mpsc::channel(512);
    let mut delivery = QueuedDelivery {
        address: "127.0.0.1:0".parse().unwrap(),
        outbox,
    };
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("wheel-grip")));
    tracing::subscriber::with_default(subscriber, || {
        let battle = simulation.active.get_mut(&id).unwrap();
        battle
            .physics
            .seed_vehicle_velocity(&mut battle.players, driver, Vec3::Z * 17.1, -5.5);
        tracing::info_span!("game.command", input.flags = 1)
            .in_scope(|| drive(&mut simulation, &mut delivery, 1, 1));
        let mut swept = 0.0;
        let mut previous_yaw = 0.0;
        let mut recovered_pose = None;
        for tick in 1..=14 {
            simulation.tick_with_delivery(&mut delivery, start + TICK * tick);
            while let Ok(message) = messages.try_recv() {
                if let BattleOutput::Positions(snapshot) = message {
                    recovered_pose = snapshot
                        .vehicles
                        .into_iter()
                        .find(|vehicle| vehicle.entity_id == 12)
                        .map(|vehicle| (vehicle.position, vehicle.direction.z));
                }
            }
            let (_, yaw) = recovered_pose.unwrap();
            let delta: f32 = yaw - previous_yaw;
            swept += delta.sin().atan2(delta.cos()).abs();
            previous_yaw = yaw;
        }
        let position = recovered_pose.unwrap().0;
        let yaw_rate = simulation.active[&id].players[&driver]
            .tank
            .drive_readback()
            .2;
        eprintln!(
            "EBR impact recovery: yaw swept {swept:.2} rad, final yaw rate {yaw_rate:.2} rad/s, forward displacement {:.2} m",
            position.z,
        );
        assert!(
            swept < 1.8 && yaw_rate.abs() < 0.5 && position.z > 9.0,
            "yaw swept {swept} rad, final yaw rate {yaw_rate} rad/s and position {position:?}"
        );
        drive(&mut simulation, &mut delivery, 1, 1 | 8);
        for tick in 15..=22 {
            simulation.tick_with_delivery(&mut delivery, start + TICK * tick);
            while messages.try_recv().is_ok() {}
        }
        let yaw_change = simulation.active[&id].players[&driver].vehicle.direction.z - previous_yaw;
        assert!(
            yaw_change.sin() > 0.2,
            "right steering turned {yaw_change} rad"
        );
    });
    drop(messages);
    drop(simulation);
    let spans = exporter.get_finished_spans().unwrap();
    let command = spans.iter().find(|s| s.name == "game.command").unwrap();
    let drive = spans
        .iter()
        .find(|s| s.name == "battles.control" && child_of(s, command))
        .unwrap();
    assert!(spans.iter().any(|motion| {
        motion.name == "battles.world_motion"
            && child_of(motion, drive)
            && has(motion, "input.entity_id", "12")
            && has(motion, "output.world.planted", "true")
            && has(motion, "output.world.wheel_lateral_grip", "true")
            && spans.iter().any(|replication| {
                replication.name == "battles.replication"
                    && child_of(replication, motion)
                    && has(replication, "input.replication.kind", "position")
            })
    }));
}
