use super::*;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn drive_commands_replicate_a_low_wall_crossing_a_tall_wall_stop_and_a_ditch_exit() {
    let (id, mut simulation) = prepare(3);
    let battle = simulation.active.get_mut(&id).unwrap();
    battle.ground = Arc::new(terrain::Terrain::flat_with_material(0));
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
    let mut delivery = QueuedDelivery {
        address: "127.0.0.1:0".parse().unwrap(),
        outbox,
    };
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("obstacle-climb")));
    let mut replicated = [None; 3];
    let mut wall_contact = false;
    let mut exited_ditch = false;
    let mut furthest_blocked = 0.0_f32;
    tracing::subscriber::with_default(subscriber, || {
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
    provider.force_flush().unwrap();
    let spans = exporter.get_finished_spans().unwrap();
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
                        "1" => has(motion, "output.world.climbing", "true"),
                        "2" =>
                            has(motion, "output.world.scenery_contact", "true")
                                && has(motion, "output.world.climbing", "false"),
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
