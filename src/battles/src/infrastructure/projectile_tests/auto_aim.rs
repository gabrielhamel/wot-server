use super::*;
use crate::application::{VehicleCommand, VehicleControl};

fn aim(command: VehicleCommand) -> impl FnOnce(&mut Arena) -> &'static str {
    move |arena| {
        let (method, argument_count) = match command {
            VehicleCommand::AutoAim { .. } => ("autoAim", 2),
            VehicleCommand::AimWorld(_) => ("vehicle_trackWorldPointWithGun", 1),
            _ => panic!("Expected an aiming command"),
        };
        arena.battle.control(
            arena.delivery,
            arena.wire,
            arena.id,
            VehicleControl {
                participant: SHOOTER,
                entity_id: 11,
                method: Arc::from(method),
                argument_count,
                command,
            },
            arena.battle.started_at,
            &tracing::Span::current(),
        )
    }
}

fn refresh_lock(now: Instant) -> impl FnOnce(&mut Arena) {
    move |arena| arena.battle.refresh_auto_aim(arena.delivery, arena.id, now)
}

fn lock(target: u32) -> VehicleCommand {
    VehicleCommand::AutoAim {
        target,
        magnetic: false,
    }
}

fn hide_from_shooter(vehicle: u32) -> impl FnOnce(&mut Arena) {
    move |arena| {
        let shooter = arena.battle.players.get_mut(&SHOOTER).unwrap();
        shooter.visible_vehicles.remove(&vehicle);
    }
}

fn reveal_to_shooter(vehicle: u32) -> impl FnOnce(&mut Arena) {
    move |arena| {
        let shooter = arena.battle.players.get_mut(&SHOOTER).unwrap();
        shooter.visible_vehicles.insert(vehicle);
    }
}

fn move_tank(peer: ParticipantId, position: Vec3) -> impl FnOnce(&mut Arena) {
    move |arena| {
        let player = arena.battle.players.get_mut(&peer).unwrap();
        player.tank.position = position;
    }
}

fn kill_target(target: ParticipantId, victim: u32, attacker: u32) -> impl FnOnce(&mut Arena) {
    move |arena| {
        let player = arena.battle.players.get_mut(&target).unwrap();
        player.tank.health = 0;
        player.death = Some(vehicle_damage::VehicleDeath {
            victim,
            attacker,
            reason: avatar::SHOT_ATTACK_REASON,
            hull_health: 0,
        });
    }
}

fn settle_gun(arena: &mut Arena) -> f32 {
    let tank = &mut arena.battle.players.get_mut(&SHOOTER).unwrap().tank;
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
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    assert_eq!(official.attempts_to(aim(lock(22))), "locked");
    assert_eq!(official.attempts_to(aim(lock(22))), "already_locked");
    assert_eq!(
        official.attempts_to(aim(VehicleCommand::AimWorld(Vec3::new(-20.0, 0.0, 20.0)))),
        "auto_aim_active"
    );
    assert!((official.attempts_to(settle_gun) - 2.0_f32.atan2(3.0)).abs() < 0.001);
    let now = official.asks(battle_start);

    let origin = official.asks(|arena| arena.battle.players[&SHOOTER].tank.position);
    official.attempts_to(move_tank(VICTIM, origin + Vec3::new(0.0, 0.0, 20.0)));
    official.attempts_to(refresh_lock(now));
    assert!(official.attempts_to(settle_gun).abs() < 0.001);

    official.attempts_to(move_tank(
        NEARBY_VICTIM,
        origin + Vec3::new(-10.0, 0.0, 20.0),
    ));
    assert_eq!(
        official.attempts_to(aim(VehicleCommand::AutoAim {
            target: 32,
            magnetic: true
        })),
        "locked"
    );
    assert!((official.attempts_to(settle_gun) - (-10.0_f32).atan2(20.0)).abs() < 0.001);
    assert_eq!(official.attempts_to(aim(lock(0))), "released");
    assert_eq!(official.attempts_to(aim(lock(0))), "already_released");
    assert_eq!(
        official.attempts_to(aim(VehicleCommand::AimWorld(
            origin + Vec3::new(20.0, 0.0, 20.0)
        ))),
        "accepted"
    );
    assert!((official.attempts_to(settle_gun) - std::f32::consts::FRAC_PI_4).abs() < 0.001);
    assert!(official.asks(feedback).auto_aim_losses.is_empty());

    assert_eq!(official.attempts_to(aim(lock(22))), "locked");
    battle.advance_vehicles(&mut delivery, &wire, id, now);
    let shooter = &battle.players[&SHOOTER];
    assert!(!shooter.server_marker && shooter.last_gun_marker.is_some());
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn auto_aim_rejects_invalid_targets_and_traces_lock_loss_through_delivery() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2, 2, 1]);
    let mut delivery = ImpactDelivery::default();
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    let mut analyst = telemetry_analyst();
    let subscriber = analyst.attempts_to(listen_for("auto-aim"));
    tracing::dispatcher::with_default(&subscriber, || {
        let request = tracing::info_span!("test.auto_aim_request");
        request.in_scope(|| {
            assert_eq!(official.attempts_to(aim(lock(12))), "invalid_target");
            assert_eq!(official.attempts_to(aim(lock(42))), "invalid_target");
            official.attempts_to(hide_from_shooter(22));
            assert_eq!(official.attempts_to(aim(lock(22))), "target_unreachable");
            official.attempts_to(reveal_to_shooter(22));
            assert_eq!(
                official.attempts_to(aim(VehicleCommand::AutoAim {
                    target: 22,
                    magnetic: true
                })),
                "locked"
            );
        });
        official.attempts_to(hide_from_shooter(22));
        let now = official.asks(battle_start);
        official.attempts_to(refresh_lock(now));
        official.attempts_to(refresh_lock(now));
        assert_eq!(
            official.asks(feedback).auto_aim_losses,
            [(SHOOTER, 1), (SHOOTER, 1), (SHOOTER, 8), (SHOOTER, 8)]
        );
        official.ability_mut().delivery.reject_auto_aim_loss = Some(SHOOTER);
        assert_eq!(official.attempts_to(aim(lock(42))), "delivery_failed");
        assert_eq!(official.asks(feedback).disconnected, [SHOOTER]);
    });

    let spans = analyst.asks(finished_spans);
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
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    let now = official.asks(battle_start);
    for (target, entity_id, attacker) in [(VICTIM, 22, 12), (NEARBY_VICTIM, 32, 27)] {
        assert_eq!(official.attempts_to(aim(lock(entity_id))), "locked");
        official.attempts_to(kill_target(target, entity_id, attacker));
        if entity_id == 32 {
            official.ability_mut().battle.round.phase = RoundPhase::Finished;
        }
        official.attempts_to(refresh_lock(now));
    }
    assert_eq!(
        official.asks(feedback).auto_aim_losses,
        [(SHOOTER, 2), (SHOOTER, 4)]
    );
}
