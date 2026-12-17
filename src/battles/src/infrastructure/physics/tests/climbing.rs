use super::*;
use crate::infrastructure::projectile_tests::profile;

fn wall(height: f32, depth: f32, fragment: Option<(u32, u32)>) -> Scenery {
    Scenery::test_mesh(crate::infrastructure::obstacles::test_wall_faces(
        [-6.0, 6.0],
        [5.0, 5.0 + depth],
        height,
        fragment,
    ))
}

fn install_wall(scene: &mut Fixture, height_ratio: f32, depth: f32, fragment: Option<(u32, u32)>) {
    let track = scene.chassis.running_gear.bounds(1.0);
    let height = (track.maxs.y - track.mins.y) * height_ratio;
    let scenery = wall(height, depth, fragment);
    install_scenery(scene, &scenery);
}

fn install_scenery(scene: &mut Fixture, scenery: &Scenery) {
    scene.physics.scenery = scenery.physics_colliders(0).unwrap();
    scene.physics.scenery.update_near(
        &mut scene.physics.world,
        scenery,
        [(Vec3::splat(-10.0), Vec3::splat(10.0))],
    );
}

fn cross_wall(heading: f32, reverse: bool) -> impl FnOnce(&mut Fixture) -> (bool, f32, f32) {
    move |scene| {
        let yaw = if reverse {
            std::f32::consts::PI + heading
        } else {
            heading
        };
        scene.physics.world.bodies[scene.chassis.body]
            .set_rotation(Rotation::from_rotation_y(yaw), true);
        scene.physics.world.detect_collisions(&(), &());
        scene.tank.drive(if reverse { 2 } else { 1 });
        let mut climbed = false;
        let mut peak = 0.0_f32;
        for _ in 0..600 {
            climbed |= scene.step().climbing;
            peak = peak.max(scene.body().translation().y);
            assert!(scene.physics.world.quarantine().is_empty());
            if scene.body().translation().z > 12.0 {
                break;
            }
        }
        (climbed, scene.body().translation().z, peak)
    }
}

#[test]
fn driven_tracks_cross_a_solid_low_wall_in_both_directions() {
    for (depth, heading, reverse) in [
        (1.0, 0.0, false),
        (1.0, 0.0, true),
        (0.0, 0.0, false),
        (0.2, 0.25, false),
    ] {
        let mut scene = Fixture::with_profile(Vec3::ZERO, Some(profile()));
        install_wall(&mut scene, 0.9, depth, None);
        let mut driver = test_driver(scene);
        let (engaged, distance, peak) = driver.attempts_to(cross_wall(heading, reverse));
        assert!(
            engaged && distance > 12. && (0.3..3.0).contains(&peak),
            "depth={depth}, heading={heading}, reverse={reverse}, engaged={engaged}, distance={distance}, peak={peak}"
        );
    }
}

#[test]
fn taller_walls_fractures_and_disabled_step_assistance_keep_the_regular_contact() {
    for (height, scale, fragment) in [
        (1.15, 1.0, None),
        (0.9, 0.0, None),
        (0.9, 1.0, Some((1, 5000))),
    ] {
        let mut scene = Fixture::with_profile(Vec3::ZERO, Some(profile()));
        install_wall(&mut scene, height, 1.0, fragment);
        scene.physics.parameters.track_step_height_scale = scale;
        let mut driver = test_driver(scene);
        let (engaged, distance, peak) = driver.attempts_to(cross_wall(0.0, false));
        assert!(
            !engaged && distance < 5.0,
            "height={height}, scale={scale}, engaged={engaged}, distance={distance}, peak={peak}"
        );
    }
}

#[test]
fn a_stationary_vehicle_can_mount_a_wall_with_a_hull_overhang_at_either_end() {
    // The sampled Maus hull extends 19 cm beyond both ends of the running gear.
    for reverse in [false, true] {
        let mut vehicle = profile();
        vehicle.mobility.collision_bounds =
            Some([Vec3::new(-1.8, 0.0, -4.439), Vec3::new(1.8, 2.0, 4.597)]);
        vehicle.mobility.track_half_length = 3.8;
        let mut scene = Fixture::with_profile(Vec3::ZERO, Some(vehicle));
        scene.tank.parameters.fallback_track_height_metres = 1.414;
        scene.chassis.running_gear = super::super::running_gear::RunningGear::mounted(
            &scene.tank,
            Vec3::new(1.8, 1.0, (4.246 + 4.409) * 0.5),
            Vector::new(0.0, 1.0, (4.409 - 4.246) * 0.5),
            Vec2::new(1.5, scene.chassis.track_half_length),
            &mut Default::default(),
        );
        let end = if reverse { 4.439 } else { 4.597 };
        let start = 5.0 - end - scene.chassis.contact_hull.border_radius;
        scene.physics.world.bodies[scene.chassis.body].set_translation(Vector::Z * start, true);
        install_wall(&mut scene, 0.9, 1.0, None);
        let mut driver = test_driver(scene);
        let (engaged, distance, peak) = driver.attempts_to(cross_wall(0.0, reverse));
        assert!(
            engaged && distance > 12.0 && (0.3..3.0).contains(&peak),
            "reverse={reverse} engaged={engaged} distance={distance} peak={peak}"
        );
    }
}

