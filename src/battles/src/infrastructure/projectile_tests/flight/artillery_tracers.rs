use super::*;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn artillery_tracers_follow_the_shell_into_each_recorders_view() {
    let late = ParticipantId(4);
    let far = ParticipantId(5);
    let strategic = ParticipantId(6);
    let second_recorder = ParticipantId(7);
    let rebound = ParticipantId(8);
    let spans = record_flight(|| {
        let (id, mut battle, wire) = flight_battle_with_teams(20.0, &[1, 2, 2, 2, 2, 2, 2, 2]);
        let shooter = battle.players.get_mut(&SHOOTER).unwrap();
        shooter.tank.position = Vec3::Y * 25.0;
        shooter.vehicle.position = shooter.tank.position;
        let profile = shooter.tank.performance.as_mut().unwrap();
        profile.artillery = true;
        profile.gun.shell_ranges.insert(10, 1000.0);
        profile.gun.shell_ballistics.get_mut(&10).unwrap().gravity = 10.0;
        let muzzle = shooter.tank.gun_ray().origin;
        let entity = shooter.vehicle.entity_id;
        let near_center = muzzle + Vec3::new(30.0, 0.0, 50.0);
        let late_center = muzzle + Vec3::new(15.0, 0.0, 705.0);
        let far_center = muzzle + Vec3::new(800.0, 0.0, 400.0);
        for (seat, center, visible) in [
            (VICTIM, near_center, true),
            (NEARBY_VICTIM, near_center, false),
            (late, late_center, false),
            (far, far_center, true),
            (strategic, far_center, false),
            (second_recorder, near_center, false),
            (rebound, far_center, false),
        ] {
            let viewer = battle.players.get_mut(&seat).unwrap();
            viewer.tank.sync_physics(center, Vec3::ZERO, 0.0, 0.0, true);
            viewer.vehicle.position = center;
            if !visible {
                viewer.visible_vehicles.remove(&entity);
            }
            if [strategic, rebound].contains(&seat) {
                viewer.tank.performance.as_mut().unwrap().artillery = true;
            }
        }
        let mut delivery = ImpactDelivery::default();
        let request = tracing::info_span!("test.camera_command");
        for (seat, avatar_id, own_vehicle) in [(strategic, 61, 62), (rebound, 81, 82)] {
            let mut camera_command = |method: &'static str, command| {
                battle.control(
                    &mut delivery,
                    &wire,
                    id,
                    VehicleControl {
                        participant: seat,
                        entity_id: avatar_id,
                        method: method.into(),
                        argument_count: 1,
                        command,
                    },
                    battle.started_at,
                    &request,
                )
            };
            assert_eq!(
                camera_command("bindToVehicle", VehicleCommand::DetachObserverCamera),
                "accepted"
            );
            assert_eq!(
                camera_command("moveTo", VehicleCommand::MoveObserverCamera(late_center)),
                "accepted"
            );
            if seat == rebound {
                assert_eq!(
                    camera_command(
                        "bindToVehicle",
                        VehicleCommand::Spectate {
                            vehicle: own_vehicle,
                            fixed_viewpoint: false,
                        },
                    ),
                    "accepted"
                );
            }
        }
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(launch_from_control);
        assert!(delivery.tracer_recipients.contains(&SHOOTER));
        assert!(delivery.tracer_recipients.contains(&VICTIM));
        assert!(!delivery.tracer_recipients.contains(&NEARBY_VICTIM));
        assert!(!delivery.tracer_recipients.contains(&late));
        assert!(!delivery.tracer_recipients.contains(&strategic));
        let start = battle.started_at;
        for tick in 1..=100 {
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(advance_shells_to(start + Duration::from_millis(100 * tick)));
        }
        let tracer = |who| {
            let packets: Vec<_> = delivery
                .received_tracers
                .iter()
                .filter_map(|(seat, update)| {
                    if *seat == who
                        && let AvatarUpdate::Tracer {
                            shooter,
                            id,
                            start,
                            velocity,
                            gravity,
                            range,
                            ricochet,
                            ..
                        } = update
                    {
                        assert_eq!(*shooter, entity);
                        assert!(!ricochet);
                        return Some((*id, *start, *velocity, *gravity, *range));
                    }
                    None
                })
                .collect();
            let [packet] = packets[..] else {
                panic!("expected exactly one tracer for {who:?}, got {packets:?}")
            };
            packet
        };
        let original = tracer(SHOOTER);
        assert_eq!(tracer(VICTIM), original);
        let (shot, origin, velocity, gravity, max_range) = original;
        assert!(origin.distance(muzzle) < 0.01);
        assert_eq!(gravity, 10.0);
        let hidden = tracer(NEARBY_VICTIM);
        assert!(hidden.1.distance(muzzle) >= 9.9);
        assert!(hidden.1.distance(near_center) < 565.0);
        for seat in [late, strategic] {
            let (id, point, v, g, remaining) = tracer(seat);
            assert_eq!(id, shot);
            assert_eq!(g, gravity);
            assert!(point.distance(late_center) >= 565.0, "{point:?}");
            assert!((point + v * 0.1 - Vec3::Y * 0.005 * g).distance(late_center) <= 565.0);
            let elapsed = (point.z - origin.z) / velocity.z;
            let expected_velocity = velocity - Vec3::Y * g * elapsed;
            let expected_position =
                origin + velocity * elapsed - Vec3::Y * (0.5 * g * elapsed.powi(2));
            assert!(point.distance(expected_position) < 0.02);
            assert!(v.distance(expected_velocity) < 0.01);
            let steps = (elapsed / 0.1).round() as u32;
            let travelled: f32 = (0..steps)
                .map(|step| {
                    let midpoint = (step as f32 + 0.5) * 0.1;
                    (velocity - Vec3::Y * g * midpoint).length() * 0.1
                })
                .sum();
            assert!((max_range - remaining - travelled).abs() < 0.02);
        }
        assert!(!delivery.tracer_recipients.contains(&far));
        assert_eq!(tracer(second_recorder), hidden);
        assert!(!delivery.tracer_recipients.contains(&rebound));
    });
    let request = spans
        .iter()
        .find(|s| s.name == "test.shoot_command")
        .unwrap();
    let shot = spans.iter().find(|s| s.name == "battles.shot").unwrap();
    assert_eq!(
        request.span_context.trace_id(),
        shot.span_context.trace_id()
    );
    assert_eq!(field(shot, "output.tracer.recipients"), "6");
    let delayed: Vec<_> = spans
        .iter()
        .filter(|s| s.name == "battles.artillery_tracer")
        .collect();
    assert_eq!(delayed.len(), 4);
    for seat in [far, rebound] {
        assert!(
            !delayed
                .iter()
                .any(|span| field(span, "input.participant.id") == seat.0.to_string())
        );
    }
    let entry = delayed
        .iter()
        .find(|span| field(span, "input.participant.id") == late.0.to_string())
        .unwrap();
    assert_eq!(entry.parent_span_id, shot.span_context.span_id());
    assert_eq!(field(entry, "input.shot.id"), field(shot, "output.shot.id"));
    assert_eq!(field(entry, "input.entity_id"), "12");
    assert_eq!(field(entry, "output.outcome"), "delivered");
    let travelled: f32 = field(entry, "input.shell.travelled_metres")
        .parse()
        .unwrap();
    let remaining: f32 = field(entry, "input.shell.remaining_metres")
        .parse()
        .unwrap();
    let speed: f32 = field(entry, "input.shell.velocity_mps").parse().unwrap();
    assert!((140.0..141.0).contains(&travelled), "{travelled}");
    assert!((travelled + remaining - 1000.0).abs() < 0.02);
    assert!((speed - 100_f32.hypot(14.0)).abs() < 0.01);
    for seat in [
        SHOOTER,
        VICTIM,
        NEARBY_VICTIM,
        late,
        strategic,
        second_recorder,
    ] {
        let packet = spans
            .iter()
            .find(|s| {
                s.name == "test.tracer_recipient_delivery"
                    && field(s, "recipient") == seat.0.to_string()
            })
            .unwrap();
        let mut parent = packet.parent_span_id;
        while parent != shot.span_context.span_id() {
            parent = spans
                .iter()
                .find(|s| s.span_context.span_id() == parent)
                .expect("tracer delivery must descend from the shot")
                .parent_span_id;
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Ruinberg scenery and EU entity definitions"]
fn ruinberg_m44_enters_the_t29s_draw_range_with_the_recorded_in_flight_tracer() {
    // Wotlytics 1806, T29 position 4655211, Avatar.showTracer 4656218.
    let recorded_start = Vec3::new(381.0498, 20.999128, -128.92189);
    let recorded_velocity = Vec3::new(-336.73807, 73.61654, 62.662617);
    let recorded_range = 9964.884;
    let gravity = 95.965675;
    let shot_id = 0x008b_e95a;
    let shooter_id = 539837435;
    let t29_position = Vec3::new(-207.54906, 2.5020213, -22.475845);
    let tick = 0.1;
    let muzzle_velocity = recorded_velocity + Vec3::Y * gravity * tick;
    let muzzle = recorded_start - muzzle_velocity * tick + Vec3::Y * (0.5 * gravity * tick * tick);
    let (id, mut battle, wire, _) = super::replay_shots::replay_scene(("spaces/08_ruinberg", 8));
    let shooter = battle.players.get_mut(&SHOOTER).unwrap();
    shooter.vehicle.entity_id = shooter_id;
    shooter.visible_vehicles.insert(shooter_id);
    let tank = &mut shooter.tank;
    let direction = muzzle_velocity.normalize();
    tank.yaw = direction.x.atan2(direction.z);
    tank.set_hull_tilt(Vec3::Y * -direction.y.asin());
    tank.position += muzzle - tank.gun_ray().origin;
    shooter.vehicle.position = tank.position;
    let profile = tank.performance.as_mut().unwrap();
    profile.artillery = true;
    profile.gun.shell_ranges.insert(10, 10000.0);
    let shell = profile.gun.shell_ballistics.get_mut(&10).unwrap();
    shell.speed = muzzle_velocity.length();
    shell.gravity = gravity;
    shell.caliber_mm = 155.0;
    shell.kind = ShellKind::HighExplosive {
        shield_penetration: false,
        obstacle_penetration: false,
    };
    let effects = profile.gun.shell_effects.entry(10).or_default();
    effects.legacy_index = 52;
    effects.prefab_index = 5;
    effects.kind = 1;
    effects.caliber_mm = 155.0;

    let t29 = battle.players.get_mut(&VICTIM).unwrap();
    t29.vehicle.entity_id = 539837439;
    t29.tank
        .sync_physics(t29_position, Vec3::ZERO, 0.0, 0.0, true);
    t29.vehicle.position = t29_position;
    t29.visible_vehicles.remove(&shooter_id);
    battle.shot_sequence = shot_id - 1;
    let mut delivery = ImpactDelivery::default();
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(launch_from_control);
    assert_eq!(delivery.tracer_recipients, [SHOOTER]);
    let at = battle.started_at + Duration::from_millis(200);
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(advance_shells_to(at));
    let [
        (
            SHOOTER,
            AvatarUpdate::Tracer {
                id: original_id,
                start: original_start,
                ..
            },
        ),
        (
            VICTIM,
            AvatarUpdate::Tracer {
                shooter,
                id: visible_id,
                effects,
                start,
                velocity,
                gravity: transmitted_gravity,
                range,
                ricochet,
            },
        ),
    ] = delivery.received_tracers.as_slice()
    else {
        panic!("expected the M44 muzzle tracer followed by the T29 in-flight tracer");
    };
    assert_eq!(
        (*original_id, *visible_id, *shooter),
        (shot_id, shot_id, shooter_id)
    );
    assert!(original_start.distance(muzzle) < 0.02);
    assert!(start.distance(recorded_start) < 0.02, "{start:?}");
    assert!(velocity.distance(recorded_velocity) < 0.02, "{velocity:?}");
    assert!((range - recorded_range).abs() < 0.05, "{range}");
    assert_eq!(*transmitted_gravity, gravity);
    assert_eq!(
        (
            effects.legacy_index,
            effects.prefab_index,
            effects.kind,
            effects.caliber_mm
        ),
        (52, 5, 1, 155.0)
    );
    assert!(!ricochet);
}
