use super::*;
use crate::infrastructure::projectile_tests::profile;

fn bank(angle: f32, yaw: f32) -> Fixture {
    let start = Vec3::Y * 10.0;
    let mut scene = Fixture::with_profile(start, Some(profile()));
    let bank = Rotation::from_rotation_z(angle);
    let top = physics_vec(start);
    scene.terrain = Terrain::flat_with_material(0);
    scene.physics.world.colliders.insert(
        ColliderBuilder::cuboid(25.0, 0.25, 30.0)
            .position(Pose::from_parts(top - bank * Vector::Y * 0.25, bank)),
    );
    scene.physics.world.bodies[scene.chassis.body].set_position(
        Pose::from_parts(top, bank * Rotation::from_rotation_y(yaw)),
        true,
    );
    scene.physics.world.detect_collisions(&(), &());
    scene
}

#[test]
fn the_same_powered_hull_slows_uphill_and_can_exceed_its_governor_downhill() {
    let transmission_limit = 5.0;
    for (flags, direction) in [(1, 1.0), (2, -1.0)] {
        let speeds = [-0.20, 0.0, 0.20].map(|incline| {
            let mut scene = bank(incline * direction, std::f32::consts::FRAC_PI_2);
            let performance = scene.tank.performance.as_mut().unwrap();
            performance.forward_speed = transmission_limit;
            performance.reverse_speed = transmission_limit;
            performance.mobility.power_per_kg = 5.0;
            let body = &mut scene.physics.world.bodies[scene.chassis.body];
            body.set_linvel(
                *body.rotation() * Vector::Z * transmission_limit * direction,
                true,
            );
            let mut driver = test_driver(scene);
            driver.attempts_to(drive(flags));
            driver.attempts_to(check_ground_contact(120, true));
            driver
                .asks(Fixture::body)
                .linvel()
                .dot(*driver.asks(Fixture::body).rotation() * Vector::Z)
                * direction
        });
        let [downhill, flat, uphill] = speeds;
        assert!(
            uphill < flat - 0.5
                && (flat - transmission_limit).abs() < 0.1
                && downhill > transmission_limit + 0.5,
            "flags={flags} downhill/flat/uphill={speeds:?}",
        );
    }
}

#[test]
fn one_track_on_a_paved_deck_accelerates_between_soft_ground_and_a_full_deck() {
    fn travel(deck_edge: f32) -> f32 {
        let mut scene = Fixture::with_profile(Vec3::Y * 0.02, Some(profile()));
        scene.terrain = Terrain::flat_with_material(2);
        let y = 0.02;
        let [a, b, c, d] = [
            Vec3::new(-8., y, -10.),
            Vec3::new(-8., y, 20.),
            Vec3::new(deck_edge, y, -10.),
            Vec3::new(deck_edge, y, 20.),
        ];
        let deck = Scenery::test_mesh(vec![([a, b, c], None), ([b, d, c], None)]);
        scene.physics.scenery = deck.physics_colliders(0).unwrap();
        scene.physics.scenery.update_near(
            &mut scene.physics.world,
            &deck,
            [(Vec3::splat(-10.), Vec3::splat(20.))],
        );
        scene.physics.world.detect_collisions(&(), &());
        let mut driver = test_driver(scene);
        driver.attempts_to(drive(1));
        driver.attempts_to(advance_steps(60));
        driver.asks(Fixture::body).translation().z
    }
    let [soft, split, paved] = [-5., 0., 5.].map(travel);
    eprintln!("one second forward: soft={soft:.3}, split={split:.3}, paved={paved:.3} m");
    assert!(
        soft + 0.15 < split && split + 0.15 < paved,
        "one second forward: soft={soft}, split={split}, paved={paved}",
    );
}

