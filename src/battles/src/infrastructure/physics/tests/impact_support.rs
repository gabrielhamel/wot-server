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
        scene.tank.drive(1);
        let mut reached_armor = false;
        let mut peak_height = 0.0_f32;
        for step in 0..90 {
            let support = scene.step();
            peak_height = peak_height.max(scene.body().translation().y);
            reached_armor |= scene
                .physics
                .world
                .narrow_phase
                .contact_pairs_with(armor)
                .any(|pair| pair.has_any_active_contact());
            assert!(
                support.planted && support.tracks == 2,
                "lost track support at step {step} against {angle_degrees} degree armor"
            );
        }
        assert!(reached_armor);
        assert!(peak_height <= scene.chassis.suspension_travel);
        eprintln!(
            "impact at {speed} m/s against {angle_degrees} degree armor: peak hull rise {peak_height:.3} m"
        );
    }
}
