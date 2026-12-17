use super::*;
use crate::domain::{armor::ImpactSegment, devices::DeviceStrike};
use wot_shared_kernel::{Device, DeviceHealth};

fn assert_close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
}

#[test]
fn actual_hull_motion_and_unobstructed_turret_travel_set_the_bloom_floor() {
    let mut tank = tank(vec![]);
    let profile = tank.performance.as_mut().unwrap();
    profile.mobility.dispersion_movement = 0.3;
    profile.mobility.dispersion_rotation = 2.0;
    profile.gun.dispersion_turret_rotation = 4.0;
    profile.gun.dispersion_multiplier = 0.8;
    profile.gun.dispersion_additive_multiplier = 0.75;
    let mut gunner = crew(tank);
    gunner.attempts_to(|vehicle| vehicle.sync_physics(Vec3::ZERO, Vec3::ZERO, -10.0, 0.5, true));
    gunner.attempts_to(aim_at(Aim::HullAngles {
        yaw: 2.0,
        pitch: 0.0,
    }));
    gunner.attempts_to(|vehicle| vehicle.advance_gun_with_clearance(0.5, |from, _| from));
    let radius = |sum: f32| 0.005 * 0.8 * (1.0 + sum * 0.75 * 0.75).sqrt();
    assert_close(
        gunner.asks(Tank::dispersion_angle).unwrap(),
        radius(9.0 + 1.0),
    );
    gunner.attempts_to(traverse_for(0.5));
    assert_close(
        gunner.asks(Tank::dispersion_angle).unwrap(),
        radius(9.0 + 1.0 + 4.0),
    );

    gunner.attempts_to(aim_at(Aim::HullAngles {
        yaw: gunner.asks(|vehicle| vehicle.gun_yaw),
        pitch: 0.0,
    }));
    gunner.attempts_to(|vehicle| vehicle.sync_physics(Vec3::ZERO, Vec3::ZERO, 0.0, 0.0, true));
    gunner.attempts_to(traverse_for(1.0));
    assert_close(
        gunner.asks(Tank::dispersion_angle).unwrap(),
        radius(14.0) * (-0.5_f32).exp(),
    );
    gunner.attempts_to(traverse_for(10.0));
    assert_close(gunner.asks(Tank::dispersion_angle).unwrap(), 0.005 * 0.8);
}

#[test]
fn a_successful_shot_adds_recoil_to_current_motion_and_a_rejection_adds_none() {
    let mut tank = tank(vec![(10, 2)]);
    let profile = tank.performance.as_mut().unwrap();
    profile.gun.dispersion_after_shot = 4.0;
    profile.mobility.dispersion_movement = 0.5;
    let mut gunner = crew(tank);
    gunner.attempts_to(|vehicle| vehicle.sync_physics(Vec3::ZERO, Vec3::ZERO, 6.0, 0.0, true));
    let now = Instant::now();
    let pre_shot = gunner.asks(Tank::dispersion_angle).unwrap();
    let center = gunner.asks(Tank::gun_ray).direction;
    let shot = gunner.attempts_to(fire_at(now)).unwrap();
    assert!(center.angle_between(shot.direction) <= pre_shot + 1e-5);
    let bloomed = 0.005 * (1.0_f32 + 9.0 + 16.0).sqrt();
    assert_close(gunner.asks(Tank::dispersion_angle).unwrap(), bloomed);
    gunner.attempts_to(traverse_for(0.1));
    let recovered = gunner.asks(Tank::dispersion_angle).unwrap();
    assert!(recovered < bloomed);
    assert_eq!(gunner.attempts_to(fire_at(now)).err(), Some("reloading"));
    assert_close(gunner.asks(Tank::dispersion_angle).unwrap(), recovered);
    gunner.ability_mut().parameters.combat_rng = false;
    assert_eq!(gunner.asks(Tank::dispersion_angle), Some(0.0));
}

#[test]
fn injured_gunner_seats_and_critical_gun_change_targeting_until_treated() {
    let mut tank = tank(vec![]);
    let profile = tank.performance.as_mut().unwrap();
    profile.gunner_materials = vec![44, 45];
    profile.gun.dispersion_while_damaged = 2.0;
    let now = Instant::now();
    let hit = |device, damage| {
        Some(DeviceStrike {
            explosion: false,
            device,
            damage,
            health: Some(DeviceHealth {
                maximum: 10,
                repaired: 5,
                repair_seconds: 1.0,
                fire_chance: 0.0,
            }),
            can_ignite_engine: false,
            impact: ImpactSegment {
                part: 0,
                start: [0; 3],
                end: [0; 3],
            },
        })
    };
    let mut gunner = crew(tank);
    gunner.attempts_to(|vehicle| vehicle.apply_criticals(&[hit(Device::Crew(66), 1)], now));
    assert_close(gunner.asks(Tank::aiming_time), 2.0);
    gunner.attempts_to(|vehicle| {
        vehicle.apply_criticals(&[hit(Device::Crew(44), 1), hit(Device::Gun, 5)], now)
    });
    let efficiency = (1.0 + 0.57) * 0.5;
    assert_close(gunner.asks(Tank::aiming_time), 2.0 / efficiency);
    assert_close(
        gunner.asks(Tank::dispersion_angle).unwrap(),
        0.005 * 2.0 / efficiency,
    );
    gunner.attempts_to(aim_at(Aim::HullAngles {
        yaw: 1.0,
        pitch: 0.0,
    }));
    gunner.attempts_to(traverse_for(1.0));
    assert_close(gunner.asks(Tank::turret_yaw), 0.5 * efficiency);
    gunner.attempts_to(|vehicle| vehicle.apply_criticals(&[hit(Device::Crew(45), 1)], now));
    for efficiency in [f32::from_bits(1), f32::MAX] {
        gunner.ability_mut().parameters = BattleParameters::from_overrides(
            &[("injured_gunner_efficiency".into(), f64::from(efficiency))].into(),
        )
        .unwrap();
        assert!(gunner.asks(Tank::aiming_time).is_finite() && gunner.asks(Tank::aiming_time) > 0.0);
        assert!(gunner.asks(Tank::dispersion_angle).unwrap().is_finite());
    }
    gunner.attempts_to(|vehicle| vehicle.condition.restore(true));
    assert_close(gunner.asks(Tank::aiming_time), 2.0);
    gunner.attempts_to(|vehicle| vehicle.condition.restore(false));
    gunner.attempts_to(traverse_for(10.0));
    assert_close(gunner.asks(Tank::dispersion_angle).unwrap(), 0.005);
}
