mod artillery_impacts;
mod artillery_tracers;
mod blast;
mod hit_feedback;
mod replay_shots;
mod siege;
mod spotting_feedback;

use super::*;
use crate::application::{VehicleCommand, VehicleControl};
use opentelemetry_sdk::trace::SpanData;

pub(super) fn flight_battle(target_x: f32) -> (u32, Battle, Arc<ArenaWire>) {
    flight_battle_with_teams(target_x, &[1, 2])
}

fn flight_battle_with_teams(target_x: f32, teams: &[u8]) -> (u32, Battle, Arc<ArenaWire>) {
    flight_battle_with_parameters(target_x, teams, BattleParameters::default())
}

fn flight_battle_with_parameters(
    target_x: f32,
    teams: &[u8],
    parameters: BattleParameters,
) -> (u32, Battle, Arc<ArenaWire>) {
    let (id, mut battle, wire) = prepare_projectile_battle(teams, parameters);
    let gun = &mut battle
        .players
        .get_mut(&SHOOTER)
        .unwrap()
        .tank
        .performance
        .as_mut()
        .unwrap()
        .gun;
    gun.shell_damage.insert(10, 10);
    gun.shell_ballistics.insert(
        10,
        ShellBallistics {
            kind: ShellKind::ArmorPiercing,
            caliber_mm: 90.0,
            penetration_mm: [100.0; 2],
            penetration_randomization: 0.0,
            damage_randomization: 0.0,
            uniform_penetration: true,
            uniform_damage: true,
            far_damage: 10.0,
            damage_limited_range: f32::INFINITY,
            device_damage: [0.0; 2],
            explosive: None,
            speed: 100.0,
            gravity: 0.0,
            normalization: 0.0,
            ricochet_cos: 0.0,
            device_protection: Default::default(),
            trace_ricochet: false,
            obstacle_damage: None,
            obstacle_penetration_loss: None,
        },
    );
    move_target(&mut battle, target_x);
    (id, battle, wire)
}

fn move_target_to(x: f32) -> impl FnOnce(&mut Arena) {
    move |arena| move_target(arena.battle, x)
}

