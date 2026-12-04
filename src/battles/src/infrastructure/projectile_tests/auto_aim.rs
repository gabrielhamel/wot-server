use super::*;
use crate::application::{VehicleCommand, VehicleControl};

fn command(
    battle: &mut Battle,
    delivery: &mut ImpactDelivery,
    wire: &ArenaWire,
    battle_id: u32,
    command: VehicleCommand,
) -> &'static str {
    let (method, argument_count) = match command {
        VehicleCommand::AutoAim { .. } => ("autoAim", 2),
        VehicleCommand::AimWorld(_) => ("vehicle_trackWorldPointWithGun", 1),
        _ => panic!("Expected an aiming command"),
    };
    battle.control(
        delivery,
        wire,
        battle_id,
        VehicleControl {
            participant: SHOOTER,
            entity_id: 11,
            method: Arc::from(method),
            argument_count,
            command,
        },
        battle.started_at,
        &tracing::Span::current(),
    )
}

fn lock(target: u32) -> VehicleCommand {
    VehicleCommand::AutoAim {
        target,
        magnetic: false,
    }
}

fn gun_yaw(battle: &mut Battle) -> f32 {
    let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
    tank.advance_gun(10.0);
    tank.gun_angles()[0]
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn auto_aim_follows_server_poses_and_resumes_manual_aim_after_unlock() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2, 2]);
    let mut delivery = ImpactDelivery::default();
    let shooter = battle.players.get_mut(&SHOOTER).unwrap();
    shooter
        .tank
        .performance
        .as_mut()
        .unwrap()
        .gun
        .base_dispersion_angle = Some(0.005);
    assert_eq!(
        command(&mut battle, &mut delivery, &wire, id, lock(22)),
        "locked"
    );
    assert_eq!(
        command(&mut battle, &mut delivery, &wire, id, lock(22)),
        "already_locked"
    );
    assert_eq!(
        command(
            &mut battle,
            &mut delivery,
            &wire,
            id,
            VehicleCommand::AimWorld(Vec3::new(-20.0, 0.0, 20.0))
        ),
        "auto_aim_active"
    );
    assert!((gun_yaw(&mut battle) - 2.0_f32.atan2(3.0)).abs() < 0.001);
    let now = battle.started_at;

    let origin = battle.players[&SHOOTER].tank.position;
    let victim = battle.players.get_mut(&VICTIM).unwrap();
    victim.tank.position = origin + Vec3::new(0.0, 0.0, 20.0);
    battle.refresh_auto_aim(&mut delivery, id, now);
    assert!(gun_yaw(&mut battle).abs() < 0.001);

    let next = battle.players.get_mut(&NEARBY_VICTIM).unwrap();
    next.tank.position = origin + Vec3::new(-10.0, 0.0, 20.0);
    assert_eq!(
        command(
            &mut battle,
            &mut delivery,
            &wire,
            id,
            VehicleCommand::AutoAim {
                target: 32,
                magnetic: true
            }
        ),
        "locked"
    );
    assert!((gun_yaw(&mut battle) - (-10.0_f32).atan2(20.0)).abs() < 0.001);
    assert_eq!(
        command(&mut battle, &mut delivery, &wire, id, lock(0)),
        "released"
    );
    assert_eq!(
        command(&mut battle, &mut delivery, &wire, id, lock(0)),
        "already_released"
    );
    assert_eq!(
        command(
            &mut battle,
            &mut delivery,
            &wire,
            id,
            VehicleCommand::AimWorld(origin + Vec3::new(20.0, 0.0, 20.0))
        ),
        "accepted"
    );
    assert!((gun_yaw(&mut battle) - std::f32::consts::FRAC_PI_4).abs() < 0.001);
    assert!(delivery.auto_aim_losses.is_empty());

    assert_eq!(
        command(&mut battle, &mut delivery, &wire, id, lock(22)),
        "locked"
    );
    battle.advance_vehicles(&mut delivery, &wire, id, now);
    let shooter = &battle.players[&SHOOTER];
    assert!(!shooter.server_marker && shooter.last_gun_marker.is_some());
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn auto_aim_rejects_invalid_targets_and_traces_lock_loss_through_delivery() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2, 2, 1]);
    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("auto-aim")));
    tracing::subscriber::with_default(subscriber, || {
        let request = tracing::info_span!("test.auto_aim_request");
        request.in_scope(|| {
            assert_eq!(
                command(&mut battle, &mut delivery, &wire, id, lock(12)),
                "invalid_target"
            );
            assert_eq!(
                command(&mut battle, &mut delivery, &wire, id, lock(42)),
                "invalid_target"
            );
            let viewer = battle.players.get_mut(&SHOOTER).unwrap();
            viewer.visible_vehicles.remove(&22);
            assert_eq!(
                command(&mut battle, &mut delivery, &wire, id, lock(22)),
                "target_unreachable"
            );
            let viewer = battle.players.get_mut(&SHOOTER).unwrap();
            viewer.visible_vehicles.insert(22);
            assert_eq!(
                command(
                    &mut battle,
                    &mut delivery,
                    &wire,
                    id,
                    VehicleCommand::AutoAim {
                        target: 22,
                        magnetic: true
                    }
                ),
                "locked"
            );
        });
        let viewer = battle.players.get_mut(&SHOOTER).unwrap();
        viewer.visible_vehicles.remove(&22);
        let now = battle.started_at;
        battle.refresh_auto_aim(&mut delivery, id, now);
        battle.refresh_auto_aim(&mut delivery, id, now);
        assert_eq!(
            delivery.auto_aim_losses,
            [(SHOOTER, 1), (SHOOTER, 1), (SHOOTER, 8), (SHOOTER, 8)]
        );
        delivery.reject_auto_aim_loss = Some(SHOOTER);
        assert_eq!(
            command(&mut battle, &mut delivery, &wire, id, lock(42)),
            "delivery_failed"
        );
        assert_eq!(delivery.disconnected, [SHOOTER]);
    });

    let spans = exporter.get_finished_spans().unwrap();
    let request = spans
        .iter()
        .find(|span| span.name == "test.auto_aim_request")
        .unwrap();
    let lock = spans
        .iter()
        .find(|span| span.name == "battles.auto_aim")
        .unwrap();
    let control = spans
        .iter()
        .find(|span| span.span_context.span_id() == lock.parent_span_id)
        .unwrap();
    let loss = spans
        .iter()
        .find(|span| span.parent_span_id == lock.span_context.span_id())
        .unwrap();
    assert_eq!(control.parent_span_id, request.span_context.span_id());
    assert_eq!(control.name, "battles.control");
    assert_eq!(loss.name, "battles.auto_aim_lost");
    assert!(spans.iter().any(|span| {
        span.name == "test.auto_aim_loss_delivery"
            && span.parent_span_id == loss.span_context.span_id()
    }));
    assert!(spans.iter().any(|span| {
        span.name == "battles.auto_aim_lost"
            && matches!(span.status, opentelemetry::trace::Status::Error { .. })
            && span.attributes.iter().any(|field| {
                field.key.as_str() == "output.outcome"
                    && field.value.to_string() == "delivery_failed"
            })
    }));
    for (span, name, value) in [
        (control, "input.target.entity_id", "22"),
        (control, "input.aim.magnetic", "true"),
        (control, "output.outcome", "locked"),
        (loss, "input.aim.loss_reason", "target_unreachable"),
        (loss, "output.outcome", "enqueued"),
    ] {
        assert!(
            span.attributes
                .iter()
                .any(|field| { field.key.as_str() == name && field.value.to_string() == value })
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn auto_aim_loss_distinguishes_the_players_kill_from_another_kill() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2, 2]);
    let mut delivery = ImpactDelivery::default();
    let now = battle.started_at;
    for (target, entity_id, attacker) in [(VICTIM, 22, 12), (NEARBY_VICTIM, 32, 27)] {
        assert_eq!(
            command(&mut battle, &mut delivery, &wire, id, lock(entity_id)),
            "locked"
        );
        let target = battle.players.get_mut(&target).unwrap();
        target.tank.health = 0;
        target.death = Some(vehicle_damage::VehicleDeath {
            victim: entity_id,
            attacker,
            reason: avatar::SHOT_ATTACK_REASON,
            hull_health: 0,
        });
        if entity_id == 32 {
            battle.round.phase = RoundPhase::Finished;
        }
        battle.refresh_auto_aim(&mut delivery, id, now);
    }
    assert_eq!(delivery.auto_aim_losses, [(SHOOTER, 2), (SHOOTER, 4)]);
}
