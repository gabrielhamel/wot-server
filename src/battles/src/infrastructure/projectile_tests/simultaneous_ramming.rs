use super::*;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn two_opponents_hitting_one_tank_on_the_same_substep_can_eliminate_both_teams() {
    let parameters = BattleParameters {
        gravity_mps2: 0.0,
        spotting_system: crate::domain::parameters::SpottingSystem::EveryoneVisible,
        ..Default::default()
    };
    let (id, mut battle, wire) = prepare_projectile_battle(&[1, 2, 2], parameters, None);
    battle.physics = physics::ArenaPhysics::new(
        &battle.ground,
        &battle.obstacles,
        [Vec2::splat(-100.0), Vec2::splat(100.0)],
        parameters,
    )
    .unwrap();
    for (peer, z) in [(SHOOTER, 0.0), (VICTIM, 6.0), (NEARBY_VICTIM, -6.0)] {
        let player = battle.players.get_mut(&peer).unwrap();
        let position = Vec3::new(0.0, 5.0, z);
        player.vehicle.position = position;
        player.vehicle.direction = Vec3::ZERO;
        player
            .tank
            .sync_physics(position, Vec3::ZERO, 0.0, 0.0, false);
    }
    for (peer, speed) in [(VICTIM, -15.0), (NEARBY_VICTIM, 15.0)] {
        battle
            .physics
            .seed_vehicle_velocity(&mut battle.players, peer, Vec3::Z * speed, 0.0);
    }
    let start = battle.started_at;
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: Default::default(),
        wire: Some(wire),
    };
    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("simultaneous_ramming")));
    tracing::subscriber::with_default(subscriber, || {
        for tick in 1..=8 {
            simulation.tick_with_delivery(&mut delivery, start + TICK * tick);
        }
    });
    let battle = &simulation.active[&id];
    assert_eq!(
        battle.round.outcome(),
        Some(RoundOutcome::Elimination(RoundWinner::Draw))
    );
    assert!(
        battle
            .players
            .values()
            .all(|p| p.tank.health == 0 && p.visible_health() == -2)
    );
    assert_eq!(delivery.ramming_effects.len(), 6);
    for entity in [12, 22, 32] {
        let notifications = delivery
            .ramming_health
            .iter()
            .filter(|(_, id, _)| *id == entity)
            .count();
        assert_eq!(notifications, 3, "each visible victim dies once");
    }
    drop(simulation);
    drop(delivery);
    let spans = exporter.get_finished_spans().unwrap();
    let impacts: Vec<_> = spans
        .iter()
        .filter(|s| s.name == "battles.ramming")
        .collect();
    assert_eq!(impacts.len(), 2);
    let finish = spans.iter().find(|s| s.name == "battles.period").unwrap();
    assert!(impacts.iter().all(|impact| {
        finish.parent_span_id == impact.span_context.span_id()
            || finish
                .links
                .iter()
                .any(|link| link.span_context == impact.span_context)
    }));
}
