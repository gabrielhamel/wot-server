use super::*;
use crate::domain::parameters::PHYSICS_STEP_SECONDS;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Malinovka terrain and collision data"]
fn forward_only_leaves_the_recorded_malinovka_spawn() {
    let (id, mut simulation) = prepare_on("02_malinovka", 2);
    let battle = simulation.active.get_mut(&id).unwrap();
    battle.players.get_mut(&ParticipantId(2)).unwrap().observer = true;
    let driver = ParticipantId(1);
    let player = battle.players.get_mut(&driver).unwrap();
    let mut vehicle = profile();
    vehicle.forward_speed = 55.0 / 3.6;
    vehicle.reverse_speed = 23.0 / 3.6;
    vehicle.mobility.mass_kg = 45_000.0;
    vehicle.mobility.power_per_kg = 800.0 * 745.7 / vehicle.mobility.mass_kg;
    vehicle.mobility.track_half_width = 1.30118;
    vehicle.mobility.track_half_length = 1.96036;
    vehicle.mobility.terrain_resistance = [0.8, 0.9, 1.8];
    vehicle.mobility.rolling_friction = [0.0644, 0.0724, 0.1449];
    vehicle.mobility.collision_bounds = Some([
        Vec3::new(-1.67859, -0.00136, -3.44836),
        Vec3::new(1.669181, 1.526714, 3.23022),
    ]);
    player.tank.performance = Some(vehicle);
    let position = Vec3::new(75.59943, 5.9838166, -391.91492);
    let direction = Vec3::new(0.0067747985, -0.01763695, -0.7306755);
    player
        .tank
        .sync_physics(position, direction, 0.0, 0.0, true);
    player.vehicle.position = position;
    player.vehicle.direction = direction;
    for tick in 1..=30 {
        battle.advance_world(0.1, f64::from(tick) * 0.1);
    }
    let player = battle.players.get_mut(&driver).unwrap();
    let parked = player.vehicle.position;
    assert!(parked.xz().distance(position.xz()) < 0.1);
    assert!(player.tank.drive(1));
    // The live drive trace measured about 3 mm/s of opposite creep on this grade.
    let forward = Vec3::new(direction.z.sin(), 0.0, direction.z.cos());
    battle
        .physics
        .seed_vehicle_velocity(&mut battle.players, driver, -forward * 0.003, 0.0);
    battle.advance_world(PHYSICS_STEP_SECONDS, 3.0 + f64::from(PHYSICS_STEP_SECONDS));
    let (_, start_speed, _) = battle.players[&driver].tank.drive_readback();
    assert!(start_speed > 0.01, "first step speed {start_speed} m/s");
    for tick in 31..=40 {
        battle.advance_world(0.1, f64::from(tick) * 0.1 + f64::from(PHYSICS_STEP_SECONDS));
    }
    let vehicle = &battle.players[&driver].vehicle;
    let travelled = (vehicle.position - parked).dot(forward);
    eprintln!(
        "Malinovka forward start: {start_speed:.3} m/s on the first step, {travelled:.2} m in one second"
    );
    assert!(
        travelled > 0.5,
        "forward-only travel {travelled} m: {parked:?} to {:?}",
        vehicle.position
    );
}
