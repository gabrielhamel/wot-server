use super::*;
use crate::application::{VehicleCommand, VehicleControl};
use opentelemetry_sdk::trace::SpanData;

fn flight_battle(target_x: f32) -> (u32, Battle, Arc<ArenaWire>) {
    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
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
            trace_ricochet: false,
            obstacle_damage: None,
            obstacle_penetration_loss: 0.0,
        },
    );
    move_target(&mut battle, target_x);
    (id, battle, wire)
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

fn record_flight(run: impl FnOnce()) -> Vec<SpanData> {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("training-shell-flight")));
    tracing::subscriber::with_default(subscriber, run);
    exporter.get_finished_spans().unwrap()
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
fn tank_can_leave_the_shell_path_after_launch() {
    let spans = record_flight(|| {
        let (id, mut battle, wire) = flight_battle(0.0);
        let launch = battle.started_at;
        let at = |millis| launch + Duration::from_millis(millis);
        let mut delivery = ImpactDelivery::default();

        assert_eq!(
            battle
                .fire(&mut delivery, &wire, id, SHOOTER, at(0))
                .unwrap(),
            "launched"
        );
        battle.advance_projectiles(&mut delivery, &wire, id, at(100));
        assert_eq!(battle.players[&VICTIM].tank.health, 100);

        move_target(&mut battle, 2.5);
        battle.advance_projectiles(&mut delivery, &wire, id, at(200));
        battle.advance_projectiles(&mut delivery, &wire, id, at(2000));
        assert_eq!(battle.players[&VICTIM].tank.health, 100);
        assert_eq!(delivery.tracers.len(), 1);
        assert!(delivery.indicators.is_empty());
        assert!(delivery.stops.is_empty());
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
        request.in_scope(|| {
            assert_eq!(
                battle.control(
                    &mut delivery,
                    &wire,
                    id,
                    VehicleControl {
                        participant: SHOOTER,
                        entity_id: 11,
                        method: "vehicle_shoot".into(),
                        argument_count: 0,
                        command: VehicleCommand::Shoot,
                    },
                    at(0),
                    &request,
                ),
                "launched"
            );
        });
        battle.advance_projectiles(&mut delivery, &wire, id, at(245));
        assert_eq!(battle.players[&VICTIM].tank.health, 100);
        assert!(delivery.indicators.is_empty());

        // The shell passes through the hull's interpolated pose around 295 ms.
        // At both sampled poses the hull is clear of the shell's path.
        move_target(&mut battle, 1.2);
        battle.advance_projectiles(&mut delivery, &wire, id, at(345));
        assert_eq!(battle.players[&VICTIM].tank.health, 90);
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

    let launch = battle.started_at;
    let at = |millis| launch + Duration::from_millis(millis);
    let mut delivery = ImpactDelivery::default();
    assert_eq!(
        battle
            .fire(&mut delivery, &wire, id, SHOOTER, at(0))
            .unwrap(),
        "launched"
    );
    // At 100 m/s the shell reaches the screen at 275 ms and the hull at 295 ms.
    battle.advance_projectiles(&mut delivery, &wire, id, at(280));
    assert_eq!(battle.players[&VICTIM].tank.health, 100);
    assert!(delivery.stops.is_empty());

    battle.advance_projectiles(&mut delivery, &wire, id, at(350));
    assert_eq!(battle.players[&VICTIM].tank.health, 90);
    assert_eq!(delivery.stops.len(), 1);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn shell_checks_whether_cover_is_intact_when_it_arrives() {
    for cover_destroyed in [false, true] {
        let (id, mut battle, wire) = flight_battle(0.0);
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

        assert_eq!(
            battle
                .fire(&mut delivery, &wire, id, SHOOTER, at(0))
                .unwrap(),
            "launched"
        );
        battle.advance_projectiles(&mut delivery, &wire, id, at(150));
        assert_eq!(battle.obstacles.remaining_health(wall), 1);
        assert_eq!(battle.players[&VICTIM].tank.health, 100);
        if cover_destroyed {
            assert_eq!(battle.obstacles.damage(wall, 1).len(), 1);
        }

        battle.advance_projectiles(&mut delivery, &wire, id, at(250));
        assert_eq!(battle.obstacles.remaining_health(wall), 0);
        assert_eq!(battle.players[&VICTIM].tank.health, 100);

        battle.advance_projectiles(&mut delivery, &wire, id, at(350));
        assert_eq!(
            battle.players[&VICTIM].tank.health,
            if cover_destroyed { 90 } else { 100 }
        );
        assert_eq!(delivery.stops.len(), usize::from(cover_destroyed));
    }
}