#[test]
fn modest_grades_hold_a_parked_vehicle_across_along_and_diagonally_to_the_slope() {
    for (yaw, flags) in [0.0, 0.75, std::f32::consts::FRAC_PI_2]
        .into_iter()
        .flat_map(|yaw| [0, 64].map(|flags| (yaw, flags)))
    {
        let mut driver = test_driver(bank(0.20, yaw));
        driver.attempts_to(drive(flags));
        let initial = driver.asks(Fixture::body).translation();
        driver.attempts_to(advance_steps(240));
        let shift = game_vec(driver.asks(Fixture::body).translation() - initial)
            .xz()
            .length();
        let speed = driver.asks(Fixture::body).linvel().length();
        eprintln!(
            "moderate bank yaw {yaw} flags {flags}: drift {shift:.3} m in 4 s, speed {speed:.3} m/s"
        );
        assert!(shift < 0.12 && speed < 0.05);
    }
}

#[test]
fn steep_banks_overcome_the_authored_surface_grip() {
    let incline = 0.65;
    for (yaw, flags) in [0.0, 0.75, std::f32::consts::FRAC_PI_2]
        .into_iter()
        .flat_map(|yaw| [0, 64].map(|flags| (yaw, flags)))
    {
        let mut driver = test_driver(bank(incline, yaw));
        driver.attempts_to(drive(flags));
        let initial = driver.asks(Fixture::body).translation();
        driver.attempts_to(advance_steps(100));
        let delta = driver.asks(Fixture::body).translation() - initial;
        let normal = Rotation::from_rotation_z(incline) * Vector::Y;
        eprintln!(
            "steep bank yaw {yaw} flags {flags}: downhill {:.3} m, speed {:.3} m/s",
            -delta.x,
            driver.asks(Fixture::body).linvel().length()
        );
        assert!(delta.x < -0.5 && driver.asks(Fixture::body).linvel().x < -0.6);
        assert!(normal.dot(delta).abs() < 0.20);
    }
}

#[test]
fn moving_hard_ground_tracks_arrest_a_lateral_impulse_and_keep_forward_momentum() {
    let mut scene = Fixture::with_profile(Vec3::ZERO, Some(profile()));
    scene.terrain = Terrain::flat_with_material(0);
    scene.physics.world.bodies[scene.chassis.body].set_linvel(Vector::new(2.0, 0.0, 5.0), true);
    let mut driver = test_driver(scene);
    driver.attempts_to(drive(1));
    let mut stopped_at = None;
    for step in 1..=120 {
        driver.attempts_to(Fixture::step);
        if stopped_at.is_none() && driver.asks(Fixture::body).linvel().x.abs() < 0.10 {
            stopped_at = Some(step as f32 * STEP_SECONDS);
        }
    }
    let displacement = driver.asks(Fixture::body).translation();
    eprintln!(
        "2 m/s lateral slip on hard ground: stopped at {stopped_at:?} s, drift {:.3} m, forward {:.3} m",
        displacement.x, displacement.z
    );
    assert!(displacement.x > 0.30 && displacement.x < 0.42 && displacement.z > 9.0);
    assert!(stopped_at.is_some_and(|elapsed| elapsed < 0.55));
}

#[test]
fn a_moving_turn_follows_the_hull_heading_without_suppressing_the_commanded_yaw() {
    let mut profile = profile();
    profile.forward_speed = 5.0;
    let mut scene = Fixture::with_profile(Vec3::ZERO, Some(profile));
    scene.terrain = Terrain::flat_with_material(0);
    scene.physics.world.bodies[scene.chassis.body].set_linvel(Vector::Z * 5.0, true);
    let mut driver = test_driver(scene);
    driver.attempts_to(drive(1 | 8));
    driver.attempts_to(advance_steps(60));
    let heading = game_direction(driver.asks(Fixture::body)).z;
    let side = driver
        .asks(Fixture::body)
        .linvel()
        .dot(*driver.asks(Fixture::body).rotation() * Vector::X)
        .abs();
    eprintln!("5 m/s powered turn: heading {heading:.3} rad in 1 s, lateral slip {side:.3} m/s");
    assert!(heading > 0.55 && side < 0.25);
}

