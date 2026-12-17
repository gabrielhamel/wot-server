use super::*;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn drive_commands_replicate_a_low_wall_crossing_a_tall_wall_stop_and_a_ditch_exit() {
    let (id, mut simulation) = prepare(3);
    let battle = simulation.active.get_mut(&id).unwrap();
    battle.ground = Arc::new(terrain::Terrain::flat_with_material(2));
    let mut faces = obstacles::test_wall_faces([-9.0, -3.0], [6.0, 7.0], 0.85, None);
    faces.extend(obstacles::test_wall_faces(
        [3.0, 9.0],
        [6.0, 7.0],
        2.5,
        None,
    ));
    // Narrow banks meet the rounded ends of the third tank's tracks outside its probe lines.
    let grade = 0.3_f32;
    let valley = 5.0 + 0.5 - 0.5 / grade.cos() - 2.0 * grade.tan();
    for center in [19.25, 20.75] {
        let cross_section = |z: f32| {
            [center - 0.10, center + 0.10].map(|x| Vec3::new(x, valley + z.abs() * grade.tan(), z))
        };
        for [near, far] in [[-12.0, 0.0], [0.0, 12.0]] {
            let [a, b] = cross_section(near);
            let [c, d] = cross_section(far);
            faces.extend([([a, c, b], None), ([b, c, d], None)]);
        }
    }
    battle.obstacles = obstacles::Scenery::test_mesh(faces);
    battle.physics = physics::ArenaPhysics::new(
        &battle.ground,
        &battle.obstacles,
        battle.map.bounds,
        battle.parameters,
    )
    .unwrap();
    for (driver, x, y) in [(1, -6.0, 0.0), (2, 6.0, 0.0), (3, 20.0, 5.0)] {
        place(
            battle.players.get_mut(&ParticipantId(driver)).unwrap(),
            Vec3::new(x, y, 0.0),
            0.0,
        );
    }
    let start = battle.started_at;
    let (outbox, mut rx) = tokio::sync::mpsc::channel(512);
    let mut delivery = QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
    let mut analyst = telemetry_analyst();
    let subscriber = analyst.attempts_to(listen_for("obstacle-climb"));
    let mut replicated = [None; 3];
    let mut wall_contact = false;
    let mut exited_ditch = false;
    let mut furthest_blocked = 0.0_f32;
    tracing::dispatcher::with_default(&subscriber, || {
        for driver in [1, 2, 3] {
            tracing::info_span!("game.command", driver)
                .in_scope(|| drive(&mut simulation, &mut delivery, driver, 1));
        }
        for tick in 1..=80 {
            simulation.tick_with_delivery(&mut delivery, start + TICK * tick);
            while let Ok(output) = rx.try_recv() {
                if let BattleOutput::Positions(snapshot) = output {
                    for vehicle in snapshot.vehicles {
                        if vehicle.entity_id == 12 {
                            replicated[0] = Some(vehicle.position);
                        } else if vehicle.entity_id == 22 {
                            replicated[1] = Some(vehicle.position);
                            furthest_blocked = furthest_blocked.max(vehicle.position.z);
                            wall_contact |= vehicle.position.z > 2.8;
                            assert!(
                                vehicle.position.z > furthest_blocked - 0.10,
                                "blocked hull recoiled: {furthest_blocked} to {:?}",
                                vehicle.position
                            );
                        } else if vehicle.entity_id == 32 {
                            replicated[2] = Some(vehicle.position);
                            exited_ditch |= vehicle.position.z > 4.0 && vehicle.position.y > 5.3;
                        }
                    }
                }
            }
            if replicated[0].is_some_and(|pose| pose.z > 13.0) && exited_ditch && wall_contact {
                break;
            }
        }
    });
    let players = &simulation.active[&id].players;
    for (index, driver) in [1, 2, 3].into_iter().enumerate() {
        assert_eq!(
            replicated[index],
            Some(players[&ParticipantId(driver)].vehicle.position)
        );
    }
    assert!(
        replicated[0].unwrap().z > 13.0
            && wall_contact
            && replicated[1].unwrap().z < 6.0
            && exited_ditch,
        "{replicated:?}"
    );
    drop(simulation);
    drop(rx);
    analyst.attempts_to(flush);
    let spans = analyst.asks(finished_spans);
    for (driver, entity) in [("1", "12"), ("2", "22"), ("3", "32")] {
        let command = spans
            .iter()
            .find(|s| s.name == "game.command" && has(s, "driver", driver))
            .unwrap();
        let control = spans
            .iter()
            .find(|s| s.name == "battles.control" && child_of(s, command))
            .unwrap();
        assert!(
            spans
                .iter()
                .any(|motion| motion.name == "battles.world_motion"
                    && child_of(motion, control)
                    && has(motion, "input.entity_id", entity)
                    && match driver {
                        "1" =>
                            has(motion, "output.world.climbing", "true")
                                && has(motion, "output.world.surface_mask", "5"),
                        "2" =>
                            has(motion, "output.world.scenery_contact", "true")
                                && has(motion, "output.world.climbing", "false")
                                && has(motion, "output.world.surface_mask", "4"),
                        _ => motion
                            .attributes
                            .iter()
                            .any(|a| a.key.as_str() == "output.world.running_gear_contacts"
                                && matches!(a.value, opentelemetry::Value::I64(1..=6))),
                    }
                    && [
                        "output.world.running_gear_contacts",
                        "output.world.rebound_corrections"
                    ]
                    .into_iter()
                    .all(|key| motion.attributes.iter().any(|a| a.key.as_str() == key))
                    && spans
                        .iter()
                        .any(|delivery| delivery.name == "battles.replication"
                            && child_of(delivery, motion))),
            "missing drive-to-pose trace for vehicle {entity}"
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn broken_track_arrests_existing_momentum_and_replicates_the_stop() {
    arena_host().attempts_to(check_braking(Stop::BrokenTrack));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn space_and_steering_replicate_brake_drift_and_stop() {
    arena_host().attempts_to(check_braking(Stop::BrakeAndSteer));
}

enum Stop {
    BrokenTrack,
    BrakeAndSteer,
}

fn check_braking(scenario: Stop) -> impl FnOnce(&mut LaunchArena) {
    move |launch| {
        use crate::domain::{armor::ImpactSegment, devices::DeviceStrike};
        use wot_shared_kernel::{Device, DeviceHealth};

        let (id, mut simulation) = launch(2);
        let broken = matches!(scenario, Stop::BrokenTrack);
        let battle = simulation.active.get_mut(&id).unwrap();
        battle.players.get_mut(&ParticipantId(2)).unwrap().observer = true;
        battle.ground = Arc::new(terrain::Terrain::flat_with_material(0));
        battle.obstacles = obstacles::Scenery::default();
        battle.physics = physics::ArenaPhysics::new(
            &battle.ground,
            &battle.obstacles,
            battle.map.bounds,
            battle.parameters,
        )
        .unwrap();
        place(
            battle.players.get_mut(&ParticipantId(1)).unwrap(),
            Vec3::ZERO,
            0.0,
        );
        let tank = &mut battle.players.get_mut(&ParticipantId(1)).unwrap().tank;
        tank.performance.as_mut().unwrap().mobility.track_lock = true;
        battle.physics.seed_vehicle_velocity(
            &mut battle.players,
            ParticipantId(1),
            Vec3::Z * 12.0,
            0.5,
        );
        if broken {
            battle
                .players
                .get_mut(&ParticipantId(1))
                .unwrap()
                .tank
                .apply_criticals(
                    &[Some(DeviceStrike {
                        explosion: false,
                        device: Device::TrackLeft,
                        health: Some(DeviceHealth {
                            maximum: 10,
                            repaired: 5,
                            repair_seconds: 30.0,
                            fire_chance: 0.0,
                        }),
                        damage: u16::MAX,
                        can_ignite_engine: false,
                        impact: ImpactSegment {
                            part: 0,
                            start: [0; 3],
                            end: [255; 3],
                        },
                    })],
                    std::time::Instant::now(),
                );
        }
        let start = battle.started_at;
        let (outbox, mut rx) = tokio::sync::mpsc::channel(512);
        let mut delivery = QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
        let mut analyst = telemetry_analyst();
        let subscriber = analyst.attempts_to(listen_for("broken-track-stop"));
        let mut replica = None;
        tracing::dispatcher::with_default(&subscriber, || {
            tracing::info_span!("game.command").in_scope(|| {
                drive(
                    &mut simulation,
                    &mut delivery,
                    1,
                    if broken { 1 } else { 64 | 8 },
                )
            });
            for tick in 1..=32 {
                simulation.tick_with_delivery(&mut delivery, start + TICK * tick);
                while let Ok(message) = rx.try_recv() {
                    if let BattleOutput::Positions(snapshot) = message {
                        replica = snapshot
                            .vehicles
                            .iter()
                            .find(|v| v.entity_id == 12)
                            .map(|v| v.position)
                            .or(replica);
                    }
                }
            }
        });
        let tank = &simulation.active[&id].players[&ParticipantId(1)].tank;
        assert_eq!(tank.condition.disabled(Device::TrackLeft), broken);
        assert!(tank.drive_readback().1.abs() < 0.05);
        if broken {
            assert!(tank.position.length() < 5.0);
        }
        assert_eq!(replica, Some(tank.position));
        drop(simulation);
        analyst.attempts_to(flush);
        let spans = analyst.asks(finished_spans);
        let control = spans.iter().find(|s| s.name == "battles.control").unwrap();
        let has_drift = spans.iter().any(|motion| {
            motion.name == "battles.world_motion"
                && child_of(motion, control)
                && has(motion, "output.world.brake_drift", "true")
                && spans
                    .iter()
                    .any(|s| s.name == "battles.replication" && child_of(s, motion))
        });
        assert_eq!(has_drift, !broken);
        assert!(spans.iter().any(|motion| {
            motion.name == "battles.world_motion"
                && child_of(motion, control)
                && motion.attributes.iter().any(|a| {
                    a.key.as_str() == "output.drive.speed_mps"
                        && matches!(a.value, opentelemetry::Value::F64(v) if v.abs()<0.05)
                })
                && spans
                    .iter()
                    .any(|s| s.name == "battles.replication" && child_of(s, motion))
        }));
    }
}