#[test]
fn low_overhead_clearance_keeps_the_hull_from_climbing_through_a_ceiling() {
    let mut scene = Fixture::with_profile(Vec3::ZERO, Some(profile()));
    install_wall(&mut scene, 0.9, 1.0, None);
    scene
        .physics
        .world
        .colliders
        .insert(ColliderBuilder::cuboid(8.0, 0.2, 8.0).translation(Vector::new(0.0, 2.4, 4.0)));
    let mut driver = test_driver(scene);
    let (engaged, distance, peak) = driver.attempts_to(cross_wall(0.0, false));
    assert!(
        engaged && distance < 5.0 && peak < 0.3,
        "engaged={engaged} distance={distance} peak={peak}"
    );
}

#[test]
fn track_shoulders_can_engage_a_low_lip_while_a_free_falling_tank_cannot() {
    for shoulders_supported in [false, true] {
        let mut scene = Fixture::with_profile(Vec3::new(0.0, 4.0, 2.49), Some(profile()));
        let scenery = wall(4.6, 1.0, None);
        scene.physics.scenery = scenery.physics_colliders(0).unwrap();
        scene.physics.scenery.update_near(
            &mut scene.physics.world,
            &scenery,
            [(Vec3::splat(-10.0), Vec3::splat(10.0))],
        );
        if shoulders_supported {
            for side in [-1.0, 1.0] {
                let x = scene.chassis.running_gear.bounds(side).center().x;
                scene.physics.world.colliders.insert(
                    ColliderBuilder::cuboid(0.1, 0.1, 0.3).translation(Vector::new(x, 3.9, 2.49)),
                );
            }
        }
        scene.physics.world.detect_collisions(&(), &());
        let mut driver = test_driver(scene);
        driver.attempts_to(drive(1));
        let support = driver.attempts_to(Fixture::step);
        assert_eq!(
            support.running_gear_contacts,
            if shoulders_supported { 2 } else { 0 }
        );
        assert_eq!(support.grounded, shoulders_supported);
        assert_eq!(support.climbing, shoulders_supported);
    }
}

#[test]
fn the_leading_tread_face_detects_narrow_posts_and_elevated_rails() {
    use crate::infrastructure::obstacles::test_wall_faces;

    for (left, right, bottom, top, expected_climb) in [
        ([-1.05, -0.95], [0.95, 1.05], 0.0, 0.85, true),
        ([-6.0, 0.0], [0.0, 6.0], 0.35, 0.85, true),
        ([-6.0, 0.0], [0.0, 6.0], 3.0, 3.5, false),
    ] {
        let faces = [left, right]
            .into_iter()
            .flat_map(|x| test_wall_faces(x, [5.0, 6.0], top - bottom, None))
            .map(|(vertices, fragment)| (vertices.map(|point| point + Vec3::Y * bottom), fragment))
            .collect();
        let mut scene = Fixture::with_profile(Vec3::ZERO, Some(profile()));
        install_scenery(&mut scene, &Scenery::test_mesh(faces));
        let mut driver = test_driver(scene);
        let (engaged, distance, peak) = driver.attempts_to(cross_wall(0.0, false));
        assert_eq!(
            engaged, expected_climb,
            "bottom={bottom}, top={top}, distance={distance}, peak={peak}"
        );
        assert!(
            distance > 12.0 && peak < 3.0,
            "bottom={bottom}, top={top}, distance={distance}, peak={peak}"
        );
    }
}

#[test]
fn a_continuous_scenery_incline_carries_the_tracks_without_engaging_a_ledge() {
    let mut scene = Fixture::with_profile(Vec3::ZERO, Some(profile()));
    let a = Vec3::new(-5.0, 0.0, 3.0);
    let b = Vec3::new(5.0, 0.0, 3.0);
    let c = Vec3::new(5.0, 1.5, 15.0);
    let d = Vec3::new(-5.0, 1.5, 15.0);
    install_scenery(
        &mut scene,
        &Scenery::test_mesh(vec![([a, c, b], None), ([a, d, c], None)]),
    );
    let mut driver = test_driver(scene);
    let (engaged, distance, peak) = driver.attempts_to(cross_wall(0.0, false));
    assert!(
        !engaged && distance > 12.0 && (0.6..2.0).contains(&peak),
        "engaged={engaged}, distance={distance}, peak={peak}"
    );
}
