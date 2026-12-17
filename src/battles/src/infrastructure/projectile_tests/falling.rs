use super::*;
use crate::application::{VehicleCommand, VehicleControl};
use wot_shared_kernel::{ArmorDevice, Device, DeviceHealth};

fn drop_vehicle(
    height: f32,
    damage_enabled: bool,
    roof_down: bool,
    reject: Option<ParticipantId>,
) -> impl FnOnce(&mut &[u8]) -> (Battle, ImpactDelivery, Arc<ArenaWire>) {
    move |&mut teams| {
        let parameters = BattleParameters {
            spotting_system: crate::domain::parameters::SpottingSystem::EveryoneVisible,
            fall_damage_scale: if damage_enabled { 0.12 } else { 0.0 },
            ..Default::default()
        };
        let (id, mut battle, wire) = prepare_projectile_battle(teams, parameters, None);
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
        let player = battle.players.get_mut(&SHOOTER).unwrap();
        let profile = player.tank.performance.as_mut().unwrap();
        for device in [Device::TrackLeft, Device::TrackRight, Device::Gun] {
            profile.device_health.insert(
                device,
                DeviceHealth {
                    maximum: 10,
                    repaired: 5,
                    repair_seconds: 15.0,
                    fire_chance: 0.0,
                },
            );
        }
        let hull = profile.armor[1].as_mut().unwrap();
        let mut crew = hull.mesh.triangles[0];
        crew.plate.device = Some(ArmorDevice {
            device: Device::Crew(*wire.crew_extras.keys().min().unwrap()),
            can_ignite_engine: false,
            projectile_chance: 0.0,
            explosion_chance: 0.0,
            health: None,
        });
        Arc::get_mut(&mut hull.mesh).unwrap().triangles.push(crew);
        player.impact_armor = crate::domain::armor::ImpactArmor::prepare(Some(profile));
        battle
            .physics
            .seed_vehicle_velocity(&mut battle.players, SHOOTER, Vec3::Z * 5.0, 0.0);
        let start = battle.started_at;
        let mut simulation = BattleSimulation {
            active: [(id, battle)].into(),
            engagements: [(SHOOTER, id)].into(),
            wire: Some(wire.clone()),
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
        (simulation.active.remove(&id).unwrap(), delivery, wire)
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn cliff_landing_deals_damage_once_and_keeps_the_takeoff_trace() {
    let mut analyst = telemetry_analyst();
    let subscriber = analyst.attempts_to(listen_for("fall"));
    // Sibling tests use the same callsites without a subscriber. Keep both dispatchers
    // registered so first use on another thread cannot cache them as disabled.
    let _untraced = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    tracing::dispatcher::with_default(&subscriber, || {
        let (mut battle, delivery, wire) =
            host(&[1, 2]).attempts_to(drop_vehicle(24.0, true, false, Some(VICTIM)));
        let player = battle.players.get_mut(&SHOOTER).unwrap();
        let health = player.tank.health;
        assert!(player.tank.condition.immobilized());
        assert!(
            player
                .tank
                .condition
                .disabled(Device::Crew(*wire.crew_extras.keys().min().unwrap()))
        );
        let yaw = player.tank.turret_yaw();
        player.tank.aim_at(crate::domain::vehicle::Aim::HullAngles {
            yaw: yaw + 1.0,
            pitch: 0.0,
        });
        player.tank.advance_gun(0.5);
        assert!((player.tank.turret_yaw() - yaw - 0.425).abs() < 1e-5);
        assert!(
            (35..75).contains(&health),
            "unexpected HP after landing: {health}"
        );
        assert_eq!(battle.round.outcome(), None);
        let module_updates =
            owner_device_updates(&delivery, &wire, SHOOTER, "vehicleDamageInfoList");
        let codes: Vec<_> = module_updates
            .iter()
            .flatten()
            .map(|row| {
                assert_eq!(row["entityID"], ScriptValue::Int32(12));
                row["damageIndex"].clone()
            })
            .collect();
        assert_eq!(codes, [ScriptValue::UInt8(17), ScriptValue::UInt8(12)]);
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
    let spans = analyst.asks(finished_spans);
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
    for (key, expected) in [
        ("output.devices.destroyed", "2"),
        ("output.crew.injured", "1"),
    ] {
        assert!(
            fall.attributes
                .iter()
                .any(|field| field.key.as_str() == key && field.value.to_string() == expected),
            "{key}"
        );
    }
    assert!(spans.iter().any(|span| span.name == "test.health_delivery"
        && span.parent_span_id == fall.span_context.span_id()));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn small_and_disabled_landings_are_harmless_and_lethal_landings_end_the_round() {
    for (height, enabled) in [(1.0, true), (60.0, false)] {
        let (battle, delivery, wire) =
            host(&[1, 2]).attempts_to(drop_vehicle(height, enabled, false, None));
        assert_eq!(battle.players[&SHOOTER].tank.health, 100);
        assert!(delivery.fall_health.is_empty());
        assert!(!battle.players[&SHOOTER].tank.condition.immobilized());
        assert!(
            !battle.players[&SHOOTER]
                .tank
                .condition
                .disabled(Device::Crew(*wire.crew_extras.keys().min().unwrap()))
        );
    }
    for roof_down in [false, true] {
        let (battle, delivery, _) =
            host(&[1, 2]).attempts_to(drop_vehicle(60.0, true, roof_down, None));
        assert_eq!(battle.players[&SHOOTER].tank.health, 0);
        assert_eq!(battle.players[&SHOOTER].visible_health(), -2);
        assert_eq!(
            battle.round.outcome(),
            Some(RoundOutcome::Elimination(RoundWinner::TeamTwo))
        );
        assert_eq!(delivery.fall_health.len(), 2);
        assert!(
            delivery
                .fall_health
                .iter()
                .all(|(_, _, args)| args.first() == Some(&ScriptValue::Int16(-2)))
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn surviving_a_roof_landing_breaks_the_gun_and_injures_crew() {
    let (battle, _, wire) = host(&[1, 2]).attempts_to(drop_vehicle(24.0, true, true, None));
    let tank = &battle.players[&SHOOTER].tank;
    assert!((1..75).contains(&tank.health));
    assert!(tank.condition.disabled(Device::Gun));
    assert!(
        tank.condition
            .disabled(Device::Crew(*wire.crew_extras.keys().min().unwrap()))
    );
    assert!(!tank.condition.immobilized());
}