#[test]
fn twenty_six_degree_bank_holds_on_hard_ground_and_slips_on_soft_ground() {
    let mut shifts = Vec::new();
    for material in [0, 2] {
        let mut scene = bank(26_f32.to_radians(), 0.0);
        scene.terrain = Terrain::flat_with_material(material);
        let mut driver = test_driver(scene);
        driver.attempts_to(advance_steps(120));
        shifts.push(-driver.asks(Fixture::body).translation().x);
    }
    eprintln!("26 degree bank, two seconds: hard/soft downhill displacement {shifts:?}");
    assert!(shifts[0].abs() < 0.12 && shifts[1] > 0.50);
}

#[test]
fn brake_drift_allows_bounded_sideslip_in_both_directions() {
    fn slide(flags: u8, grip_scale: f32) -> (f32, f32) {
        let mut profile = profile();
        profile.mobility.track_lock = true;
        profile.forward_speed = 5.0;
        let mut scene = Fixture::with_profile(Vec3::ZERO, Some(profile));
        scene.physics.parameters.brake_drift_grip_scale = grip_scale;
        scene.terrain = Terrain::flat_with_material(0);
        scene.physics.world.bodies[scene.chassis.body].set_linvel(Vector::Z * 5.0, true);
        let mut driver = test_driver(scene);
        driver.attempts_to(drive(flags));
        driver.attempts_to(advance_steps(21));
        let body = driver.asks(Fixture::body);
        (
            game_direction(body).z,
            body.linvel().dot(*body.rotation() * Vector::X),
        )
    }
    let turn = slide(1 | 8, 0.35);
    let right = slide(64 | 8, 0.35);
    let left = slide(64 | 4, 0.35);
    eprintln!(
        "flat steering and track lock (heading, lateral speed) normal {turn:?}, right {right:?}, left {left:?}"
    );
    assert!(turn.0 > 0.10 && right.0 > 0.15 && left.0 < -0.15);
    assert!(right.0 > turn.0 && -left.0 > turn.0);
    assert!((-1.0..-0.3).contains(&right.1));
    assert!((0.3..1.0).contains(&left.1));
    assert!(slide(64 | 8, 1.0).1.abs() < 0.15);
    assert!(slide(64, 0.35).1.abs() < 0.15);
}

#[test]
fn zero_surface_grip_has_no_hill_hold_or_lateral_force() {
    let mut scene = bank(0.20, 0.0);
    scene.physics.parameters.hard_surface_grip = 0.0;
    let mut driver = test_driver(scene);
    driver.attempts_to(drive(64));
    driver.attempts_to(advance_steps(90));
    assert!(
        driver.asks(Fixture::body).position().is_finite()
            && driver.asks(Fixture::body).translation().x < -1.0
    );
    let mut flat = Fixture::new(Vec3::ZERO);
    flat.terrain = Terrain::flat_with_material(0);
    flat.physics.parameters.hard_surface_grip = 0.0;
    flat.physics.world.bodies[flat.chassis.body].set_linvel(Vector::X, true);
    let mut driver = test_driver(flat);
    driver.attempts_to(advance_steps(30));
    assert!(driver.asks(Fixture::body).linvel().x > 0.98);
}

#[test]
fn centered_pivot_and_speed_modifiers_hold_the_hull_on_an_incline() {
    let uphill = std::f32::consts::FRAC_PI_2;
    for flags in [4, 16, 32, 1 | 2] {
        let mut scene = bank(10_f32.to_radians(), uphill);
        // Isolate the passive hold from the configurable drive coast deceleration.
        scene.tank.parameters.coast_deceleration_mps2 = 0.0;
        let mut driver = test_driver(scene);
        driver.attempts_to(drive(flags));
        let start = driver.asks(Fixture::body).center_of_mass();
        driver.attempts_to(advance_steps(90));
        let displacement = game_vec(driver.asks(Fixture::body).center_of_mass() - start)
            .xz()
            .length();
        let yaw = game_direction(driver.asks(Fixture::body)).z;
        eprintln!(
            "10-degree uphill control {flags} COM displacement {displacement:.3} m, heading {yaw:.3} rad"
        );
        assert!(displacement < 0.06);
        if flags == 4 {
            assert!(yaw - uphill < -0.5 && yaw - uphill > -2.0);
        }
    }
}

