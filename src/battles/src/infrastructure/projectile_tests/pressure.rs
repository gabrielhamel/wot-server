use super::*;

fn stack(
    friendly_fire: bool,
    bottom_hp: i16,
) -> impl FnOnce(&mut &[u8]) -> (Battle, ImpactDelivery) {
    move |&mut teams| {
        let parameters = BattleParameters {
            spotting_system: crate::domain::parameters::SpottingSystem::EveryoneVisible,
            ramming_damage_per_kilojoule: 0.0,
            pressure_damage_per_kns: 0.1,
            friendly_fire,
            ..Default::default()
        };
        let (id, mut battle, wire) = prepare_projectile_battle(teams, parameters, None);
        battle.physics = physics::ArenaPhysics::new(
            &battle.ground,
            &battle.obstacles,
            [Vec2::splat(-100.0), Vec2::splat(100.0)],
            parameters,
        )
        .unwrap();
        for (&peer, player) in &mut battle.players {
            let position = match peer {
                SHOOTER => Vec3::Y * 0.1,
                VICTIM => Vec3::Y * 3.0,
                _ => Vec3::X * (peer.0 as f32 * 15.0),
            };
            let performance = player.tank.performance.as_mut().unwrap();
            for track in crate::domain::devices::TRACKS {
                performance.device_health.insert(
                    track,
                    wot_shared_kernel::DeviceHealth {
                        maximum: 12,
                        repaired: 5,
                        repair_seconds: 30.0,
                        fire_chance: 0.0,
                    },
                );
            }
            player.tank.health = if peer == SHOOTER { bottom_hp } else { 100 };
            player.vehicle.position = position;
            player.vehicle.direction = Vec3::ZERO;
            player
                .tank
                .sync_physics(position, Vec3::ZERO, 0.0, 0.0, false);
        }
        let started = battle.started_at;
        let mut simulation = BattleSimulation {
            active: [(id, battle)].into(),
            engagements: [(VICTIM, id)].into(),
            wire: Some(wire),
        };
        let mut delivery = ImpactDelivery::default();
        for tick in 1..=60 {
            simulation.tick_with_delivery(&mut delivery, started + TICK * tick);
        }
        (simulation.active.remove(&id).unwrap(), delivery)
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn stacked_enemies_lose_equal_hp_and_the_survivor_takes_world_damage_on_the_wreck() {
    let mut analyst = telemetry_analyst();
    let subscriber = analyst.attempts_to(listen_for("pressure"));
    let _untraced = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _subscriber = tracing::dispatcher::set_default(&subscriber);
    let (battle, delivery) = host(&[1, 2, 1, 2]).attempts_to(stack(false, 50));
    assert_eq!(battle.players[&SHOOTER].death.unwrap().attacker, 22);
    assert_eq!(battle.players[&VICTIM].death.unwrap().attacker, 22);
    assert_eq!(
        battle.players[&VICTIM].death.unwrap().reason,
        avatar::WORLD_COLLISION_ATTACK_REASON
    );
    let hp_losses = |entity, opponent| {
        delivery
            .ramming_health
            .iter()
            .filter(|(peer, victim, _)| *peer == VICTIM && *victim == entity)
            .filter_map(|(_, _, args)| match args.as_slice() {
                [
                    ScriptValue::Int16(new),
                    ScriptValue::Int16(old),
                    ScriptValue::Int32(attacker),
                    ..,
                ] if *new > 0 => {
                    assert_eq!(*attacker, opponent);
                    Some(old - new)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let losses = hp_losses(12, 22);
    assert!(losses.len() >= 2);
    assert_eq!(losses, hp_losses(22, 12));
    let wreck_hits: Vec<_> = delivery
        .fall_health
        .iter()
        .filter(|(peer, _, _)| *peer == VICTIM)
        .collect();
    assert!(wreck_hits.len() >= 2);
    assert!(
        wreck_hits
            .iter()
            .all(|(_, entity, args)| *entity == 22 && args[2] == ScriptValue::Int32(22))
    );
    assert_eq!(wreck_hits.last().unwrap().2[0], ScriptValue::Int16(-2));

    let critical = |seat, event_type, opponent| {
        delivery.feedback_events.iter().any(|(peer, event)| {
            *peer == seat
                && event.eventType == event_type
                && event.targetID.0 == opponent
                && ((event.details >> 16) & 255) == 2
                && ((event.details >> 24) & 65535) > 0
        })
    };
    assert!(critical(SHOOTER, 9, 22) && critical(VICTIM, 6, 12));
    assert!(
        delivery
            .feedback_events
            .iter()
            .all(|(seat, _)| [SHOOTER, VICTIM].contains(seat))
    );
    drop(battle);
    let spans = analyst.asks(finished_spans);
    let loads: Vec<_> = spans
        .iter()
        .filter(|s| {
            s.name == "battles.ramming"
                && s.attributes
                    .iter()
                    .any(|a| a.key.as_str() == "input.ramming.pressure_impulse_kns")
        })
        .collect();
    assert!(!loads.is_empty());
    assert!(loads.iter().any(|load| {
        spans.iter().any(|s| {
            s.name == "battles.world_motion" && s.span_context.span_id() == load.parent_span_id
        })
    }));
    assert!(loads.iter().any(|load| spans.iter().any(
        |s| s.name == "test.health_delivery" && s.parent_span_id == load.span_context.span_id()
    )));
    assert!(loads.iter().all(|load| {
        !spans.iter().any(|s| {
            s.name == "test.ramming_effect_delivery"
                && s.parent_span_id == load.span_context.span_id()
        })
    }));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn stacked_teammates_follow_the_battle_friendly_fire_setting() {
    let (_, protected) = host(&[1, 1, 2]).attempts_to(stack(false, 50));
    assert!(protected.ramming_health.is_empty() && protected.fall_health.is_empty());
    let (_, enabled) = host(&[1, 1, 2]).attempts_to(stack(true, 50));
    assert!(!enabled.ramming_health.is_empty() && !enabled.fall_health.is_empty());
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn pressure_on_an_allied_wreck_is_a_self_attributed_world_collision() {
    let (_, delivery) = host(&[1, 1, 2, 1]).attempts_to(stack(false, 0));
    assert!(delivery.ramming_health.is_empty());
    assert!(!delivery.fall_health.is_empty());
    assert!(
        delivery
            .fall_health
            .iter()
            .all(|(_, entity, args)| { *entity == 22 && args[2] == ScriptValue::Int32(22) })
    );
}