fn move_target(battle: &mut Battle, x: f32) {
    let player = battle.players.get_mut(&VICTIM).unwrap();
    let position = Vec3::new(x, 0.0, 30.0);
    let direction = Vec3::new(0.0, 0.0, -std::f32::consts::FRAC_PI_2);
    player
        .tank
        .sync_physics(position, direction, 0.0, 0.0, true);
    player.vehicle.position = position;
    player.vehicle.direction = direction;
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn native_tracer_crosses_the_view_even_when_the_shooter_is_unspotted() {
    for visible in [false, true] {
        let (id, mut battle, wire) = flight_battle(0.0);
        let shooter = &battle.players[&SHOOTER];
        let entity = shooter.vehicle.entity_id;
        let position = shooter.tank.gun_ray().origin - Vec3::Z * 10.0;
        let viewer = battle.players.get_mut(&VICTIM).unwrap();
        viewer
            .tank
            .sync_physics(position, Vec3::ZERO, 0.0, 0.0, false);
        viewer.vehicle.position = position;
        viewer.vehicle.direction = Vec3::ZERO;
        if visible {
            viewer.visible_vehicles.insert(entity);
        } else {
            viewer.visible_vehicles.remove(&entity);
        }
        let mut delivery = ImpactDelivery::default();
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        assert_eq!(
            official
                .attempts_to(fire_as(SHOOTER, official.asks(battle_start)))
                .unwrap(),
            "launched"
        );
        assert!(delivery.tracer_recipients.contains(&VICTIM));
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn native_scenery_updates_reach_distant_clients_and_persist_for_late_entry() {
    let (_, mut battle, wire) = projectile_battle(&[1, 2, 2]);
    let distant = battle.players.get_mut(&VICTIM).unwrap();
    distant.visible_vehicles.clear();
    distant.tank.position = Vec3::X * 1000.0;
    distant.vehicle.position = distant.tank.position;
    battle.players.get_mut(&NEARBY_VICTIM).unwrap().entered = false;
    battle.obstacles = obstacles::Scenery::test_numbered_mesh(
        Some(0x7f7f_0012),
        obstacles::test_wall_faces(
            [-2.0, 2.0],
            [20.0, 20.0],
            3.0,
            Some((obstacles::FRAGILE_PART, 1)),
        ),
    );
    battle.areas.assign(&battle.obstacles, || 100);
    let mut referee = Actor::named("Scenery referee").who_can(battle);
    let mut delivery = ImpactDelivery::default();
    referee.attempts_to(|battle| {
        let wall = battle
            .obstacles
            .intersect(Vec3::Y, Vec3::Z, 25.0)
            .unwrap()
            .fragment
            .unwrap();
        let broken = battle
            .obstacles
            .damage(wall, 1, scenery::BreakageCause::Shot { yaw: 0.0 });
        battle.publish_breakages(&mut delivery, &wire, &broken);
    });
    let live: HashMap<_, _> = delivery
        .track_updates
        .iter()
        .filter(|(_, kind, _)| *kind == ArenaEntityProperties::ID)
        .map(|(recipient, _, bytes)| (*recipient, bytes))
        .collect();
    assert_eq!(live.len(), 2);
    assert_eq!(live[&VICTIM], live[&SHOOTER]);
    assert!(
        live[&VICTIM]
            .windows(4)
            .any(|bytes| bytes == [1, 0, 0x12, 1])
    );
    assert!(
        delivery
            .track_updates
            .iter()
            .all(|(seat, _, _)| *seat != NEARBY_VICTIM)
    );

    let mut late = ImpactDelivery::default();
    assert_eq!(
        referee
            .asks(|battle| battle.areas.snapshot(&mut late, &wire, NEARBY_VICTIM))
            .unwrap(),
        1
    );
    let [(NEARBY_VICTIM, CreateArenaEntity::ID, bytes)] = late.track_updates.as_slice() else {
        panic!("expected the broken chunk at entry");
    };
    let chunk = <CreateArenaEntity as Codec<()>>::read(&mut bytes.as_slice(), &()).unwrap();
    assert_eq!(chunk.entity_id, 100);
    assert_eq!(&chunk.properties, live[&VICTIM]);
}

fn record_flight(run: impl FnOnce()) -> Vec<SpanData> {
    let analyst = telemetry_analyst("training-shell-flight");
    run();
    analyst.asks(finished_spans)
}

fn field(span: &SpanData, key: &str) -> String {
    span.attributes
        .iter()
        .rfind(|field| field.key.as_str() == key)
        .unwrap()
        .value
        .to_string()
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn combat_rng_controls_shot_deviation_from_command_through_impact() {
    for rng_enabled in [false, true] {
        let spans = record_flight(|| {
            let parameters = BattleParameters::from_overrides(
                &[("combat_rng".into(), f64::from(rng_enabled))].into(),
            )
            .unwrap();
            let (id, mut battle, wire) = flight_battle_with_parameters(10.0, &[1, 2], parameters);
            let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
            tank.performance.as_mut().unwrap().gun.base_dispersion_angle = Some(0.06);
            tank.aim_at(crate::domain::vehicle::Aim::HullAngles {
                yaw: 0.1,
                pitch: 0.25,
            });
            tank.advance_gun(1.0);
            let center = tank.gun_ray();
            let mut delivery = ImpactDelivery::default();
            let request = tracing::info_span!("test.shoot_command");
            let now = battle.started_at;
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            fastrand::seed(43);
            for expected in ["launched", "reloading"] {
                let outcome = official.attempts_to(shoot_command(11, now, &request));
                assert_eq!(outcome, expected);
            }
            let &[(start, velocity)] = delivery.tracer_paths.as_slice() else {
                panic!("expected one tracer");
            };
            assert_eq!(start, center.origin);
            assert!((velocity.length() - center.speed).abs() < 0.001);
            if rng_enabled {
                assert_ne!(velocity, center.direction * center.speed);
                let direction = velocity.normalize();
                let slope =
                    direction.cross(center.direction).length() / direction.dot(center.direction);
                assert!(slope > 0.0 && slope <= 0.06);
            } else {
                assert_eq!(velocity, center.direction * center.speed);
            }
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(advance_shells_to(now + Duration::from_secs(2)));
            let &[impact] = delivery.ground_impacts.as_slice() else {
                panic!("expected one impact on the ground");
            };
            assert!(impact.abs_diff_eq(start - velocity * (start.y / velocity.y), 0.02));
        });
        let request = spans
            .iter()
            .find(|s| s.name == "test.shoot_command")
            .unwrap();
        for (command_outcome, shot_outcome) in
            [("launched", "ground_impact"), ("reloading", "reloading")]
        {
            let control = spans
                .iter()
                .find(|s| {
                    s.name == "battles.control" && field(s, "output.outcome") == command_outcome
                })
                .unwrap();
            assert_eq!(control.parent_span_id, request.span_context.span_id());
            let shot = spans
                .iter()
                .find(|s| {
                    s.name == "battles.shot" && s.parent_span_id == control.span_context.span_id()
                })
                .unwrap();
            assert_eq!(field(shot, "output.outcome"), shot_outcome);
            assert_eq!(
                field(shot, "input.battle.combat_rng"),
                rng_enabled.to_string()
            );
            if command_outcome == "launched" {
                let dispersion: f32 = field(shot, "input.gun.dispersion_radians").parse().unwrap();
                let deviation: f32 = field(shot, "output.shot.deviation_radians")
                    .parse()
                    .unwrap();
                assert_eq!(dispersion, if rng_enabled { 0.06 } else { 0.0 });
                assert_eq!(deviation > 0.0, rng_enabled);
                for delivery in ["test.tracer_delivery", "test.scene_impact_delivery"] {
                    assert!(
                        spans.iter().any(|s| s.name == delivery
                            && s.parent_span_id == shot.span_context.span_id())
                    );
                }
            } else {
                assert!(
                    shot.attributes
                        .iter()
                        .all(|field| field.key.as_str() != "output.shot.deviation_radians")
                );
            }
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn roof_down_shooter_can_fire_in_midair_until_terrain_supports_it() {
    let spans = record_flight(|| {
        let (id, mut battle, wire) = flight_battle(10.0);
        battle.physics = physics::ArenaPhysics::new(
            &battle.ground,
            &battle.obstacles,
            [Vec2::splat(-50.0), Vec2::splat(50.0)],
            battle.parameters,
        )
        .unwrap();
        let shooter = battle.players.get_mut(&SHOOTER).unwrap();
        let position = Vec3::Y * 6.0;
        let roof_down = Vec3::X * std::f32::consts::PI;
        shooter
            .tank
            .sync_physics(position, roof_down, 0.0, 0.0, false);
        shooter.vehicle.position = position;
        shooter.vehicle.direction = roof_down;
        let avatar_id = shooter.avatar_id;
        let mut delivery = ImpactDelivery::default();
        for tick in 1..=25 {
            let time = f64::from(tick) * TICK.as_secs_f64();
            battle.physics.advance(
                TICK.as_secs_f32(),
                time,
                &battle.ground,
                &mut battle.obstacles,
                &mut battle.players,
                RoundPhase::Battle,
            );
            if tick == 1 || tick == 25 {
                assert!(battle.players[&SHOOTER].tank.is_roof_down());
                let contact = battle.physics.body_supported_by_world(SHOOTER);
                assert_eq!(contact, tick == 25);
                let request = tracing::info_span!("test.roof_down_shoot");
                let now = battle.started_at + TICK * tick;
                let mut official = referee(id, &wire, &mut battle, &mut delivery);
                let outcome = official.attempts_to(shoot_command(avatar_id, now, &request));
                assert_eq!(
                    outcome,
                    if contact {
                        "vehicle_overturned"
                    } else {
                        "launched"
                    }
                );
            }
        }
        assert_eq!(delivery.tracers.len(), 1);
    });
    for (outcome, contact) in [("launched", "false"), ("vehicle_overturned", "true")] {
        let control = spans
            .iter()
            .find(|span| span.name == "battles.control" && field(span, "output.outcome") == outcome)
            .unwrap();
        let shot = spans
            .iter()
            .find(|span| {
                span.name == "battles.shot" && span.parent_span_id == control.span_context.span_id()
            })
            .unwrap();
        assert!(spans.iter().any(|span| span.name == "test.roof_down_shoot"
            && span.span_context.span_id() == control.parent_span_id));
        let tracer_delivered = spans.iter().any(|span| {
            span.name == "test.tracer_delivery"
                && span.parent_span_id == shot.span_context.span_id()
        });
        assert_eq!(tracer_delivered, outcome == "launched");
        assert_eq!(field(shot, "input.vehicle.roof_ground_contact"), contact);
        assert_eq!(field(shot, "output.outcome"), outcome);
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn tank_can_leave_the_shell_path_after_launch() {
    let spans = record_flight(|| {
        let (id, mut battle, wire) = flight_battle(0.0);
        let launch = battle.started_at;
        let at = |millis| launch + Duration::from_millis(millis);
        let mut delivery = ImpactDelivery::default();

        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        assert_eq!(
            official.attempts_to(fire_as(SHOOTER, at(0))).unwrap(),
            "launched"
        );
        official.attempts_to(advance_shells_to(at(100)));
        assert_eq!(official.asks(health_of(VICTIM)), 100);

        official.attempts_to(move_target_to(2.5));
        official.attempts_to(advance_shells_to(at(200)));
        official.attempts_to(advance_shells_to(at(2000)));
        assert_eq!(official.asks(health_of(VICTIM)), 100);
        assert_eq!(official.asks(feedback).tracers.len(), 1);
        assert!(official.asks(feedback).indicators.is_empty());
        assert!(official.asks(feedback).stops.is_empty());
    });
    let shot = spans
        .iter()
        .find(|span| span.name == "battles.shot")
        .unwrap();
    assert_eq!(field(shot, "output.outcome"), "range_expired");
    assert_eq!(
        field(shot, "output.projectile.termination"),
        "range_expired"
    );
    let flight_seconds: f32 = field(shot, "output.projectile.flight_seconds")
        .parse()
        .unwrap();
    assert!((flight_seconds - 1.0).abs() < 0.001);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn shell_can_hit_a_tank_crossing_its_path_between_pose_updates() {
    let spans = record_flight(|| {
        let (id, mut battle, wire) = flight_battle(-1.2);
        let launch = battle.started_at;
        let at = |millis| launch + Duration::from_millis(millis);
        let mut delivery = ImpactDelivery::default();
        let request = tracing::info_span!("test.shoot_command");
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        assert_eq!(
            official.attempts_to(shoot_command(11, at(0), &request)),
            "launched"
        );
        official.attempts_to(advance_shells_to(at(245)));
        assert_eq!(official.asks(health_of(VICTIM)), 100);
        assert!(official.asks(feedback).indicators.is_empty());

        // The shell passes through the hull's interpolated pose around 295 ms.
        // At both sampled poses the hull is clear of the shell's path.
        official.attempts_to(move_target_to(1.2));
        official.attempts_to(advance_shells_to(at(345)));
        assert_eq!(official.asks(health_of(VICTIM)), 90);
        let [(shot_id, false, _)] = delivery.tracers.as_slice() else {
            panic!("expected one tracer for the fired shot");
        };
        assert_eq!(delivery.stops, [*shot_id]);
        assert!(matches!(
            delivery.indicators.as_slice(),
            [(
                VICTIM,
                AvatarUpdate::HitDirection {
                    damage: 10,
                    blocked: false,
                    ..
                }
            )]
        ));
    });

    let span = |name| spans.iter().find(|span| span.name == name).unwrap();
    let request = span("test.shoot_command");
    let control = span("battles.control");
    let shot = span("battles.shot");
    let feedback = span("test.hit_direction_delivery");
    assert_eq!(control.parent_span_id, request.span_context.span_id());
    assert_eq!(shot.parent_span_id, control.span_context.span_id());
    assert_eq!(feedback.parent_span_id, shot.span_context.span_id());
    assert_eq!(
        feedback.span_context.trace_id(),
        request.span_context.trace_id()
    );
    for (key, value) in [
        ("ddd.bounded_context.name", "battles"),
        ("output.outcome", "penetrated"),
        ("output.projectile.termination", "vehicle_contact"),
        ("output.target.entity_id", "22"),
        ("output.damage", "10"),
    ] {
        assert_eq!(field(shot, key), value, "incorrect {key}");
    }
    let flight_seconds: f32 = field(shot, "output.projectile.flight_seconds")
        .parse()
        .unwrap();
    assert!((flight_seconds - 0.295).abs() < 0.001);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn penetrating_a_screen_does_not_apply_hull_damage_early() {
    let (id, mut battle, wire) = flight_battle(0.0);
    add_screen_before_hull(&mut battle);

    let launch = battle.started_at;
    let at = |millis| launch + Duration::from_millis(millis);
    let mut delivery = ImpactDelivery::default();
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    assert_eq!(
        official.attempts_to(fire_as(SHOOTER, at(0))).unwrap(),
        "launched"
    );
    // At 100 m/s the shell reaches the screen at 275 ms and the hull at 295 ms.
    official.attempts_to(advance_shells_to(at(280)));
    assert_eq!(official.asks(health_of(VICTIM)), 100);
    assert!(official.asks(feedback).stops.is_empty());

    official.attempts_to(advance_shells_to(at(350)));
    assert_eq!(official.asks(health_of(VICTIM)), 90);
    assert_eq!(official.asks(feedback).stops.len(), 1);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn one_round_can_cross_a_front_vehicles_screen_but_stops_in_its_main_armor() {
    for front_is_screen in [true, false] {
        let (id, mut battle, wire) = flight_battle_with_teams(0.0, &[1, 2, 2]);
        let ray = battle.players[&SHOOTER].tank.gun_ray();
        for (seat, distance) in [(VICTIM, 10.0), (NEARBY_VICTIM, 22.0)] {
            let tank = &mut battle.players.get_mut(&seat).unwrap().tank;
            tank.performance.as_mut().unwrap().armor = Default::default();
            let center = ray.origin + ray.direction * distance;
            tank.position = center;
            mount_test_plate(&mut battle, seat, 1, center, -ray.direction, false);
        }
        let front = battle.players.get_mut(&VICTIM).unwrap();
        let mounted = front.tank.performance.as_mut().unwrap().armor[1]
            .as_mut()
            .unwrap();
        for face in &mut Arc::get_mut(&mut mounted.mesh).unwrap().triangles {
            face.plate.once = true;
            face.plate.thickness_mm = 25.0;
            if front_is_screen {
                face.plate.damage_factor = 0.0;
            }
        }

        let mut delivery = ImpactDelivery::default();
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(launch_from_control);
        let end = official.asks(battle_start) + Duration::from_secs(1);
        official.attempts_to(advance_shells_to(end));

        let result_targets = delivery
            .shot_results
            .iter()
            .map(|(peer, result)| {
                assert_eq!(*peer, SHOOTER);
                result.vehicleID
            })
            .collect::<Vec<_>>();
        let (first_health, second_health) = if front_is_screen {
            assert_eq!(result_targets, [22, 32]);
            (100, 90)
        } else {
            assert_eq!(result_targets, [22]);
            (90, 100)
        };
        assert_eq!(battle.players[&VICTIM].tank.health, first_health);
        assert_eq!(battle.players[&NEARBY_VICTIM].tank.health, second_health);
        assert_eq!(delivery.tracers.len(), 1);
        assert_eq!(delivery.stops, [delivery.tracers[0].0]);
    }
}

fn add_screen_before_hull(battle: &mut Battle) {
    let target = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
    let mounted = target.performance.as_mut().unwrap().armor[1]
        .as_mut()
        .unwrap();
    let mesh = Arc::get_mut(&mut mounted.mesh).unwrap();
    let screen = mesh.triangles.iter().map(|triangle| ArmorTriangle {
        vertices: triangle.vertices.map(|vertex| vertex - Vec3::X * 2.0),
        material: 2,
        plate: ArmorPlate {
            damage_factor: 0.0,
            once: true,
            ..triangle.plate
        },
    });
    let screen: Vec<_> = screen.collect();
    mesh.bounds[0].x -= 2.0;
    mesh.triangles.extend(screen);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn another_shell_breaking_cover_preserves_penetration_spent_on_a_vehicles_screen() {
    let (id, mut battle, wire) = flight_battle_with_teams(0.0, &[1, 2, 1]);
    add_screen_before_hull(&mut battle);
    battle.obstacles = obstacles::Scenery::test_mesh(obstacles::test_wall_faces(
        [3.0, 5.0],
        [28.5; 2],
        3.0,
        Some((obstacles::FRAGILE_PART, 20)),
    ));
    let gun = &mut battle
        .players
        .get_mut(&SHOOTER)
        .unwrap()
        .tank
        .performance
        .as_mut()
        .unwrap()
        .gun;
    let shell = gun.shell_ballistics.get_mut(&10).unwrap();
    shell.penetration_mm = [19.0; 2];
    shell.obstacle_damage = Some(20.0);
    let gun = gun.clone();
    let other = &mut battle.players.get_mut(&NEARBY_VICTIM).unwrap().tank;
    other.performance.as_mut().unwrap().gun = gun;
    other.sync_physics(Vec3::X * 4.0, Vec3::ZERO, 0.0, 0.0, true);
    let mut delivery = ImpactDelivery::default();
    for player in [SHOOTER, NEARBY_VICTIM] {
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        assert_eq!(
            official
                .attempts_to(fire_as(player, official.asks(battle_start)))
                .unwrap(),
            "launched"
        );
    }
    let end = battle.started_at + Duration::from_millis(350);
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(advance_shells_to(end));
    assert_eq!(official.asks(feedback).ground_impacts.len(), 1);
    assert_eq!(official.asks(feedback).stops.len(), 1);
    assert_eq!(official.asks(health_of(VICTIM)), 100);
    assert!(
        delivery
            .shot_results
            .iter()
            .any(|(peer, result)| *peer == SHOOTER && result.hitFlags & (1 << 5) != 0)
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn shell_checks_whether_cover_is_intact_when_it_arrives() {
    for cover_destroyed in [false, true] {
        let (id, mut battle, wire) = flight_battle(0.0);
        battle
            .players
            .get_mut(&SHOOTER)
            .unwrap()
            .tank
            .performance
            .as_mut()
            .unwrap()
            .gun
            .shell_ballistics
            .get_mut(&10)
            .unwrap()
            .kind = ShellKind::HollowCharge {
            jet_loss_per_metre: 0.5,
        };
        battle.obstacles = obstacles::Scenery::test_mesh(obstacles::test_wall_faces(
            [-2.0, 2.0],
            [20.0, 20.0],
            3.0,
            Some((obstacles::FRAGILE_PART, 1)),
        ));
        let wall = battle
            .obstacles
            .intersect(Vec3::Y, Vec3::Z, 25.0)
            .unwrap()
            .fragment
            .unwrap();
        let launch = battle.started_at;
        let at = |millis| launch + Duration::from_millis(millis);
        let mut delivery = ImpactDelivery::default();

        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        assert_eq!(
            official.attempts_to(fire_as(SHOOTER, at(0))).unwrap(),
            "launched"
        );
        official.attempts_to(advance_shells_to(at(150)));
        assert_eq!(battle.obstacles.remaining_health(wall), 1);
        assert_eq!(battle.players[&VICTIM].tank.health, 100);
        if cover_destroyed {
            assert_eq!(
                battle
                    .obstacles
                    .damage(wall, 1, scenery::BreakageCause::Shot { yaw: 0.0 })
                    .len(),
                1
            );
        }

        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(advance_shells_to(at(250)));
        assert_eq!(battle.obstacles.remaining_health(wall), 0);
        assert_eq!(battle.players[&VICTIM].tank.health, 100);

        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(advance_shells_to(at(350)));
        assert_eq!(
            official.asks(health_of(VICTIM)),
            if cover_destroyed { 90 } else { 100 }
        );
        assert_eq!(
            official.asks(feedback).stops.len(),
            usize::from(cover_destroyed)
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn capable_round_damages_the_vehicle_behind_a_fragment_on_the_same_shot() {
    for (can_continue, obstacle_hp, expected_hp) in
        [(true, 10, 90), (true, 11, 100), (false, 10, 100)]
    {
        let (id, mut battle, wire) = flight_battle(0.0);
        battle.obstacles = obstacles::Scenery::test_mesh(obstacles::test_wall_faces(
            [-2.0, 2.0],
            [20.0, 20.0],
            3.0,
            Some((obstacles::FRAGILE_PART, obstacle_hp)),
        ));
        let wall = battle
            .obstacles
            .intersect(Vec3::Y, Vec3::Z, 25.0)
            .unwrap()
            .fragment
            .unwrap();
        let shooter = battle.players.get_mut(&SHOOTER).unwrap();
        let shell = shooter
            .tank
            .performance
            .as_mut()
            .unwrap()
            .gun
            .shell_ballistics
            .get_mut(&10)
            .unwrap();
        shell.kind = ShellKind::HighExplosive {
            shield_penetration: true,
            obstacle_penetration: can_continue,
        };
        shell.obstacle_penetration_loss = Some(1.0);
        let mut delivery = ImpactDelivery::default();
        let launch = battle.started_at;
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        assert_eq!(
            official.attempts_to(fire_as(SHOOTER, launch)).unwrap(),
            "launched"
        );
        official.attempts_to(advance_shells_to(launch + Duration::from_millis(350)));
        assert_eq!(battle.obstacles.remaining_health(wall), obstacle_hp - 10);
        assert_eq!(battle.players[&VICTIM].tank.health, expected_hp);
    }
}

fn shoot_command(
    entity_id: u32,
    at: Instant,
    request: &tracing::Span,
) -> impl FnOnce(&mut Arena) -> &'static str + '_ {
    move |arena| {
        request.in_scope(|| {
            arena.battle.control(
                arena.delivery,
                arena.wire,
                arena.id,
                VehicleControl {
                    participant: SHOOTER,
                    entity_id,
                    method: "vehicle_shoot".into(),
                    argument_count: 0,
                    command: VehicleCommand::Shoot,
                },
                at,
                request,
            )
        })
    }
}

fn launch_from_control(arena: &mut Arena) {
    let request = tracing::info_span!("test.shoot_command");
    assert_eq!(
        shoot_command(11, arena.battle.started_at, &request)(arena),
        "launched"
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU destruction and entity definitions"]
fn shot_crosses_only_eligible_cover_and_spends_penetration_once_per_fragment() {
    let ap = ShellKind::ArmorPiercing;
    let heat = ShellKind::HollowCharge {
        jet_loss_per_metre: 0.5,
    };
    let he = |can_pass| ShellKind::HighExplosive {
        shield_penetration: true,
        obstacle_penetration: can_pass,
    };
    // Two 19 HP walls cost 25 mm each. The target presents 10 mm of armor.
    for (kind, wall_hp, penetration, override_loss, expected_passes, hp_loss) in [
        (ap, 19, 61.0, None, 2, 10),
        (he(true), 19, 61.0, None, 2, 10),
        (ap, 19, 59.0, None, 2, 0),
        (ap, 19, 50.0, None, 1, 0),
        (ap, 19, 25.0, None, 0, 0),
        (ap, 20, 200.0, None, 0, 0),
        (heat, 19, 200.0, None, 0, 0),
        (he(false), 19, 200.0, None, 0, 0),
        (ap, 19, 11.0, Some(0.0), 2, 10),
    ] {
        let spans = record_flight(|| {
            let (id, mut battle, wire) = flight_battle(0.0);
            let walls = [(8.0, 73), (20.0, 74)]
                .into_iter()
                .flat_map(|(z, part)| {
                    obstacles::test_wall_faces([-2.0, 2.0], [z, z], 3.0, Some((part, wall_hp)))
                })
                .collect();
            battle.obstacles = obstacles::Scenery::test_mesh(walls);
            let gun = &mut battle
                .players
                .get_mut(&SHOOTER)
                .unwrap()
                .tank
                .performance
                .as_mut()
                .unwrap()
                .gun;
            let shell = gun.shell_ballistics.get_mut(&10).unwrap();
            shell.kind = kind;
            shell.penetration_mm = [penetration; 2];
            shell.obstacle_damage = Some(20.0);
            shell.obstacle_penetration_loss = override_loss;
            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            let end = official.asks(battle_start) + Duration::from_millis(350);
            official.attempts_to(advance_shells_to(end));
            assert_eq!(official.asks(health_of(VICTIM)), 100 - hp_loss);
            assert_eq!(
                delivery.shot_results.len(),
                usize::from(expected_passes == 2)
            );
            assert!(
                delivery
                    .shot_results
                    .iter()
                    .all(|(recipient, _)| *recipient == SHOOTER)
            );
            assert_eq!(
                delivery.scene_impact_details.len(),
                usize::from(expected_passes < 2)
            );
            assert_eq!(delivery.stops.len(), usize::from(expected_passes == 2));
            assert_eq!(delivery.tracers.len(), 1);
        });
        let shot = spans
            .iter()
            .find(|span| span.name == "battles.shot")
            .unwrap();
        let passes = shot
            .attributes
            .iter()
            .rfind(|field| field.key.as_str() == "output.obstacles_pierced.count")
            .map_or(0, |field| field.value.to_string().parse::<usize>().unwrap());
        assert_eq!(passes, expected_passes);
        if passes > 0 {
            let loss: f32 = field(shot, "output.obstacle.penetration_loss_mm")
                .parse()
                .unwrap();
            assert_eq!(loss, override_loss.unwrap_or(25.0));
        }
        let terminal = if passes == 2 {
            "test.shot_result_delivery"
        } else {
            "test.scene_impact_delivery"
        };
        let delivery = spans.iter().find(|span| span.name == terminal).unwrap();
        assert_eq!(delivery.parent_span_id, shot.span_context.span_id());
        let request = spans
            .iter()
            .find(|span| span.name == "test.shoot_command")
            .unwrap();
        let control = spans
            .iter()
            .find(|span| span.name == "battles.control")
            .unwrap();
        assert_eq!(shot.parent_span_id, control.span_context.span_id());
        assert_eq!(control.parent_span_id, request.span_context.span_id());
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn lethal_shot_stops_track_and_engine_countdowns_for_the_driver_and_observer() {
    use wot_shared_kernel::Device;

    let spans = record_flight(|| {
        let (id, mut battle, wire) = flight_battle_with_teams(0.0, &[1, 2, 2]);
        let now = battle.started_at;
        let mut delivery = ImpactDelivery::default();
        battle.players.get_mut(&NEARBY_VICTIM).unwrap().tank.health = 0;
        assert_eq!(
            battle.spectate(&mut delivery, &wire, NEARBY_VICTIM, 22, "requested"),
            "spectating"
        );
        let target = battle.players.get_mut(&VICTIM).unwrap();
        let devices = [Device::TrackLeft, Device::Engine, Device::Gun];
        let strikes = devices.map(|device| Some(break_device(device, 10.0)));
        target.tank.health = 5;
        let critical = target.apply_impact_criticals(&strikes, 1.0, now, &tracing::Span::none());
        assert!(
            devices
                .iter()
                .all(|&device| target.tank.condition.repair(device).is_some())
        );
        wire.publish_device_damage(
            &mut delivery,
            VICTIM,
            &target.tank,
            critical.hud_events(),
            wire::DamageInfoSource::Shot(12),
            (now, 0.0),
        )
        .unwrap();
        let repairs = |delivery: &ImpactDelivery| {
            owner_device_updates(delivery, &wire, VICTIM, "destroyedDevicesIsRepairing")
        };
        let started = repairs(&delivery);
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].len(), 2);
        assert!(
            started[0]
                .iter()
                .all(|row| row["timeLeft"] == ScriptValue::Float32(10.0))
        );
        delivery.track_updates.clear();

        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(launch_from_control);
        official.attempts_to(advance_shells_to(now + Duration::from_secs(1)));
        let stopped = repairs(&delivery);
        let [rows] = stopped.as_slice() else {
            panic!("expected one repair cancellation update")
        };
        let extras = [wire.track_extras[0], wire.engine_and_fuel_extras()[0]];
        assert_eq!(rows.len(), extras.len());
        for (row, extra) in rows.iter().zip(extras) {
            assert_eq!(row["extraIndex"], ScriptValue::UInt8(extra));
            assert_eq!(row["timeLeft"], ScriptValue::Float32(0.0));
            assert_eq!(row["endTime"], ScriptValue::Float32(0.0));
        }
        let own = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
        let index = own
            .properties
            .iter()
            .position(|p| p.name.as_ref() == "destroyedDevicesIsRepairing")
            .unwrap() as u16;
        let property_bytes = |recipient, root: u16| {
            delivery
                .track_updates
                .iter()
                .filter(|(peer, kind, data)| {
                    *peer == recipient
                        && *kind == NrlData::ID
                        && data.starts_with(&(root + 2u16 + index).to_be_bytes())
                })
                .map(|(_, _, data)| &data[2..])
                .collect::<Vec<_>>()
        };
        assert_eq!(
            property_bytes(VICTIM, 1024),
            property_bytes(NEARBY_VICTIM, 3072)
        );
        let vehicle = wire.dispatch.entity_from_name("Vehicle").unwrap().1;
        let health_property = vehicle
            .properties
            .iter()
            .position(|p| p.name.as_ref() == "health")
            .unwrap() as u8;
        for (recipient, root) in [(VICTIM, 1024u16), (NEARBY_VICTIM, 3072)] {
            let node = (root + 2 + index).to_be_bytes();
            let stopped = delivery
                .track_updates
                .iter()
                .position(|(peer, kind, bytes)| {
                    *peer == recipient && *kind == NrlData::ID && bytes.starts_with(&node)
                })
                .unwrap();
            let destroyed = delivery
                .track_updates
                .iter()
                .position(|(peer, kind, bytes)| {
                    *peer == recipient
                        && *kind == ArenaEntityProperties::ID
                        && bytes.as_slice() == [1, health_property, 0, 0]
                })
                .unwrap();
            assert!(
                stopped < destroyed,
                "repair animation must stop before the native damage panel closes"
            );
        }
        let victim = &battle.players[&VICTIM];
        assert_eq!(victim.tank.health, 0);
        assert!(!victim.tank.condition.active());
        assert!(
            devices
                .iter()
                .all(|&device| victim.tank.condition.repair(device).is_none())
        );
        delivery.track_updates.clear();
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(resolve_damage_at(now + Duration::from_secs(11)));
        assert!(repairs(&delivery).is_empty());
        assert!(
            devices
                .iter()
                .all(|&device| battle.players[&VICTIM].tank.condition.disabled(device))
        );
    });
    let death = spans
        .iter()
        .find(|s| s.name == "battles.vehicle_death")
        .unwrap();
    let shot = spans.iter().find(|s| s.name == "battles.shot").unwrap();
    assert_eq!(field(death, "output.repair_countdowns.cancelled"), "2");
    assert_eq!(death.parent_span_id, shot.span_context.span_id());
    assert!(spans.iter().any(
        |s| s.name == "test.track_delivery" && s.parent_span_id == death.span_context.span_id()
    ));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn lethal_burn_stops_a_track_repair_due_on_the_same_tick() {
    use crate::domain::devices::FireOrigin;
    use wot_shared_kernel::Device;

    let spans = record_flight(|| {
        let (id, mut battle, wire) = flight_battle(0.0);
        let now = battle.started_at;
        let interval = battle.parameters.fire_tick_seconds;
        let target = battle.players.get_mut(&VICTIM).unwrap();
        let strikes = [
            Some(break_device(Device::TrackLeft, interval)),
            Some(break_device(Device::Fuel, 10.0)),
        ];
        let cause = tracing::info_span!("test.ignite_vehicle");
        let critical = target.apply_impact_criticals(&strikes, 1.0, now, &cause);
        target.tank.health = 1;
        target.active_fire = Some(vehicle_damage::ActiveFire {
            attacker: 12,
            origin: critical.fire_started.unwrap(),
            started_at: 0.0,
            span: cause,
        });
        assert_eq!(critical.fire_started, Some(FireOrigin::Fuel));
        let mut delivery = ImpactDelivery::default();
        wire.publish_device_damage(
            &mut delivery,
            VICTIM,
            &target.tank,
            critical.hud_events(),
            wire::DamageInfoSource::Shot(12),
            (now, 0.0),
        )
        .unwrap();
        delivery.track_updates.clear();
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(resolve_damage_at(now + Duration::from_secs_f32(interval)));
        let [results] = official.asks(feedback).results.as_slice() else {
            panic!("expected one burn result")
        };
        assert_eq!(results.players[0].damage_dealt, 1);
        assert_eq!(
            results.players[0].details[&22].death_reason,
            Some(avatar::FIRE_ATTACK_REASON)
        );
        assert_eq!(official.asks(health_of(VICTIM)), 0);
        assert!(
            battle.players[&VICTIM]
                .tank
                .condition
                .disabled(Device::TrackLeft)
        );
        let updates = owner_device_updates(&delivery, &wire, VICTIM, "destroyedDevicesIsRepairing");
        let [rows] = updates.as_slice() else {
            panic!("expected one final repair update")
        };
        assert_eq!(rows.len(), 2);
        for (row, extra) in rows
            .iter()
            .zip([wire.track_extras[0], wire.engine_and_fuel_extras()[1]])
        {
            assert_eq!(row["extraIndex"], ScriptValue::UInt8(extra));
            assert_eq!(row["timeLeft"], ScriptValue::Float32(0.0));
        }
        assert!(owner_device_updates(&delivery, &wire, VICTIM, "vehicleDamageInfoList").is_empty());
    });
    let death = spans
        .iter()
        .find(|s| s.name == "battles.vehicle_death")
        .unwrap();
    assert_eq!(field(death, "output.repair_countdowns.cancelled"), "2");
    let burn = spans
        .iter()
        .find(|s| s.name == "battles.vehicle_damage_tick")
        .unwrap();
    assert_eq!(death.parent_span_id, burn.span_context.span_id());
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn wrecks_and_protected_allies_stop_shells_before_the_vehicle_behind() {
    for (team, wreck, friendly_fire, penetration, outcome) in [
        (2, true, true, 100.0, "wreck_impact"),
        (2, true, true, 0.1, "wreck_impact"),
        (1, true, false, 100.0, "wreck_impact"),
        (1, false, false, 100.0, "friendly_fire_disabled"),
        (1, false, true, 100.0, "penetrated"),
    ] {
        let spans = record_flight(|| {
            let (id, mut battle, wire) = flight_battle_with_teams(0.0, &[1, team, 2]);
            battle.parameters.friendly_fire = friendly_fire;
            battle
                .players
                .get_mut(&SHOOTER)
                .unwrap()
                .tank
                .performance
                .as_mut()
                .unwrap()
                .gun
                .shell_ballistics
                .get_mut(&10)
                .unwrap()
                .penetration_mm = [penetration; 2];
            battle.players.get_mut(&VICTIM).unwrap().tank.health = if wreck { 0 } else { 100 };
            let ray = battle.players[&SHOOTER].tank.gun_ray();
            mount_test_plate(
                &mut battle,
                NEARBY_VICTIM,
                1,
                ray.origin + Vec3::Z * 40.0,
                Vec3::NEG_Z,
                false,
            );
            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            official.attempts_to(advance_shells_to(
                official.asks(battle_start) + Duration::from_secs(1),
            ));
            assert_eq!(official.asks(health_of(NEARBY_VICTIM)), 100);
            assert_eq!(
                official.asks(health_of(VICTIM)),
                if wreck {
                    0
                } else if friendly_fire {
                    90
                } else {
                    100
                }
            );
            assert_eq!(official.asks(feedback).stops.len(), 1);
            assert!(!official.asks(feedback).impacts.is_empty());
            assert_eq!(
                delivery.damage_logs,
                if !wreck && friendly_fire { 2 } else { 0 }
            );
            if wreck {
                let [(SHOOTER, result)] = delivery.shot_results.as_slice() else {
                    panic!("expected one result for the visible wreck");
                };
                assert_eq!(result.vehicleID, 22);
                assert_eq!(
                    result.hitFlags,
                    if penetration >= 100.0 {
                        0x0010_0012
                    } else {
                        0x0010_0022
                    }
                );
                assert!(delivery.indicators.is_empty());
            }
            if wreck || !friendly_fire {
                let (_, args) = delivery
                    .impacts
                    .iter()
                    .find(|(peer, _)| *peer == VICTIM)
                    .unwrap();
                let ScriptValue::Seq(points) = &args[1] else {
                    panic!("expected hit points")
                };
                let [ScriptValue::Dict(hit)] = points.as_slice() else {
                    panic!("expected a hull impact")
                };
                let ScriptValue::UInt64(segment) = hit["segment"] else {
                    panic!("expected impact segment")
                };
                let ScriptValue::UInt32(params) = hit["params"] else {
                    panic!("expected impact parameters")
                };
                let expected = match (wreck, penetration >= 100.0) {
                    (true, true) => (0, 0),
                    (true, false) => (3, 3),
                    (false, _) => (3, 4),
                };
                assert_eq!((segment as u8, params & 0xf), expected);
            }
            assert!(battle.players[&VICTIM].death.is_none());
        });
        let shot = spans
            .iter()
            .find(|span| span.name == "battles.shot")
            .unwrap();
        assert_eq!(
            field(shot, "input.battle.friendly_fire"),
            friendly_fire.to_string()
        );
        assert_eq!(field(shot, "output.target.entity_id"), "22");
        assert_eq!(
            field(shot, "output.projectile.termination"),
            "vehicle_contact"
        );
        assert_eq!(field(shot, "output.outcome"), outcome);
        assert!(spans.iter().any(|span| span.name == "test.impact_delivery"
            && span.parent_span_id == shot.span_context.span_id()));
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn vertical_shot_clears_its_own_roof_then_falls_back_onto_the_shooter() {
    let spans = record_flight(|| {
        let (id, mut battle, wire) = flight_battle(0.0);
        let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
        tank.health = 10;
        let gun = &mut tank.performance.as_mut().unwrap().gun;
        let pitch = -std::f32::consts::FRAC_PI_2;
        gun.min_pitch = vec![(0.0, pitch), (1.0, pitch)];
        let shell = gun.shell_ballistics.get_mut(&10).unwrap();
        shell.speed = 10.0;
        shell.gravity = 10.0;
        tank.aim_at(crate::domain::vehicle::Aim::HullAngles { yaw: 0.0, pitch });
        tank.advance_gun(2.0);
        let ray = tank.gun_ray();
        assert!(ray.direction.y > 0.999);
        mount_test_plate(
            &mut battle,
            SHOOTER,
            1,
            ray.origin + Vec3::Y * 0.3,
            Vec3::Y,
            false,
        );
        let mut delivery = ImpactDelivery::default();
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(launch_from_control);
        let now = official.asks(battle_start);
        official.attempts_to(advance_shells_to(now + Duration::from_secs(1)));
        assert_eq!(official.asks(health_of(SHOOTER)), 10);
        assert!(official.asks(feedback).stops.is_empty());
        official.attempts_to(advance_shells_to(now + Duration::from_secs(2)));
        let shooter = &battle.players[&SHOOTER];
        assert_eq!(shooter.tank.health, 0);
        assert_eq!(shooter.death.unwrap().attacker, shooter.vehicle.entity_id);
        assert_eq!(
            battle.round.outcome(),
            Some(RoundOutcome::Elimination(RoundWinner::TeamTwo))
        );
        assert_eq!(delivery.damage_logs, 1);
        assert!(delivery.shot_results.is_empty());
        assert!(matches!(
            delivery.indicators.as_slice(),
            [(
                SHOOTER,
                AvatarUpdate::HitDirection {
                    damage: 10,
                    attacker: 12,
                    victim: 12,
                    ..
                }
            )]
        ));
    });
    let shot = spans
        .iter()
        .find(|span| span.name == "battles.shot")
        .unwrap();
    assert_eq!(field(shot, "input.battle.friendly_fire"), "false");
    assert_eq!(field(shot, "output.target.entity_id"), "12");
    assert_eq!(field(shot, "output.outcome"), "penetrated");
    assert!(
        spans
            .iter()
            .any(|span| span.name == "test.hit_direction_delivery"
                && span.parent_span_id == shot.span_context.span_id())
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn artillery_splash_at_a_wall_can_destroy_its_shooter_with_either_friendly_fire_setting() {
    for friendly_fire in [false, true] {
        let spans = record_flight(|| {
            let (id, mut battle, wire) = flight_battle_with_teams(0.0, &[1, 2, 1]);
            battle.parameters.friendly_fire = friendly_fire;
            let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
            tank.health = 2;
            let gun = &mut tank.performance.as_mut().unwrap().gun;
            let shell = gun.shell_ballistics.get_mut(&10).unwrap();
            shell.kind = ShellKind::HighExplosive {
                shield_penetration: false,
                obstacle_penetration: false,
            };
            shell.explosive = Some(ExplosiveShell {
                artillery_radius: 6.0,
                splash_factor: 1.0,
                edge_factor: 1.0,
                ..Default::default()
            });
            let ray = tank.gun_ray();
            mount_test_plate(
                &mut battle,
                SHOOTER,
                1,
                ray.origin + Vec3::Z * 0.5,
                Vec3::Z,
                false,
            );
            battle
                .players
                .get_mut(&NEARBY_VICTIM)
                .unwrap()
                .tank
                .position = Vec3::X;
            mount_test_plate(
                &mut battle,
                NEARBY_VICTIM,
                1,
                Vec3::new(0.75, 1.47, 0.5),
                Vec3::Z,
                false,
            );
            battle.obstacles = obstacles::Scenery::test_mesh(obstacles::test_wall_faces(
                [-2.0, 2.0],
                [2.0, 2.0],
                3.0,
                None,
            ));
            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            official.attempts_to(advance_shells_to(
                official.asks(battle_start) + Duration::from_secs(1),
            ));
            let shooter = &battle.players[&SHOOTER];
            assert_eq!(shooter.tank.health, 0);
            assert_eq!(shooter.death.unwrap().attacker, shooter.vehicle.entity_id);
            assert_eq!(
                battle.players[&NEARBY_VICTIM].tank.health,
                if friendly_fire { 90 } else { 100 }
            );
            assert_eq!(battle.round.outcome(), None);
            assert_eq!(delivery.damage_logs, if friendly_fire { 3 } else { 1 });
            assert!(
                delivery
                    .shot_results
                    .iter()
                    .all(|(_, result)| result.vehicleID != shooter.vehicle.entity_id)
            );
        });
        let shot = spans
            .iter()
            .find(|span| span.name == "battles.shot")
            .unwrap();
        let blast = spans
            .iter()
            .find(|span| span.name == "battles.explosion")
            .unwrap();
        assert_eq!(blast.parent_span_id, shot.span_context.span_id());
        assert_eq!(
            field(blast, "input.battle.friendly_fire"),
            friendly_fire.to_string()
        );
        assert_eq!(
            field(blast, "output.explosion.targets"),
            if friendly_fire { "2" } else { "1" }
        );
        assert_eq!(field(shot, "output.outcome"), "obstacle_impact");
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn wrecks_without_equipped_hull_triangles_use_the_physical_hull_bounds() {
    for no_profile in [false, true] {
        let spans = record_flight(|| {
            let (id, mut battle, wire) = flight_battle(0.0);
            let tank = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
            tank.health = 0;
            if no_profile {
                tank.performance = None;
            } else {
                let hull = tank.performance.as_mut().unwrap().armor[1]
                    .as_mut()
                    .unwrap();
                hull.offset = Vec3::X * 100.0;
                Arc::get_mut(&mut hull.mesh).unwrap().triangles.clear();
            }
            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            official.attempts_to(advance_shells_to(
                official.asks(battle_start) + Duration::from_secs(1),
            ));
            assert_eq!(official.asks(feedback).stops.len(), 1);
            assert!(official.asks(feedback).health_changes.is_empty());
        });
        let shot = spans
            .iter()
            .find(|span| span.name == "battles.shot")
            .unwrap();
        assert_eq!(field(shot, "output.target.entity_id"), "22");
        assert_eq!(field(shot, "output.outcome"), "wreck_impact");
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn airborne_shell_meets_new_rubble_only_if_it_reaches_the_surface_after_destruction() {
    for (rubble_z, expected_impacts) in [(7.0, 1), (12.0, 2)] {
        let (id, mut battle, wire) = flight_battle(4.0);
        let fragment = Some((obstacles::FRAGILE_PART, 20));
        battle.obstacles = obstacles::Scenery::test_damaged_mesh(
            obstacles::test_wall_faces([-1.0, 1.0], [10.0; 2], 3.0, fragment),
            obstacles::test_wall_faces([3.0, 5.0], [rubble_z; 2], 3.0, fragment),
        );
        let gun = &mut battle
            .players
            .get_mut(&SHOOTER)
            .unwrap()
            .tank
            .performance
            .as_mut()
            .unwrap()
            .gun;
        gun.shell_ballistics.get_mut(&10).unwrap().obstacle_damage = Some(20.0);
        let gun = gun.clone();
        let other = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
        other.performance.as_mut().unwrap().gun = gun;
        other.sync_physics(Vec3::X * 4.0, Vec3::ZERO, 0.0, 0.0, true);
        let mut delivery = ImpactDelivery::default();
        for player in [SHOOTER, VICTIM] {
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            assert_eq!(
                official
                    .attempts_to(fire_as(player, official.asks(battle_start)))
                    .unwrap(),
                "launched"
            );
        }
        let end = battle.started_at + Duration::from_millis(400);
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(advance_shells_to(end));
        assert_eq!(
            official.asks(feedback).ground_impacts.len(),
            expected_impacts
        );
        assert!((delivery.ground_impacts[0].z - 10.0).abs() < 0.01);
        if expected_impacts == 2 {
            assert!((delivery.ground_impacts[1].z - rubble_z).abs() < 0.01);
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with regenerated Ensk collision data"]
fn ensk_carriage_stops_shells_and_sends_metal_impacts_before_and_after_breaking() {
    let spans = record_flight(|| {
        let parameters =
            BattleParameters::from_overrides(&[("combat_rng".into(), 0.0)].into()).unwrap();
        let (id, mut battle, wire) = flight_battle_with_parameters(0.0, &[1, 2], parameters);
        let root = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(std::path::Path::new(&root)).unwrap();
        let scenery = obstacles::Obstacles::load(&resources, "spaces/06_ensk", 6).unwrap();
        battle.obstacles = obstacles::Scenery::new(Arc::new(scenery));
        let mut area_ids = 100..;
        battle
            .areas
            .assign(&battle.obstacles, || area_ids.next().unwrap());

        let origin = Vec3::new(54.868423, 2.5263963, -125.64656);
        let velocity = Vec3::new(576.70087, -31.324183, -663.9539);
        let direction = velocity.normalize();
        let shooter = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
        shooter.yaw = direction.x.atan2(direction.z);
        shooter.set_hull_tilt(Vec3::Y * -direction.y.asin());
        shooter.position += origin - shooter.gun_ray().origin;
        let shell = shooter
            .performance
            .as_mut()
            .unwrap()
            .gun
            .shell_ballistics
            .get_mut(&10)
            .unwrap();
        shell.speed = velocity.length();
        shell.gravity = 6.278401;
        shell.obstacle_damage = Some(100.0);

        let mut delivery = ImpactDelivery::default();
        for delay in [0, 3] {
            assert!(battle.obstacles.blocks_sight(origin, direction, 16.0));
            let at = battle.started_at + Duration::from_secs(delay);
            let request = tracing::info_span!("test.ensk_shot");
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            assert_eq!(
                official.attempts_to(shoot_command(11, at, &request)),
                "launched"
            );
            official.attempts_to(advance_shells_to(at + Duration::from_millis(100)));
        }
        let [
            (first_id, first_material, broken),
            (second_id, second_material, remains),
        ] = delivery.scene_impact_details.as_slice()
        else {
            panic!(
                "expected two carriage impacts at {:?}",
                delivery.ground_impacts
            );
        };
        let [intact, damaged] = delivery.ground_impacts.as_slice() else {
            panic!("expected two carriage impact positions");
        };
        let recorded = Vec3::new(61.37745, 2.1723835, -133.14038);
        assert!(
            intact.distance(recorded) < 0.1,
            "intact impact at {intact:?}"
        );
        assert!(
            damaged.distance(recorded) < 5.0,
            "damaged impact at {damaged:?}"
        );
        assert_eq!((*first_id, *first_material), (1, 5));
        assert_eq!((*second_id, *second_material), (2, 5));
        assert_eq!(broken, &[0x7f7d_1149]);
        assert!(remains.is_empty());
    });
    let requests: Vec<_> = spans
        .iter()
        .filter(|span| span.name == "test.ensk_shot")
        .collect();
    assert_eq!(requests.len(), 2);
    for (request, (kind, broke)) in requests
        .into_iter()
        .zip([("73", Some("true")), ("87", None)])
    {
        let control = spans
            .iter()
            .find(|span| {
                span.name == "battles.control"
                    && span.parent_span_id == request.span_context.span_id()
            })
            .unwrap();
        let shot = spans
            .iter()
            .find(|span| {
                span.name == "battles.shot" && span.parent_span_id == control.span_context.span_id()
            })
            .unwrap();
        assert_eq!(field(shot, "output.outcome"), "obstacle_impact");
        assert_eq!(
            field(shot, "output.projectile.termination"),
            "scene_contact"
        );
        assert_eq!(field(shot, "output.obstacle.material_kind"), kind);
        assert_eq!(field(shot, "output.obstacle.impact_material_kind"), "112");
        if let Some(broke) = broke {
            assert_eq!(field(shot, "output.obstacle.fragment_destroyed"), broke);
        }
        assert!(
            spans
                .iter()
                .any(|span| span.name == "test.scene_impact_delivery"
                    && span.parent_span_id == shot.span_context.span_id())
        );
    }
}
