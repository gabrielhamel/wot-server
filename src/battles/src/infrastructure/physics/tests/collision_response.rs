use super::super::collision_response::damp_rebounds;
use super::*;
use crate::infrastructure::projectile_tests::profile;

fn advance_collision(
    states: &mut [StepState; 2],
    peer: Option<RigidBodyHandle>,
    obstacle: ColliderHandle,
) -> impl FnOnce(&mut Fixture) -> bool + '_ {
    move |scene| {
        let support = tracks::drive(
            &mut scene.physics.world,
            &scene.physics.scenery,
            &mut scene.chassis,
            &scene.terrain,
            &mut scene.tank,
            &scene.physics.parameters,
        );
        let supported_by_face = scene.chassis.supported_by.contains(&Some(obstacle));
        states[0].motion.grounded = support.grounded;
        states[0].capture_velocity(scene.body());
        if let Some(peer) = peer {
            states[1].motion.grounded = true;
            states[1].capture_velocity(&scene.physics.world.bodies[peer]);
        }
        scene.physics.world.step();
        let uncorrected = scene.body().linvel();
        let spin = scene.body().angvel();
        let peer_before = peer.map(|peer| scene.physics.world.bodies[peer].linvel());
        damp_rebounds(&mut scene.physics.world, &scene.physics.scenery, states);
        let change = scene.body().linvel() - uncorrected;
        assert_eq!(change.y, 0.0);
        assert_eq!(scene.body().angvel(), spin);
        if let (Some(peer), Some(before)) = (peer, peer_before) {
            let body = &scene.physics.world.bodies[peer];
            let net = change * scene.body().mass() + (body.linvel() - before) * body.mass();
            assert!(net.length() < 1.0, "unbalanced correction {net:?} kg m/s");
        }
        scene.sync_tank(support.grounded);
        supported_by_face
    }
}

#[test]
fn striking_a_solid_face_stops_the_tank_without_reversing_it() {
    for (direction, flags) in [(1.0, 1), (-1.0, 2)] {
        for (slope, vehicle_mass, peer_speed) in [
            (0.0_f32, None, 0.0),
            (-35.0, None, 0.0),
            (35.0, None, 0.0),
            (35.0, Some(600_000.0), 0.0),
            (35.0, Some(600_000.0), -6.0),
        ] {
            let mut profile = profile();
            profile.forward_speed = 18.0;
            profile.reverse_speed = 18.0;
            let mut scene = Fixture::with_profile(Vec3::ZERO, Some(profile));
            let angle = slope.to_radians() * direction;
            let position = Vector::new(0.0, 2.0 * angle.cos() - 0.2, 7.0 * direction);
            let face = ColliderBuilder::cuboid(3.0, 2.0, 0.15).rotation(Vector::X * angle);
            let (peer, obstacle) = if let Some(mass) = vehicle_mass {
                let (body, part) = scene.physics.world.insert(
                    RigidBodyBuilder::dynamic()
                        .translation(position)
                        .enabled_translations(false, false, true)
                        .lock_rotations()
                        .linvel(Vector::Z * (peer_speed * direction)),
                    face.mass(mass).user_data(3),
                );
                (Some(body), part)
            } else {
                let part = scene
                    .physics
                    .world
                    .colliders
                    .insert(face.translation(position));
                scene.physics.world.detect_collisions(&(), &());
                (None, part)
            };
            scene.physics.world.bodies[scene.chassis.body]
                .set_linvel(Vector::Z * (18.0 * direction), true);
            let mut driver = test_driver(scene);
            driver.attempts_to(drive(flags));
            let scene = driver.ability();
            let mut states = [
                StepState::new(ParticipantId(1), &scene.tank, 1),
                StepState::new(ParticipantId(2), &scene.tank, 1),
            ];
            let mut hit = false;
            let mut supported_by_face = false;
            let mut min_speed = 0.0_f32;
            let mut peak = 0.0_f32;
            let mut retreat = 0.0_f32;
            let mut collision_min_speed = 0.0_f32;
            let mut max_peer_speed = peer_speed;
            for _ in 0..90 {
                supported_by_face |=
                    driver.attempts_to(advance_collision(&mut states, peer, obstacle));
                hit |= driver.asks(touching(obstacle));
                if hit {
                    let scene = driver.ability();
                    let position = scene.body().translation().z * direction;
                    let speed = scene.body().linvel().z * direction;
                    peak = peak.max(position);
                    retreat = retreat.max(peak - position);
                    min_speed = min_speed.min(speed);
                    if states[0].velocity.z * direction >= 0.0 {
                        collision_min_speed = collision_min_speed.min(speed);
                    }
                    if let Some(peer) = peer {
                        max_peer_speed = max_peer_speed
                            .max(scene.physics.world.bodies[peer].linvel().z * direction);
                    }
                }
            }
            eprintln!(
                "dir={direction} face={slope} mass={vehicle_mass:?} peer_speed={peer_speed} deepest_retreat={retreat:.4}m min_speed={min_speed:.4}m/s min_impact_speed={collision_min_speed:.4}m/s corrections={}",
                states[0].motion.rebound_corrections
            );
            assert!(hit, "failed to reach the {slope}° face");
            if peer_speed < 0.0 {
                assert!(
                    min_speed < -1.0,
                    "the oncoming peer should push the tank backwards"
                );
            } else {
                assert!(
                    collision_min_speed > -0.10,
                    "reversed at {min_speed} m/s against the {slope}° face with mass {vehicle_mass:?}"
                );
                assert!(states[0].motion.rebound_corrections > 0);
                if supported_by_face {
                    assert!(
                        retreat < 0.20,
                        "rolled back {retreat} m on inclined track support"
                    );
                } else {
                    assert!(min_speed > -0.10 && retreat < 0.15, "retreated {retreat} m");
                }
            }
            if peer.is_some() {
                assert!(
                    max_peer_speed > peer_speed + 0.1,
                    "the impact must transfer momentum"
                );
            }
        }
    }
}