#[test]
fn a_broken_track_holds_a_modest_grade_even_with_throttle_held() {
    use crate::domain::{armor::ImpactSegment, devices::DeviceStrike};
    use wot_shared_kernel::{Device, DeviceHealth};
    let mut scene = bank(0.2, std::f32::consts::FRAC_PI_2);
    scene.tank.apply_criticals(
        &[Some(DeviceStrike {
            explosion: false,
            device: Device::TrackLeft,
            health: Some(DeviceHealth {
                maximum: 10,
                repaired: 5,
                repair_seconds: 30.0,
                fire_chance: 0.0,
            }),
            damage: u16::MAX,
            can_ignite_engine: false,
            impact: ImpactSegment {
                part: 0,
                start: [0; 3],
                end: [255; 3],
            },
        })],
        std::time::Instant::now(),
    );
    assert!(scene.tank.condition.immobilized());
    let mut driver = test_driver(scene);
    driver.attempts_to(drive(1));
    let start = driver.asks(Fixture::body).center_of_mass();
    driver.attempts_to(advance_steps(180));
    assert!(
        game_vec(driver.asks(Fixture::body).center_of_mass() - start)
            .xz()
            .length()
            < 0.03
    );
    assert!(driver.asks(Fixture::body).linvel().length() < 0.03);
    for speed in [-12.0, 12.0] {
        let rotation = *driver.asks(Fixture::body).rotation();
        let scene = driver.ability_mut();
        scene.physics.world.bodies[scene.chassis.body]
            .set_linvel(rotation * Vector::Z * speed, true);
        scene.physics.world.bodies[scene.chassis.body].set_angvel(rotation * Vector::Y * 0.5, true);
        let start = driver.asks(Fixture::body).translation();
        driver.attempts_to(advance_steps(120));
        assert!(
            driver.asks(Fixture::body).linvel().length() < 0.05,
            "speed={speed}"
        );
        assert!(
            driver.asks(Fixture::body).angvel().length() < 0.05,
            "speed={speed}"
        );
        assert!(
            (driver.asks(Fixture::body).translation() - start).length() < 8.0,
            "speed={speed}"
        );
    }
}

#[test]
fn powered_traverse_holds_a_modest_sidehill_and_loses_height_beyond_grip() {
    for (angle, steep) in [(0.20, false), (0.65, true)] {
        let mut driver = test_driver(bank(angle, 0.0));
        driver.attempts_to(drive(1));
        let start = driver.asks(Fixture::body).center_of_mass();
        driver.attempts_to(advance_steps(100));
        let path = driver.asks(Fixture::body).center_of_mass() - start;
        eprintln!(
            "powered sidehill {angle:.2} rad, dx={:.3} m, dy={:.3} m, dz={:.3} m",
            path.x, path.y, path.z
        );
        assert!(path.z > 1.0);
        if steep {
            assert!(path.x < -0.5 && path.y < -0.3);
        } else {
            assert!(path.x.abs() < 0.4 && path.y.abs() < 0.10);
        }
    }
}

fn at_speed(speed: f32, direction: f32) -> Fixture {
    let mut vehicle = profile();
    vehicle.forward_speed = speed.abs();
    vehicle.reverse_speed = speed.abs();
    vehicle.mobility.track_lock = true;
    let mut scene = Fixture::with_profile(Vec3::ZERO, Some(vehicle));
    scene.terrain = Terrain::flat_with_material(0);
    let body = &mut scene.physics.world.bodies[scene.chassis.body];
    body.set_rotation(Rotation::from_rotation_y(direction), true);
    body.set_linvel(*body.rotation() * Vector::Z * speed, true);
    scene
}

