use super::*;
use crate::infrastructure::projectile_tests::profile;

#[test]
fn striking_an_inclined_vehicle_face_above_level_ground_keeps_both_tracks_supported() {
    let speed = 18.0;
    let mut vehicle = profile();
    vehicle.forward_speed = speed;
    let mut scene = Fixture::with_profile(Vec3::ZERO, Some(vehicle));
    let (_, armor) = scene.physics.world.insert(
        RigidBodyBuilder::fixed().translation(Vector::new(0.0, 1.1, 6.0)),
        ColliderBuilder::cuboid(2.0, 1.45, 0.25)
            .rotation(Vector::X * 35.0_f32.to_radians())
            .user_data(3),
    );
    scene.physics.world.detect_collisions(&(), &());
    scene.physics.world.bodies[scene.chassis.body].set_linvel(Vector::Z * speed, true);
    scene.tank.drive(1);
    let mut reached_armor = false;
    for step in 0..90 {
        let support = scene.step();
        reached_armor |= scene
            .physics
            .world
            .narrow_phase
            .contact_pairs_with(armor)
            .any(|pair| pair.has_any_active_contact());
        assert!(
            support.tracks == 2 && support.planted,
            "tracks lost on level ground at step {step}, armor contact {reached_armor}, origin {:?}, velocity {:?}",
            scene.body().translation(),
            scene.body().linvel()
        );
    }
    assert!(reached_armor);
}
