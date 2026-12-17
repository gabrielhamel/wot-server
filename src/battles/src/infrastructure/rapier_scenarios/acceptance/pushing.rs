use super::*;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn powered_push_replicates_the_parked_hull_and_only_the_broken_wall_part() {
    arena_host().attempts_to(push_parked_hull(Occupant::Player));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn powered_push_replicates_the_bot_hull_and_only_the_broken_wall_part() {
    arena_host().attempts_to(push_parked_hull(Occupant::Bot));
}

enum Occupant {
    Bot,
    Player,
}

fn push_parked_hull(scenario: Occupant) -> impl FnOnce(&mut LaunchArena) {
    move |launch| {
        let (arena_id, mut simulation) = launch(2);
        let bot = matches!(scenario, Occupant::Bot);
        let pusher = ParticipantId(1);
        let pushed = ParticipantId(2);
        let battle = simulation.active.get_mut(&arena_id).unwrap();
        if bot {
            let target = battle.players.get_mut(&pushed).unwrap();
            target.entry = None;
            target.entered = false;
        }
        battle.parameters.spotting_system =
            crate::domain::parameters::SpottingSystem::EveryoneVisible;
        let skin = battle.parameters.contact_skin_metres;
        let half_length = battle.players[&pushed].tank.collision_extents().0.z;
        let pushed_z = half_length * 2.0 + 2.0 * skin;
        let wall_z = pushed_z + half_length + skin;
        let face = |x| {
            [
                Vec3::new(x - 3.0, -1.0, wall_z),
                Vec3::new(x + 3.0, -1.0, wall_z),
                Vec3::new(x, 4.0, wall_z),
            ]
        };
        place(battle.players.get_mut(&pusher).unwrap(), Vec3::ZERO, 0.0);
        place(
            battle.players.get_mut(&pushed).unwrap(),
            Vec3::Z * pushed_z,
            0.0,
        );
        let start_health = [
            battle.players[&pusher].tank.health,
            battle.players[&pushed].tank.health,
        ];
        battle.ground = Arc::new(terrain::Terrain::flat_with_material(0));
        battle.obstacles = obstacles::Scenery::test_numbered_mesh(
            Some(0x7f7f_0002),
            vec![
                (face(0.0), Some((obstacles::FIRST_MODULE, 2))),
                (face(10.0), Some((obstacles::FIRST_MODULE + 1, 2))),
            ],
        );
        battle.areas.assign(&battle.obstacles, || 100);
        battle.physics = physics::ArenaPhysics::new(
            &battle.ground,
            &battle.obstacles,
            battle.map.bounds,
            battle.parameters,
        )
        .unwrap();
        for tick in 1..=10 {
            battle.advance_world(0.1, f64::from(tick) / 10.0);
        }
        let wall_present = |battle: &Battle, x| {
            battle
                .obstacles
                .intersect(Vec3::new(x, 1.0, 0.0), Vec3::Z, wall_z + 1.0)
                .is_some()
        };
        assert!(wall_present(battle, 0.0) && wall_present(battle, 10.0));
        let start = battle.started_at;
        let (outbox, mut receiver) = tokio::sync::mpsc::channel(512);
        let mut delivery = QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
        let mut analyst = telemetry_analyst();
        let subscriber = analyst.attempts_to(listen_for("powered-push"));
        let mut pushed_replica = None;
        let expected_recipients = if bot { 1 } else { 2 };
        tracing::dispatcher::with_default(&subscriber, || {
            tracing::info_span!("game.command")
                .in_scope(|| drive(&mut simulation, &mut delivery, 1, 1));
            for tick in 1..=50 {
                simulation.tick_with_delivery(&mut delivery, start + TICK * tick);
                while let Ok(message) = receiver.try_recv() {
                    if let BattleOutput::Positions(snapshot) = message
                        && snapshot.recipients.len() == expected_recipients
                        && snapshot
                            .recipients
                            .iter()
                            .any(|(peer, visible, _)| *peer == pusher && visible.contains(&22))
                        && let Some(vehicle) = snapshot.vehicles.iter().find(|v| v.entity_id == 22)
                    {
                        pushed_replica = Some(vehicle.position);
                    }
                }
            }
        });
        let battle = &simulation.active[&arena_id];
        let positions = [
            battle.players[&pusher].vehicle.position.z,
            battle.players[&pushed].vehicle.position.z,
        ];
        assert!(
            !wall_present(battle, 0.0),
            "powered push never broke the wall: {positions:?}"
        );
        assert!(wall_present(battle, 10.0));
        assert!(
            positions[0] > 1.0 && positions[1] > wall_z,
            "broken wall still blocked the hull: {positions:?}, wall at {wall_z}"
        );
        assert_eq!(
            pushed_replica,
            Some(battle.players[&pushed].vehicle.position)
        );
        assert_eq!(
            start_health,
            [
                battle.players[&pusher].tank.health,
                battle.players[&pushed].tank.health
            ]
        );
        drop(simulation);
        drop(receiver);
        analyst.attempts_to(flush);
        let spans = analyst.asks(finished_spans);
        let command = spans
            .iter()
            .find(|span| span.name == "game.command")
            .unwrap();
        let control = spans
            .iter()
            .find(|span| span.name == "battles.control" && child_of(span, command))
            .unwrap();
        let fracture = spans
            .iter()
            .find(|span| {
                span.name == "battles.world_motion"
                    && has(span, "input.entity_id", "22")
                    && has(span, "output.world.fragments_destroyed", "1")
                    && child_of(span, control)
            })
            .expect("pushed tank fracture belongs to the pusher's command");
        for key in [
            "output.world.pitch_radians",
            "output.world.lateral_speed_mps",
            "output.world.vertical_speed_mps",
        ] {
            assert!(fracture.attributes.iter().any(|attribute| {
            attribute.key.as_str() == key
                && matches!(attribute.value, opentelemetry::Value::F64(value) if value.is_finite())
        }), "missing solved hull measurement {key}");
        }
        assert!(spans.iter().any(|span| span.name == "battles.scenery"
            && child_of(span, fracture)
            && has(span, "output.scenery.fragments.count", "1")
            && has(
                span,
                "output.scenery.deliveries.count",
                if bot { "1" } else { "2" }
            )));
        assert!(spans.iter().any(|span| span.name == "battles.replication"
            && child_of(span, fracture)
            && has(span, "input.entity_id", "22")));
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn a_three_tank_impact_transfers_momentum_through_a_wreck_into_scenery() {
    for (part, health, wreck, gap) in [
        (obstacles::FIRST_MODULE, 35, ParticipantId(3), 0.0),
        (obstacles::TREE_PART, 1, ParticipantId(2), 1.0),
    ] {
        let (id, mut simulation) = prepare(3);
        let battle = simulation.active.get_mut(&id).unwrap();
        battle.parameters.ramming_damage_per_kilojoule = 0.0;
        battle.parameters.scenery_push_force_scale = 0.0;
        battle.ground = Arc::new(terrain::Terrain::flat_with_material(0));
        let pusher = ParticipantId(1);
        let middle = ParticipantId(2);
        let last = ParticipantId(3);
        let length = battle.players[&last].tank.collision_extents().0.z * 2.0;
        let spacing = length + battle.parameters.contact_skin_metres * 2.0;
        let wall_z = spacing * 2.0 + length * 0.5 + battle.parameters.contact_skin_metres + gap;
        for (peer, z) in [(pusher, -0.5), (middle, spacing), (last, spacing * 2.0)] {
            place(battle.players.get_mut(&peer).unwrap(), Vec3::Z * z, 0.0);
        }
        let native = 0x7f7f_0002;
        battle.obstacles = obstacles::Scenery::test_numbered_mesh(
            Some(native),
            vec![(
                [
                    Vec3::new(-3.0, -1.0, wall_z),
                    Vec3::new(3.0, -1.0, wall_z),
                    Vec3::new(0.0, 4.0, wall_z),
                ],
                Some((part, health)),
            )],
        );
        battle.physics = physics::ArenaPhysics::new(
            &battle.ground,
            &battle.obstacles,
            battle.map.bounds,
            battle.parameters,
        )
        .unwrap();
        for tick in 1..=10 {
            battle.advance_world(0.1, f64::from(tick) / 10.0);
        }
        let fragment = obstacles::Fragment {
            object: wot_resources::maps::collision::Object::Native(native),
            part,
            health,
            cascade: 0,
        };
        assert_eq!(battle.obstacles.remaining_health(fragment), health);
        battle
            .players
            .get_mut(&wreck)
            .unwrap()
            .tank
            .hit(100, battle.started_at);
        battle
            .physics
            .seed_vehicle_velocity(&mut battle.players, pusher, Vec3::Z * 20.0, 0.0);
        let mut analyst = telemetry_analyst();
        let _subscriber =
            tracing::dispatcher::set_default(&analyst.attempts_to(listen_for("three-tank-impact")));
        let (outbox, _receiver) = tokio::sync::mpsc::channel(128);
        let mut delivery = QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
        tracing::info_span!("test.chain_drive")
            .in_scope(|| drive(&mut simulation, &mut delivery, 1, 1));
        let battle = simulation.active.get_mut(&id).unwrap();
        let mut broken = Vec::new();
        for tick in 11..=20 {
            let updates = battle.advance_world(0.1, f64::from(tick) / 10.0);
            for motion in updates {
                for fragment in motion.broken {
                    broken.push((motion.client, fragment.part, tick));
                }
            }
            if !broken.is_empty() {
                break;
            }
        }
        let [(source, broken_part, tick)] = broken[..] else {
            panic!("expected one broken fragment, got {broken:?}");
        };
        assert_eq!((source, broken_part), (last, part));
        if gap == 0.0 {
            assert_eq!(
                tick, 11,
                "the impulse must break the wall on the first tick"
            );
        } else {
            assert!(battle.players[&last].vehicle.position.z > 2.0 * spacing + gap * 0.8);
        }
        assert!(battle.players[&pusher].vehicle.position.z < wall_z - length);
        assert_eq!(battle.obstacles.remaining_health(fragment), 0);
        assert_eq!(battle.players[&wreck].tank.health, 0);
        drop(simulation);
        let spans = analyst.asks(finished_spans);
        let fracture = spans
            .iter()
            .find(|span| {
                span.name == "battles.world_motion"
                    && has(span, "input.entity_id", "32")
                    && has(span, "output.world.fragments_destroyed", "1")
            })
            .unwrap();
        if gap == 0.0 {
            assert!(has(fracture, "input.vehicle.wreck", "true"));
            assert!(
                fracture
                    .attributes
                    .iter()
                    .any(|a| a.key.as_str() == "output.world.scenery_push_impulse_ns"
                        && matches!(a.value, opentelemetry::Value::F64(v) if v > 0.0))
            );
            assert!(
                spans
                    .iter()
                    .any(|span| span.name == "battles.control" && child_of(fracture, span))
            );
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn drowning_attributes_a_powered_push_across_the_waterline() {
    let (id, mut simulation) = prepare(2);
    let (pusher, victim) = (ParticipantId(1), ParticipantId(2));
    let battle = simulation.active.get_mut(&id).unwrap();
    let victim_z = battle.players[&victim].tank.collision_extents().0.z * 2.0
        + 2.0 * battle.parameters.contact_skin_metres;
    place(battle.players.get_mut(&pusher).unwrap(), Vec3::ZERO, 0.0);
    place(
        battle.players.get_mut(&victim).unwrap(),
        Vec3::Z * victim_z,
        0.0,
    );
    let start_water = battle.players[&victim].tank.water_sensor_points()[1].z + 1.0;
    battle.ground = Arc::new(terrain::Terrain::flat_with_material(0).with_water(
        Vec3::new(-8., 4., start_water),
        Vec3::new(8., 4., start_water + 30.),
    ));
    battle.obstacles = obstacles::Scenery::default();
    battle.parameters.drowning_seconds = 0.5;
    battle.physics = physics::ArenaPhysics::new(
        &battle.ground,
        &battle.obstacles,
        battle.map.bounds,
        battle.parameters,
    )
    .unwrap();
    let health = battle.players[&victim].tank.health;
    let start = battle.started_at;
    let (outbox, mut receiver) = tokio::sync::mpsc::channel(512);
    let mut delivery = QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
    let mut referee = Actor::named("Arena referee").who_can(simulation);
    referee.attempts_to(|simulation| drive(simulation, &mut delivery, 1, 1));
    for tick in 1..=80 {
        referee.attempts_to(|simulation| {
            simulation.tick_with_delivery(&mut delivery, start + TICK * tick)
        });
        while receiver.try_recv().is_ok() {}
        if referee.ability().active[&id].players[&victim]
            .death
            .is_some()
        {
            break;
        }
    }
    let target = &referee.ability().active[&id].players[&victim];
    let death = target
        .death
        .expect("powered contact pushed the stationary vehicle into water");
    assert_eq!(
        (death.reason, death.attacker, death.hull_health),
        (avatar::DROWNING_ATTACK_REASON, 12, health)
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn drowning_after_separation_credits_the_push_until_the_vehicle_drives_again() {
    use wot_resources::maps::terrain::Terrain as TerrainGeometry;

    for (independently_driven, wait_until_stopped) in [(false, false), (true, false), (true, true)]
    {
        let (id, mut simulation) = prepare(2);
        let (pusher, victim) = (ParticipantId(1), ParticipantId(2));
        let battle = simulation.active.get_mut(&id).unwrap();
        let spacing = battle.players[&victim].tank.collision_extents().0.z * 2.0
            + 2.0 * battle.parameters.contact_skin_metres;
        let edge = if independently_driven { 38 } else { 20 };
        let heights = (0..69_i32)
            .flat_map(|z| std::iter::repeat_n(if z <= edge + 2 { 0 } else { -4_000 }, 69))
            .collect();
        let bank = TerrainGeometry::empty().with_height_tile((0, 0), 64.0, 69, 69, heights);
        battle.ground = Arc::new(terrain::Terrain::new(bank).with_water(
            Vec3::new(1.0, -1.5, edge as f32),
            Vec3::new(63.0, -1.5, 63.0),
        ));
        place(
            battle.players.get_mut(&pusher).unwrap(),
            Vec3::new(32., 0., 8.),
            0.0,
        );
        place(
            battle.players.get_mut(&victim).unwrap(),
            Vec3::new(32., 0., 8. + spacing),
            0.0,
        );
        battle.obstacles = obstacles::Scenery::default();
        battle.parameters.drowning_seconds = 0.5;
        battle.physics = physics::ArenaPhysics::new(
            &battle.ground,
            &battle.obstacles,
            battle.map.bounds,
            battle.parameters,
        )
        .unwrap();
        let start = battle.started_at;
        let (outbox, mut receiver) = tokio::sync::mpsc::channel(512);
        let mut delivery = QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
        let mut referee = Actor::named("Arena referee").who_can(simulation);
        referee.attempts_to(|simulation| drive(simulation, &mut delivery, 1, 1));
        let mut released = false;
        let mut entered_after_separation = false;
        let mut restarted = false;
        for tick in 1..=240 {
            referee.attempts_to(|simulation| {
                simulation.tick_with_delivery(&mut delivery, start + TICK * tick)
            });
            while receiver.try_recv().is_ok() {}
            let battle = &referee.ability().active[&id];
            let target = &battle.players[&victim];
            if matches!(target.drown_warning(), Some(DrownWarning::Danger { .. })) {
                assert!(!battle.physics.touching_vehicles(pusher, victim));
                entered_after_separation = true;
            }
            if target.death.is_some() {
                break;
            }
            if wait_until_stopped
                && released
                && !restarted
                && battle.physics.environmental_pusher(victim).is_none()
            {
                assert!(target.tank.drive_readback().1.abs() < 0.1);
                referee.attempts_to(|simulation| drive(simulation, &mut delivery, 2, 1));
                restarted = true;
            } else if !released && target.tank.position.z > 20.0 {
                assert_eq!(battle.physics.environmental_pusher(victim), Some(12));
                released = true;
                referee.attempts_to(|simulation| {
                    drive(simulation, &mut delivery, 1, crate::domain::movement::BRAKE)
                });
                if independently_driven && !wait_until_stopped {
                    referee.attempts_to(|simulation| drive(simulation, &mut delivery, 2, 1));
                }
            }
        }
        let target = &referee.ability().active[&id].players[&victim];
        assert!(
            released && entered_after_separation && (!wait_until_stopped || restarted),
            "independent={independently_driven}, position={:?}, death={:?}",
            target.tank.position,
            target.death.map(|death| (death.reason, death.attacker))
        );
        let death = target.death.expect("the lead vehicle fell into deep water");
        assert_eq!(
            (death.reason, death.attacker),
            (
                avatar::DROWNING_ATTACK_REASON,
                if independently_driven { 22 } else { 12 }
            )
        );
    }
}