#[test]
fn full_speed_turns_hold_both_tracks_in_forward_and_reverse() {
    for speed in [-41.0, -18.0, 18.0, 41.0] {
        for steering in [4, 8] {
            let mut scene = at_speed(speed, 0.0);
            scene.physics.world.bodies[scene.chassis.body]
                .set_translation(Vector::Z * (-12.0 * speed.signum()), true);
            let mut driver = test_driver(scene);
            driver.attempts_to(drive(if speed > 0.0 { 1 } else { 2 } | steering));
            let mut peak_slip = 0.0_f32;
            let mut peak_roll = 0.0_f32;
            for step in 0..90 {
                let support = driver.attempts_to(Fixture::step);
                let body = driver.asks(Fixture::body);
                let rotation = *body.rotation();
                let slip = body.linvel().dot(rotation * Vector::X).abs();
                peak_slip = peak_slip.max(slip);
                peak_roll = peak_roll.max(game_direction(body).x.abs());
                assert!(
                    support.planted && support.tracks == 2,
                    "speed {speed}, step {step}, roll {peak_roll}"
                );
            }
            eprintln!(
                "turn {speed} m/s, steer {steering}: peak slip {peak_slip:.3} m/s, peak roll {peak_roll:.3} rad"
            );
            assert!(game_direction(driver.asks(Fixture::body)).z.abs() > 0.9);
            assert!(
                peak_slip < 0.10,
                "speed {speed}, steering {steering}, peak slip {peak_slip}"
            );
            assert!(
                peak_roll < 0.04,
                "speed {speed}, steering {steering}, peak roll {peak_roll}"
            );
        }
    }
}

#[test]
fn service_and_parking_brakes_keep_both_tracks_on_flat_ground() {
    for flags in [0, 64, 64 | 8] {
        let mut driver = test_driver(at_speed(18.0, 0.0));
        driver.attempts_to(drive(flags));
        let mut peak_pitch = 0.0_f32;
        for step in 0..220 {
            let support = driver.attempts_to(Fixture::step);
            let body = driver.asks(Fixture::body);
            peak_pitch = peak_pitch.max(game_direction(body).y.abs());
            assert!(
                support.planted && support.tracks == 2,
                "brake {flags}, step {step}, pitch {peak_pitch}"
            );
        }
        eprintln!("brake {flags} at 18 m/s: peak pitch {peak_pitch:.3} rad");
        assert!(
            driver.asks(Fixture::body).linvel().length() < 0.1,
            "brake {flags}"
        );
        assert!(
            (0.001..0.08).contains(&peak_pitch),
            "brake {flags}, peak pitch {peak_pitch}"
        );
    }
}

#[test]
fn head_on_and_glancing_wall_impacts_keep_both_tracks_on_the_ground() {
    for (yaw, height) in [(0.0, 3.0), (0.35, 3.0), (0.0, 0.6), (0.35, 0.6)] {
        let mut scene = at_speed(18.0, yaw);
        let wall = scene.physics.world.colliders.insert(
            ColliderBuilder::cuboid(40.0, height * 0.5, 0.5).translation(Vector::new(
                0.0,
                height * 0.5,
                6.0,
            )),
        );
        scene.physics.world.detect_collisions(&(), &());
        let mut driver = test_driver(scene);
        driver.attempts_to(drive(1));
        let mut collided = false;
        for step in 0..90 {
            let support = driver.attempts_to(Fixture::step);
            let body = driver.asks(Fixture::body);
            let attitude = game_direction(body);
            assert!(
                support.planted && support.tracks == 2,
                "wall height {height}, yaw {yaw}, step {step}, pose {:?}, velocity {:?}",
                body.position(),
                body.linvel()
            );
            assert!(
                attitude.y.abs() < 0.20 && attitude.x.abs() < 0.30,
                "yaw {yaw}, attitude {attitude:?}"
            );
            assert!(body.translation().z < 6.0);
            collided |= driver.asks(touching(wall));
        }
        assert!(collided);
    }
}

