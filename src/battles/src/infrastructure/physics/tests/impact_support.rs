use super::*;
use crate::infrastructure::projectile_tests::profile;

#[test]
fn striking_an_inclined_vehicle_face_above_level_ground_keeps_both_tracks_supported() {
    for angle_degrees in [35.0_f32, 55.0, 65.0] {
        let speed = 18.0;
        let mut vehicle = profile();
        vehicle.forward_speed = speed;
        let mut scene = Fixture::with_profile(Vec3::ZERO, Some(vehicle));
        let angle = angle_degrees.to_radians();
        let height = 2.0 * angle.cos() - 0.2;
        let (_, armor) = scene.physics.world.insert(
            RigidBodyBuilder::fixed().translation(Vector::new(0.0, height, 7.0)),
            ColliderBuilder::cuboid(2.0, 2.0, 0.15)
                .rotation(Vector::X * angle)
                .user_data(3),
        );
        scene.physics.world.detect_collisions(&(), &());
        scene.physics.world.bodies[scene.chassis.body].set_linvel(Vector::Z * speed, true);
        let mut driver = test_driver(scene);
        driver.attempts_to(drive(1));
        let mut reached_armor = false;
        let mut peak_height = 0.0_f32;
        for step in 0..90 {
            let support = driver.attempts_to(Fixture::step);
            peak_height = peak_height.max(driver.asks(Fixture::body).translation().y);
            reached_armor |= driver.asks(touching(armor));
            assert!(
                support.planted && support.tracks == 2,
                "lost track support at step {step} against {angle_degrees} degree armor"
            );
        }
        assert!(reached_armor);
        assert!(peak_height <= driver.ability().chassis.suspension_travel);
        eprintln!(
            "impact at {speed} m/s against {angle_degrees} degree armor: peak hull rise {peak_height:.3} m"
        );
    }
}

#[test]
fn a_parked_vehicle_keeps_ground_contact_when_an_inclined_vehicle_face_pushes_it() {
    let mut scene = Fixture::with_profile(Vec3::ZERO, Some(profile()));
    let angle = 55_f32.to_radians();
    let (moving, bumper) = scene.physics.world.insert(
        RigidBodyBuilder::dynamic()
            .translation(Vector::new(0.0, 2.0 * angle.cos() - 0.2, 7.0))
            .enabled_translations(false, false, true)
            .lock_rotations(),
        ColliderBuilder::cuboid(2.0, 2.0, 0.15)
            .rotation(Vector::X * angle)
            .mass(60_000.0)
            .user_data(3),
    );
    let mut driver = test_driver(scene);
    driver.attempts_to(advance_steps(180));
    assert!(driver.asks(Fixture::body).is_sleeping());
    driver.ability_mut().physics.world.bodies[moving].set_linvel(Vector::NEG_Z * 18.0, true);
    let mut hit = false;
    for step in 0..60 {
        let support = driver.attempts_to(Fixture::step);
        hit |= driver.asks(touching(bumper));
        assert!(
            support.planted && support.tracks == 2,
            "incoming impact at step {step}, height {}, velocity {:?}",
            driver.asks(Fixture::body).translation().y,
            driver.asks(Fixture::body).linvel()
        );
    }
    assert!(hit && driver.asks(Fixture::body).translation().z < -3.0);
}

#[test]
fn an_overturned_tank_supported_by_another_vehicle_has_its_gun_locked() {
    let mut scene = Fixture::new(Vec3::Y * 7.0);
    scene.physics.world.bodies[scene.chassis.body]
        .set_rotation(Rotation::from_rotation_z(std::f32::consts::PI), true);
    let (_, platform) = scene.physics.world.insert(
        RigidBodyBuilder::fixed().translation(Vector::Y * 3.0),
        ColliderBuilder::cuboid(5.0, 0.5, 5.0).user_data(3),
    );
    let mut driver = test_driver(scene);
    driver.attempts_to(advance_steps(180));
    let scene = driver.ability_mut();
    assert!(
        scene
            .chassis
            .active_contacts(&scene.physics.world)
            .all(|(_, pair)| { pair.collider1 == platform || pair.collider2 == platform })
    );
    assert!(scene.tank.is_roof_down() && scene.body().translation().y > 3.5);
    scene
        .tank
        .set_body_support(scene.chassis.body_supported_by_world(&scene.physics.world));
    assert!(scene.tank.gun_locked_by_overturn());
}
