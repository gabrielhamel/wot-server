use super::*;
use crate::domain::parameters::PHYSICS_STEP_SECONDS as STEP_SECONDS;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Westfield terrain and collision data"]
fn recorded_westfield_turn_keeps_the_suspension_on_the_road() {
    let (arena_id, mut simulation) = prepare_on("23_westfeld", 2);
    let battle = simulation.active.get_mut(&arena_id).unwrap();
    battle.players.get_mut(&ParticipantId(2)).unwrap().observer = true;
    let driver = ParticipantId(1);
    let player = battle.players.get_mut(&driver).unwrap();

    // Use the recorded 52.01 s position and heading. Settle the fixture's
    // suspension on its own footprint before supplying the recorded velocity.
    let start = Vec2::new(381.4437, -322.82867);
    let height = |point| battle.ground.height_at(point).unwrap();
    let (position, direction) = terrain::pose_from_samples(
        start,
        0.7241396,
        player.tank.collision_extents().0.xz(),
        height(start),
        height,
    );
    player
        .tank
        .sync_physics(position, direction, 0.0, 0.0, true);
    player.vehicle.position = position;
    player.vehicle.direction = direction;
    let performance = player.tank.performance.as_mut().unwrap();
    performance.forward_speed = 41.0;
    performance.hull_traverse = 0.4;
    for tick in 1..=10 {
        battle.advance_world(0.1, 51.01 + f64::from(tick) * 0.1);
    }
    assert!(
        battle.players[&driver]
            .vehicle
            .position
            .xz()
            .distance(start)
            < 0.1
    );
    battle.players.get_mut(&driver).unwrap().tank.drive(1 | 4);
    battle.physics.seed_vehicle_velocity(
        &mut battle.players,
        driver,
        Vec3::new(23.95, 0.11, 27.52),
        -0.346,
    );

    let mut both_supported = 0;
    let mut airborne = 0;
    let mut peak_roll = 0.0_f32;
    let mut first = None;
    for step in 0..120 {
        if step == 60 {
            battle.players.get_mut(&driver).unwrap().tank.drive(1);
        }
        let motion = battle.physics.advance(
            STEP_SECONDS,
            52.01 + f64::from(step + 1) * f64::from(STEP_SECONDS),
            &battle.ground,
            &mut battle.obstacles,
            &mut battle.players,
            battle.round.phase,
        );
        let result = &motion[0];
        let vehicle = &battle.players[&driver].vehicle;
        both_supported += usize::from(result.planted);
        airborne += usize::from(!result.grounded);
        peak_roll = peak_roll.max(vehicle.direction.x.abs());
        if !result.planted && first.is_none() {
            first = Some((step, vehicle.position, result.supported_tracks));
        }
    }
    let end = battle.players[&driver].vehicle.position;
    let measured_end = Vec3::new(417.73096, 44.426037, -251.39948);
    let distance = end.xz().distance(measured_end.xz());
    eprintln!(
        "Westfield 52.01–54.01 s: {both_supported}/120 planted, {airborne} airborne, max roll {:.2}°, end {end:?}, horizontal distance from recorded endpoint {distance:.2} m, first partial support {first:?}",
        peak_roll.to_degrees()
    );
    assert!(distance < 10.0);
    assert!(peak_roll < 0.3);
    assert!(both_supported == 120);
}
