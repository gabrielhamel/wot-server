use super::*;
use crate::application::{VehicleCommand, VehicleControl};

fn collision(
    teams: &[u8],
    shooter_health: i16,
    reject: Option<ParticipantId>,
    configure: impl FnOnce(&mut Battle, &ArenaWire),
) -> (Battle, ImpactDelivery, Arc<ArenaWire>) {
    let parameters = BattleParameters {
        spotting_system: crate::domain::parameters::SpottingSystem::EveryoneVisible,
        gravity_mps2: 0.0,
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
        let z = match peer {
            SHOOTER => 0.0,
            VICTIM => 7.0,
            _ => 50.0,
        };
        let position = Vec3::new(0.0, 5.0, z);
        player.vehicle.position = position;
        player.vehicle.direction = Vec3::ZERO;
        player
            .tank
            .sync_physics(position, Vec3::ZERO, 0.0, 0.0, false);
    }
    battle.players.get_mut(&SHOOTER).unwrap().tank.health = shooter_health;
    configure(&mut battle, &wire);
    battle
        .physics
        .seed_vehicle_velocity(&mut battle.players, SHOOTER, Vec3::Z * 15.0, 0.0);
    let started = battle.started_at;
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id)].into(),
        wire: Some(wire.clone()),
    };
    let mut delivery = ImpactDelivery {
        reject_ramming_effect: reject,
        ..Default::default()
    };
    tracing::info_span!("test.drive_request").in_scope(|| {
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
    for tick in 1..=12 {
        simulation.tick_with_delivery(&mut delivery, started + TICK * tick);
    }
    (simulation.active.remove(&id).unwrap(), delivery, wire)
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn drive_contact_publishes_both_deaths_and_a_draw_in_one_trace() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("ramming")));
    tracing::subscriber::with_default(subscriber, || {
        let (battle, delivery, _) = collision(&[1, 2], 42, None, |_, _| {});
        assert_eq!(
            battle.round.outcome(),
            Some(RoundOutcome::Elimination(RoundWinner::Draw))
        );
        for player in battle.players.values() {
            assert_eq!(player.tank.health, 0);
            assert_eq!(player.visible_health(), -2);
        }
        assert_eq!(delivery.ramming_health.len(), 4);
        for (_, entity, args) in &delivery.ramming_health {
            let (old_hp, attacker) = if *entity == 12 { (42, 22) } else { (100, 12) };
            assert_eq!(
                args,
                &[
                    ScriptValue::Int16(-2),
                    ScriptValue::Int16(old_hp),
                    ScriptValue::Int32(attacker),
                    ScriptValue::UInt8(2),
                    ScriptValue::Int8(-1)
                ]
            );
        }
        assert_eq!(delivery.ramming_logs.len(), 4);
        for (owner, event) in &delivery.ramming_logs {
            let received = event.eventType == 10;
            assert!(received || event.eventType == 7);
            assert_eq!(event.targetID.0, if *owner == SHOOTER { 22 } else { 12 });
            assert_eq!(
                (event.details >> 25) & 0xffff,
                if (*owner == SHOOTER) == received {
                    42
                } else {
                    100
                }
            );
        }
        assert_eq!(delivery.ramming_effects.len(), 2);
        for (_, entity, args) in delivery.ramming_effects {
            assert_eq!(entity, 12);
            let [
                ScriptValue::Float32(energy),
                ScriptValue::Float32(speed),
                ScriptValue::Vector3(point),
            ] = args.as_slice()
            else {
                panic!("unexpected ramming effect")
            };
            assert!(*energy > 0.0 && *speed > 10.0 && point.is_finite());
        }
    });
    let spans = exporter.get_finished_spans().unwrap();
    let ram = spans.iter().find(|s| s.name == "battles.ramming").unwrap();
    assert!(
        ram.attributes
            .iter()
            .any(|a| a.key.as_str() == "output.ramming.first_damage_hp"
                && a.value.to_string() == "42")
    );
    let motion = spans
        .iter()
        .find(|s| s.span_context.span_id() == ram.parent_span_id)
        .unwrap();
    assert_eq!(motion.name, "battles.world_motion");
    let control = spans
        .iter()
        .find(|s| s.span_context.span_id() == motion.parent_span_id)
        .unwrap();
    assert_eq!(control.name, "battles.control");
    assert!(
        spans.iter().any(|s| s.name == "test.drive_request"
            && s.span_context.span_id() == control.parent_span_id)
    );
    let deaths: Vec<_> = spans
        .iter()
        .filter(|s| {
            s.name == "battles.vehicle_death" && s.parent_span_id == ram.span_context.span_id()
        })
        .collect();
    assert_eq!(deaths.len(), 2);
    for death in deaths {
        for name in ["test.health_delivery", "test.track_delivery"] {
            assert!(
                spans
                    .iter()
                    .any(|s| s.name == name && s.parent_span_id == death.span_context.span_id()),
                "{name}"
            );
        }
    }
    for name in ["test.ramming_effect_delivery", "battles.period"] {
        assert!(
            spans
                .iter()
                .any(|s| s.name == name && s.parent_span_id == ram.span_context.span_id()),
            "{name}"
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn allied_contact_preserves_health_and_delivery_failure_is_isolated() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("allied_ramming")));
    tracing::subscriber::with_default(subscriber, || {
        let (battle, delivery, _) = collision(&[1, 1, 2], 42, Some(SHOOTER), |_, _| {});
        assert_eq!(battle.round.outcome(), None);
        assert_eq!(battle.players[&SHOOTER].tank.health, 42);
        assert_eq!(battle.players[&VICTIM].tank.health, 100);
        assert!(delivery.ramming_health.is_empty() && delivery.ramming_logs.is_empty());
        assert_eq!(delivery.disconnected, [SHOOTER]);
        assert_eq!(delivery.ramming_effects.len(), 2);
    });
    let spans = exporter.get_finished_spans().unwrap();
    let ram = spans.iter().find(|s| s.name == "battles.ramming").unwrap();
    assert!(matches!(
        ram.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    for (key, expected) in [
        ("output.outcome", "delivery_failed"),
        ("output.recipients.count", "3"),
        ("output.delivered.count", "2"),
    ] {
        assert!(
            ram.attributes
                .iter()
                .any(|a| a.key.as_str() == key && a.value.to_string() == expected),
            "{key}"
        );
    }
}

#[test]
fn contact_armor_uses_the_struck_face_screen_and_mounted_turret_pose() {
    fn plate(z: f32, thickness_mm: f32, structural: bool) -> ArmorTriangle {
        let mut triangle = profile().armor[1].as_ref().unwrap().mesh.triangles[0];
        triangle.vertices = [
            Vec3::new(-1.0, -1.0, z),
            Vec3::new(1.0, -1.0, z),
            Vec3::new(0.0, 1.0, z),
        ];
        triangle.plate.thickness_mm = thickness_mm;
        triangle.plate.damage_factor = f32::from(u8::from(structural));
        triangle
    }
    fn mounted(offset: Vec3, triangles: Vec<ArmorTriangle>) -> MountedArmor {
        MountedArmor {
            offset,
            mesh: Arc::new(ArmorMesh {
                bounds: [Vec3::splat(-1.1), Vec3::splat(1.1)],
                triangles,
                engine_compartment: None,
            }),
        }
    }
    let mut performance = profile();
    performance.turret_pivot = Some(Vec3::Y * 2.0);
    performance.armor = [
        None,
        Some(mounted(
            Vec3::Y,
            vec![
                plate(1.0, 20.0, false),
                plate(0.9, 110.0, true),
                plate(0.7, 40.0, false),
                plate(-0.9, 35.0, true),
            ],
        )),
        Some(mounted(
            Vec3::X,
            vec![plate(1.0, 160.0, true), plate(-0.9, 45.0, true)],
        )),
        None,
    ];
    let armor = crate::domain::armor::ImpactArmor::prepare(Some(&performance));
    let tank = Tank::new(
        BattleParameters::default(),
        Vec3::ZERO,
        Vec3::ZERO,
        100,
        vec![],
        Some(performance),
    );
    for (point, normal, turret, yaw, nominal_mm) in [
        (Vec3::new(0.0, 1.0, 2.0), Vec3::Z, false, 0.0, 130.0),
        (Vec3::new(3.0, 1.0, 2.0), Vec3::Z, false, 0.0, 130.0),
        (Vec3::new(0.0, 1.0, -2.0), -Vec3::Z, false, 0.0, 35.0),
        (
            Vec3::new(2.0, 2.0, -1.0),
            Vec3::X,
            true,
            std::f32::consts::FRAC_PI_2,
            160.0,
        ),
        (Vec3::new(2.0, 1.0, 0.0), Vec3::X, false, 0.0, 0.0),
    ] {
        assert_eq!(
            armor.thickness_mm(&tank, point, normal, turret, yaw),
            nominal_mm
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn surviving_ram_breaks_the_contact_module_and_injures_the_nearest_crew_member() {
    use wot_shared_kernel::{ArmorDevice, Device, DeviceHealth};
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("ramming_criticals")));
    let (mut battle, mut delivery, wire) = tracing::subscriber::with_default(subscriber, || {
        collision(&[1, 2], 100, None, |battle, wire| {
            battle.parameters.ramming_damage_per_kilojoule = 0.02;
            let victim = battle.players.get_mut(&VICTIM).unwrap();
            victim.vehicle.direction = Vec3::Z * std::f32::consts::PI;
            victim.tank.sync_physics(
                victim.vehicle.position,
                victim.vehicle.direction,
                0.0,
                0.0,
                false,
            );
            let profile = victim.tank.performance.as_mut().unwrap();
            for device in [Device::TrackLeft, Device::TrackRight] {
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
            let mut triangle = hull.mesh.triangles[0];
            triangle.plate.device = Some(ArmorDevice {
                device: Device::Crew(*wire.crew_extras.keys().min().unwrap()),
                can_ignite_engine: false,
                projectile_chance: 0.0,
                explosion_chance: 0.0,
                health: None,
            });
            Arc::get_mut(&mut hull.mesh)
                .unwrap()
                .triangles
                .push(triangle);
            victim.impact_armor = crate::domain::armor::ImpactArmor::prepare(Some(profile));
        })
    });
    let victim = battle.players.get_mut(&VICTIM).unwrap();
    assert!(victim.tank.health > 0 && victim.tank.health <= 80);
    assert!(victim.tank.condition.immobilized());
    assert!(
        victim
            .tank
            .condition
            .disabled(Device::Crew(*wire.crew_extras.keys().min().unwrap()))
    );
    let yaw = victim.tank.turret_yaw();
    victim.tank.aim_at(crate::domain::vehicle::Aim::HullAngles {
        yaw: yaw + 1.0,
        pitch: 0.0,
    });
    victim.tank.advance_gun(0.5);
    assert!((victim.tank.turret_yaw() - yaw - 0.425).abs() < 1e-5);
    drop(battle);
    let spans = exporter.get_finished_spans().unwrap();
    let ram = spans.iter().find(|s| s.name == "battles.ramming").unwrap();
    for (key, expected) in [
        ("output.devices.destroyed", "2"),
        ("output.crew.injured", "1"),
    ] {
        assert!(
            ram.attributes
                .iter()
                .any(|field| field.key.as_str() == key && field.value.to_string() == expected),
            "{key}"
        );
    }
    assert!(spans.iter().any(|span| span.name == "test.track_delivery"
        && span.parent_span_id == ram.span_context.span_id()));

    assert_eq!(delivery.ramming_health.len(), 4);
    delivery
        .track_updates
        .retain(|(peer, _, _)| *peer == VICTIM);
    let rows = owner_device_updates(&delivery, &wire, VICTIM, "vehicleDamageInfoList");
    let codes: Vec<_> = rows
        .iter()
        .flatten()
        .map(|row| {
            assert_eq!(row["entityID"], ScriptValue::Int32(12));
            row["damageIndex"].clone()
        })
        .collect();
    assert!(codes.contains(&ScriptValue::UInt8(6)));
    assert!(codes.contains(&ScriptValue::UInt8(2)));
    assert!(
        codes
            .iter()
            .all(|code| matches!(code, ScriptValue::UInt8(2 | 5 | 6)))
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn ramming_an_enemy_wreck_moves_it_and_only_damages_the_live_vehicle() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("wreck-ramming")));
    let (battle, delivery, _) = tracing::subscriber::with_default(subscriber, || {
        collision(&[1, 2, 2], 100, None, |battle, _| {
            battle.parameters.ramming_damage_per_kilojoule = 0.02;
            battle.players.get_mut(&VICTIM).unwrap().tank.health = 0;
        })
    });
    let wreck = &battle.players[&VICTIM];
    assert!(wreck.vehicle.position.z > 8.0);
    assert_eq!(wreck.tank.health, 0);
    assert!(wreck.death.is_none());
    assert!((1..100).contains(&battle.players[&SHOOTER].tank.health));
    assert!(!delivery.ramming_health.is_empty());
    assert!(
        delivery
            .ramming_health
            .iter()
            .all(|(_, entity, _)| *entity == 12)
    );
    drop(battle);
    let spans = exporter.get_finished_spans().unwrap();
    let ram = spans.iter().find(|s| s.name == "battles.ramming").unwrap();
    assert!(
        ram.attributes.iter().any(
            |a| a.key.as_str() == "input.ramming.second_wreck" && a.value.to_string() == "true"
        )
    );
    assert!(spans.iter().any(
        |s| s.name == "test.health_delivery" && s.parent_span_id == ram.span_context.span_id()
    ));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn friendly_fire_enables_reciprocal_damage_from_an_allied_ram() {
    let (battle, delivery, _) = collision(&[1, 1, 2], 100, None, |battle, _| {
        battle.parameters.friendly_fire = true;
        battle.parameters.ramming_damage_per_kilojoule = 0.02;
    });
    for peer in [SHOOTER, VICTIM] {
        assert!((1..100).contains(&battle.players[&peer].tank.health));
        assert!(
            delivery
                .ramming_health
                .iter()
                .any(|(_, entity, _)| *entity == battle.players[&peer].vehicle.entity_id)
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn a_driver_can_drive_clear_of_a_stationary_vehicle_beneath_the_tracks() {
    let parameters = BattleParameters {
        ramming_damage_per_kilojoule: 0.0,
        pressure_damage_per_kns: 0.0,
        ..Default::default()
    };
    let (id, mut battle, wire) = prepare_projectile_battle(&[1, 2], parameters, None);
    battle.physics = physics::ArenaPhysics::new(
        &battle.ground,
        &battle.obstacles,
        [Vec2::splat(-100.0), Vec2::splat(100.0)],
        parameters,
    )
    .unwrap();
    for (&id, player) in &mut battle.players {
        let position = Vec3::Y * if id == SHOOTER { 0.1 } else { 3.0 };
        player
            .tank
            .sync_physics(position, Vec3::ZERO, 0.0, 0.0, false);
        player.vehicle.position = position;
        player.vehicle.direction = Vec3::ZERO;
    }
    let started = battle.started_at;
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(VICTIM, id)].into(),
        wire: Some(wire.clone()),
    };
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("driving-clear")));
    let mut delivery = ImpactDelivery::default();
    tracing::subscriber::with_default(subscriber, || {
        let mut lower_recoil: f32 = 0.0;
        for tick in 1..=90 {
            if tick == 16 {
                tracing::info_span!("test.drive_off_vehicle").in_scope(|| {
                    simulation.vehicle_control_with_delivery(
                        &mut delivery,
                        VehicleControl {
                            participant: VICTIM,
                            entity_id: 21,
                            method: "vehicle_moveWith".into(),
                            argument_count: 1,
                            command: VehicleCommand::Drive(1),
                        },
                    );
                });
            }
            simulation.tick_with_delivery(&mut delivery, started + TICK * tick);
            if tick > 16 {
                lower_recoil =
                    lower_recoil.min(simulation.active[&id].players[&SHOOTER].tank.position.z);
            }
            if tick == 15 {
                assert!(simulation.active[&id].players[&VICTIM].tank.position.y > 1.0);
            }
        }
        assert!(
            lower_recoil < -0.02,
            "reaction on supporting tank: {lower_recoil} m"
        );
        let battle = &simulation.active[&id];
        let top = &battle.players[&VICTIM].tank;
        let bottom = &battle.players[&SHOOTER].tank;
        assert!(
            top.position.z > 3.0 && top.position.y < 1.0,
            "{:?} {:?}",
            top.position,
            bottom.position
        );
        drop(simulation);
        drop(delivery);
    });
    let spans = exporter.get_finished_spans().unwrap();
    let control = spans.iter().find(|s| s.name == "battles.control").unwrap();
    assert!(spans.iter().any(|s| s.name == "test.drive_off_vehicle"
        && s.span_context.span_id() == control.parent_span_id));
    assert!(spans.iter().any(|s| s.name == "battles.world_motion"
        && s.parent_span_id == control.span_context.span_id()
        && s.attributes.iter().any(
            |a| a.key.as_str() == "output.world.peer_traction" && a.value.to_string() == "true"
        )));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn repeated_enemy_pressure_restarts_overturned_recovery_while_the_tank_is_stationary() {
    let parameters = BattleParameters {
        ramming_damage_per_kilojoule: 0.0,
        pressure_damage_per_kns: 0.05,
        settle_time_seconds: 0.4,
        recovery_time_seconds: 10.0,
        ..Default::default()
    };
    let (id, mut battle, wire) = prepare_projectile_battle(&[1, 2], parameters, None);
    battle.physics = physics::ArenaPhysics::new(
        &battle.ground,
        &battle.obstacles,
        [Vec2::splat(-100.0), Vec2::splat(100.0)],
        parameters,
    )
    .unwrap();
    for (&id, player) in &mut battle.players {
        let direction = if id == SHOOTER {
            Vec3::X * std::f32::consts::PI
        } else {
            Vec3::ZERO
        };
        let position = Vec3::Y * if id == SHOOTER { 2.0 } else { 4.5 };
        player
            .tank
            .sync_physics(position, direction, 0.0, 0.0, false);
        player.vehicle.position = position;
        player.vehicle.direction = direction;
    }
    let started = battle.started_at;
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id)].into(),
        wire: Some(wire.clone()),
    };
    let mut delivery = ImpactDelivery::default();
    for tick in 1..=35 {
        simulation.tick_with_delivery(&mut delivery, started + TICK * tick);
    }
    let lower = &simulation.active[&id].players[&SHOOTER].tank;
    assert!(
        lower.is_tipped() && (1..80).contains(&lower.health),
        "{}",
        lower.health
    );
    assert_eq!(lower.recovery.status, OverturnStatus::Safe);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn an_allied_driver_can_interrupt_recovery_with_a_slow_push() {
    let parameters = BattleParameters {
        settle_time_seconds: 0.4,
        recovery_time_seconds: 10.0,
        ..Default::default()
    };
    let (id, mut battle, wire) = prepare_projectile_battle(&[1, 1, 2], parameters, None);
    battle.physics = physics::ArenaPhysics::new(
        &battle.ground,
        &battle.obstacles,
        [Vec2::splat(-100.0), Vec2::splat(100.0)],
        parameters,
    )
    .unwrap();
    for (&id, player) in &mut battle.players {
        let (position, direction) = match id {
            SHOOTER => (Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO),
            VICTIM => (Vec3::Y * 2.0, Vec3::X * std::f32::consts::PI),
            _ => (Vec3::X * 25.0, Vec3::ZERO),
        };
        player
            .tank
            .sync_physics(position, direction, 0.0, 0.0, false);
        player.vehicle.position = position;
        player.vehicle.direction = direction;
        if id == SHOOTER {
            player.tank.performance.as_mut().unwrap().forward_speed = 0.25;
        }
    }
    let started = battle.started_at;
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id)].into(),
        wire: Some(wire),
    };
    let mut delivery = ImpactDelivery::default();
    for tick in 1..=60 {
        if tick == 16 {
            assert!(matches!(
                simulation.active[&id].players[&VICTIM].tank.recovery.status,
                OverturnStatus::Countdown { .. }
            ));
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
        }
        simulation.tick_with_delivery(&mut delivery, started + TICK * tick);
    }
    let battle = &simulation.active[&id];
    let victim = &battle.players[&VICTIM].tank;
    assert!(victim.is_tipped() && victim.health == 100);
    assert_eq!(
        victim.recovery.status,
        OverturnStatus::Safe,
        "rescuer {:?}, tipped {:?}",
        battle.players[&SHOOTER].tank.position,
        victim.position
    );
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
    for tick in 61..=70 {
        simulation.tick_with_delivery(&mut delivery, started + TICK * tick);
    }
    assert!(
        matches!(simulation.active[&id].players[&VICTIM].tank.recovery.status, OverturnStatus::Countdown { start, .. } if start >= 6.0)
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn pressure_at_recovery_expiry_only_allows_an_unharmed_vehicle_to_stand_up() {
    for (team, pressure, damaged) in [(2, 0.5, true), (1, 0.5, false), (2, 0.0001, false)] {
        let parameters = BattleParameters {
            pressure_interval_steps: 1,
            pressure_damage_per_kns: pressure,
            ramming_damage_per_kilojoule: 0.0,
            settle_time_seconds: 10_000.0,
            ..Default::default()
        };
        let (id, mut battle, wire) = prepare_projectile_battle(&[1, team, 2], parameters, None);
        battle.physics = physics::ArenaPhysics::new(
            &battle.ground,
            &battle.obstacles,
            [Vec2::splat(-100.0), Vec2::splat(100.0)],
            parameters,
        )
        .unwrap();
        for (&id, player) in &mut battle.players {
            let lower = id == SHOOTER;
            let position = match id {
                SHOOTER => Vec3::Y * 2.0,
                VICTIM => Vec3::new(-0.5, 4.2, 0.0),
                _ => Vec3::X * 30.0,
            };
            let direction = if lower {
                Vec3::X * std::f32::consts::FRAC_PI_2
            } else {
                Vec3::ZERO
            };
            let width = if lower { 2.0 } else { 0.4 };
            let performance = player.tank.performance.as_mut().unwrap();
            performance.armor = Default::default();
            performance.mobility.collision_bounds =
                Some([Vec3::new(-width, 0.0, -2.0), Vec3::new(width, 1.0, 2.0)]);
            player.tank.max_health = 30_000;
            player.tank.health = 30_000;
            player.vehicle.position = position;
            player.vehicle.direction = direction;
            player
                .tank
                .sync_physics(position, direction, 0.0, 0.0, false);
        }
        let started = battle.started_at;
        let mut delivery = ImpactDelivery::default();
        for tick in 1..=15 {
            battle.advance_vehicles(&mut delivery, &wire, id, started + TICK * tick);
        }
        let lower = battle.players.get_mut(&SHOOTER).unwrap();
        let previous = lower.tank.health;
        assert!(lower.tank.is_tipped());
        assert_eq!(previous < 30_000, damaged);
        lower.tank.parameters.settle_time_seconds = 0.0;
        lower.tank.parameters.recovery_time_seconds = 0.05;
        lower.tank.recovery = Default::default();
        assert!(
            !lower
                .tank
                .recovery
                .placement_due(true, 1.5, &lower.tank.parameters)
        );

        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("recovery-expiry")));
        let _untraced = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
        tracing::subscriber::with_default(subscriber, || {
            battle
                .players
                .get_mut(&SHOOTER)
                .unwrap()
                .publish_overturn_if_changed(&mut delivery, &wire, SHOOTER, 1.5, false, None);
            battle.advance_vehicles(&mut delivery, &wire, id, started + TICK * 16);
        });
        let lower = &battle.players[&SHOOTER].tank;
        assert_eq!(lower.health < previous, damaged);
        assert_eq!(
            lower.is_tipped(),
            damaged,
            "damaged={damaged}, health={}, direction={:?}",
            lower.health,
            battle.players[&SHOOTER].vehicle.direction
        );
        drop(battle);
        let spans = exporter.get_finished_spans().unwrap();
        let expected = if damaged { "cancelled" } else { "recovered" };
        let hud = spans
            .iter()
            .find(|s| {
                s.name == "battles.overturn_recovery"
                    && s.attributes.iter().any(|a| {
                        a.key.as_str() == "output.outcome" && a.value.to_string() == expected
                    })
            })
            .unwrap();
        if damaged {
            assert!(
                spans.iter().any(|s| s.name == "battles.ramming"
                    && s.span_context.span_id() == hud.parent_span_id)
            );
        }
    }
}