#[test]
fn crossing_a_side_ledge_releases_roll_as_soon_as_a_track_loses_support() {
    let mut scene = at_speed(4.0, 0.20);
    scene
        .physics
        .world
        .colliders
        .insert(ColliderBuilder::cuboid(5.0, 0.25, 22.0).translation(Vector::new(0.0, 7.75, 0.0)));
    scene.physics.world.bodies[scene.chassis.body]
        .set_translation(Vector::new(3.6, 8.0, -10.0), true);
    scene.physics.world.detect_collisions(&(), &());
    let mut driver = test_driver(scene);
    driver.attempts_to(drive(1));
    assert!(driver.attempts_to(Fixture::step).planted);
    let mut lost_contact = false;
    let mut peak_roll = 0.0_f32;
    for _ in 0..240 {
        let support = driver.attempts_to(Fixture::step);
        if support.tracks == 1 {
            lost_contact = true;
            assert!(!support.planted);
        }
        peak_roll = peak_roll.max(game_direction(driver.asks(Fixture::body)).x.abs());
    }
    eprintln!("side ledge: peak roll {peak_roll:.3} rad");
    assert!(lost_contact && peak_roll > 2.8, "peak roll {peak_roll}");
}

#[test]
fn climbing_off_a_ramp_carries_upward_velocity_past_the_lip() {
    let mut scene = at_speed(18.0, 0.0);
    let slope = Rotation::from_rotation_x(-0.30);
    let lip = Vector::Y * 8.0;
    let deck_center = lip + slope * Vector::new(0.0, -0.25, -10.0);
    scene.physics.world.colliders.insert(
        ColliderBuilder::cuboid(3.0, 0.25, 10.0).position(Pose::from_parts(deck_center, slope)),
    );
    let body = &mut scene.physics.world.bodies[scene.chassis.body];
    body.set_position(Pose::from_parts(lip - slope * Vector::Z * 7.0, slope), true);
    body.set_linvel(slope * Vector::Z * 18.0, true);
    scene.physics.world.detect_collisions(&(), &());
    let mut driver = test_driver(scene);
    driver.attempts_to(drive(1));
    assert!(driver.attempts_to(Fixture::step).planted);
    for _ in 0..90 {
        if !driver.attempts_to(Fixture::step).grounded {
            let body = driver.asks(Fixture::body);
            let takeoff = body.translation();
            assert!(
                takeoff.z > 0.0 && body.linvel().y > 1.5,
                "takeoff {takeoff:?}, velocity {:?}",
                body.linvel()
            );
            driver.attempts_to(check_ground_contact(6, false));
            assert!(driver.asks(Fixture::body).translation().y > takeoff.y + 0.08);
            return;
        }
    }
    panic!("hull did not leave the ramp");
}

