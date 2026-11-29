use super::*;
use crate::application::{VehicleCommand, VehicleControl};

fn drop_vehicle(
    height: f32,
    damage_enabled: bool,
    roof_down: bool,
    reject: Option<ParticipantId>,
) -> (Battle, ImpactDelivery) {
    let parameters = BattleParameters {
        spotting_system: crate::domain::parameters::SpottingSystem::EveryoneVisible,
        fall_damage_scale: if damage_enabled { 0.12 } else { 0.0 },
        ..Default::default()
    };
    let (id, mut battle, wire) = prepare_projectile_battle(&[1, 2], parameters, false);
    battle.physics = physics::ArenaPhysics::new(
        &battle.ground,
        &battle.obstacles,
        [Vec2::splat(-300.0), Vec2::splat(300.0)],
        parameters,
    )
    .unwrap();
    for (peer, position) in [
        (SHOOTER, Vec3::new(0.0, height, 0.0)),
        (VICTIM, Vec3::X * 100.0),
    ] {
        let player = battle.players.get_mut(&peer).unwrap();
        player.vehicle.position = position;
        let direction = if peer == SHOOTER && roof_down {
            Vec3::X * std::f32::consts::PI
        } else {
            Vec3::ZERO
        };
        player.vehicle.direction = direction;
        player
            .tank
            .sync_physics(position, direction, 0.0, 0.0, false);
    }
    battle
        .physics
        .seed_vehicle_velocity(&mut battle.players, SHOOTER, Vec3::Z * 5.0, 0.0);
    let start = battle.started_at;
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id)].into(),
        wire: Some(wire),
    };
    let mut delivery = ImpactDelivery {
        reject_fall_health: reject,
        ..Default::default()
    };
    tracing::info_span!("test.fall_drive").in_scope(|| {
        simulation.vehicle_control_with_delivery(
            &mut delivery,
            VehicleControl {
                participant: SHOOTER,
                entity_id: 11,
                method: "vehicle_moveWith".into(),
                argument_count: 1,
                command: VehicleCommand::Drive(1),
            },
        );
    });
    for tick in 1..=60 {
        simulation.tick_with_delivery(&mut delivery, start + TICK * tick);
        if tick == 5 {
            simulation.vehicle_control_with_delivery(
                &mut delivery,
                VehicleControl {
                    participant: SHOOTER,
                    entity_id: 11,
                    method: "vehicle_moveWith".into(),
                    argument_count: 1,
                    command: VehicleCommand::Drive(0),
                },
            );
        }
    }
    (simulation.active.remove(&id).unwrap(), delivery)
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn cliff_landing_deals_damage_once_and_keeps_the_takeoff_trace() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("fall")));
    tracing::subscriber::with_default(subscriber, || {
        let (battle, delivery) = drop_vehicle(24.0, true, false, Some(VICTIM));
        let health = battle.players[&SHOOTER].tank.health;
        assert!(
            (35..75).contains(&health),
            "unexpected HP after landing: {health}"
        );
        assert_eq!(battle.result, None);
        assert_eq!(delivery.disconnected, [VICTIM]);
        assert_eq!(
            delivery.fall_health,
            [(
                SHOOTER,
                12,
                vec![
                    ScriptValue::Int16(health),
                    ScriptValue::Int16(100),
                    ScriptValue::Int32(12),
                    ScriptValue::UInt8(3),
                    ScriptValue::Int8(-1)
                ]
            )]
        );
    });
    let spans = exporter.get_finished_spans().unwrap();
    let fall = spans
        .iter()
        .find(|span| span.name == "battles.fall_damage")
        .unwrap();
    assert!(matches!(
        fall.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    assert!(
        fall.attributes
            .iter()
            .any(|field| field.key.as_str() == "output.outcome"
                && field.value.to_string() == "delivery_failed")
    );
    assert!(spans.iter().any(|span| span.name == "test.fall_drive"
        && span.span_context.trace_id() == fall.span_context.trace_id()));
    assert!(spans.iter().any(|span| span.name == "test.health_delivery"
        && span.parent_span_id == fall.span_context.span_id()));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn small_and_disabled_landings_are_harmless_and_lethal_landings_end_the_round() {
    for (height, enabled) in [(1.0, true), (60.0, false)] {
        let (battle, delivery) = drop_vehicle(height, enabled, false, None);
        assert_eq!(battle.players[&SHOOTER].tank.health, 100);
        assert!(delivery.fall_health.is_empty());
    }
    for roof_down in [false, true] {
        let (battle, delivery) = drop_vehicle(60.0, true, roof_down, None);
        assert_eq!(battle.players[&SHOOTER].tank.health, 0);
        assert_eq!(battle.players[&SHOOTER].visible_health(), -2);
        assert_eq!(battle.result, Some((2, ELIMINATION)));
        assert_eq!(delivery.fall_health.len(), 2);
        assert!(
            delivery
                .fall_health
                .iter()
                .all(|(_, _, args)| args.first() == Some(&ScriptValue::Int16(-2)))
        );
    }
}
