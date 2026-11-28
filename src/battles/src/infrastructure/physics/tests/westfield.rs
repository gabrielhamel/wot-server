use super::*;
use crate::infrastructure::rapier_scenarios::prepare_on;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Westfield terrain and collision data"]
fn recorded_westfield_turn_keeps_the_suspension_on_the_road() {
    let (arena_id, mut simulation) = prepare_on("23_westfeld", 1);
    let battle = simulation.active.get_mut(&arena_id).unwrap();
    let driver = ParticipantId(1);
    let player = battle.players.get_mut(&driver).unwrap();

    // Westfield replay 52.01 s. The pose and centred velocity are observed;
    // the fixture's drive input and loadout approximate the following two seconds.
    let position = Vec3::new(381.4437, 42.462368, -322.82867);
    let direction = Vec3::new(0.04290474, -0.007094756, 0.7241396);
    player
        .tank
        .sync_physics(position, direction, 36.5, -0.346, true);
    player.vehicle.position = position;
    player.vehicle.direction = direction;
    let performance = player.tank.performance.as_mut().unwrap();
    performance.forward_speed = 41.0;
    performance.hull_traverse = 0.4;
    player.tank.drive(1 | 4);
    battle.physics.sync_participants(&mut battle.players);
    let chassis = &battle.physics.chassis[&driver.0];
    let body = &mut battle.physics.world.bodies[chassis.body];
    body.set_linvel(Vector::new(23.95, 0.11, 27.52), true);
    body.set_angvel(Vector::Y * -0.346, true);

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