#[test]
fn track_and_wheel_ends_can_drive_out_of_a_dip_with_the_underside_stations_clear() {
    use rapier3d::prelude::Array2;
    use wot_shared_kernel::{Wheel, WheelDimensions};

    for wheeled in [false, true] {
        for (flags, sign) in [(1, 1.0), (2, -1.0)] {
            let mut vehicle = profile();
            if wheeled {
                for x in [-0.75, 0.75] {
                    for z in [-2.0, 2.0] {
                        vehicle.mobility.wheels.push(Wheel {
                            center: Vec3::new(x, 0.5, z),
                            dimensions: Some(WheelDimensions {
                                radius: 0.5,
                                width: 0.35,
                            }),
                            steering_limit: None,
                        });
                    }
                }
            }
            let origin = Vec3::Y * 5.0;
            let mut scene = Fixture::with_profile(origin, Some(vehicle));
            let grade = 0.3_f32;
            for side in [-1.0, 1.0] {
                let track = scene.chassis.running_gear.bounds(side);
                let radius = track.half_extents().y;
                let span = 2.0 * (track.half_extents().z + 12.0);
                let center_y = origin.y + track.mins.y + radius
                    - radius / grade.cos()
                    - (track.half_extents().z - radius) * grade.tan();
                let heights = Array2::from_fn(3, 2, |z, _| {
                    ((z as f32 - 1.0) * span * 0.5).abs() * grade.tan()
                });
                let shoulder = if wheeled {
                    track.center().x + side * 0.13
                } else {
                    track.center().x
                };
                scene.physics.world.colliders.insert(
                    ColliderBuilder::heightfield(heights, Vector::new(0.04, 1.0, span))
                        .translation(Vector::new(shoulder, center_y, track.center().z)),
                );
            }
            scene.physics.world.detect_collisions(&(), &());
            let mut driver = test_driver(scene);
            driver.attempts_to(drive(flags));
            let support = driver.attempts_to(Fixture::step);
            assert!(support.grounded && !support.planted);
            assert_eq!(support.running_gear_contacts, 4, "wheeled={wheeled}");
            for _ in 0..240 {
                driver.attempts_to(Fixture::step);
                if sign * driver.asks(Fixture::body).translation().z > 4.0 {
                    break;
                }
            }
            let progress = sign * driver.asks(Fixture::body).translation().z;
            assert!(
                progress > 4.0 && driver.asks(Fixture::body).translation().y > origin.y + 0.3,
                "wheeled={wheeled}, flags={flags}, progress={progress}"
            );
        }
    }
}

#[test]
fn a_hull_balanced_on_a_post_between_the_tracks_has_no_traction() {
    let mut scene = Fixture::with_profile(Vec3::Y * 4.0, Some(profile()));
    let base = scene.chassis.suspension_travel;
    scene.physics.world.colliders.insert(
        ColliderBuilder::cuboid(0.1, 0.5, 1.0).translation(Vector::new(0.0, 4.0 + base - 0.5, 0.0)),
    );
    scene.physics.world.detect_collisions(&(), &());
    let mut driver = test_driver(scene);
    driver.attempts_to(drive(1));
    for _ in 0..30 {
        let support = driver.attempts_to(Fixture::step);
        assert!(!support.grounded && support.running_gear_contacts == 0);
    }
    assert!(driver.asks(Fixture::body).translation().z.abs() < 0.005);
}

#[test]
fn a_track_shoulder_carries_load_above_an_extended_suspension_probe() {
    let mut scene = Fixture::with_profile(Vec3::Y * 4.0, Some(profile()));
    let deck = scene
        .physics
        .world
        .colliders
        .insert(ColliderBuilder::cuboid(4.0, 0.2, 5.0).translation(Vector::new(0.0, 3.8, 0.0)));
    scene.physics.world.detect_collisions(&(), &());
    let mut driver = test_driver(scene);
    assert!(driver.attempts_to(Fixture::step).planted);
    let scene = driver.ability_mut();
    scene.physics.world.remove_collider(deck);
    let width = scene.chassis.track_half_width;
    for (x, top) in [(-width, 4.0), (width, 3.85)] {
        scene.physics.world.colliders.insert(
            ColliderBuilder::cuboid(0.05, 0.2, 5.0).translation(Vector::new(x, top - 0.2, 0.0)),
        );
    }
    let shoulder = scene.chassis.running_gear.bounds(1.0).center().x;
    for z in [-1.7, 0.0, 1.7] {
        scene.physics.world.colliders.insert(
            ColliderBuilder::cuboid(0.08, 0.2, 0.1).translation(Vector::new(shoulder, 3.8, z)),
        );
    }
    scene.physics.world.detect_collisions(&(), &());
    let support = driver.attempts_to(Fixture::step);
    assert_eq!(support.running_gear_contacts, 3);
    assert!(support.planted && support.tracks == 2);
}
