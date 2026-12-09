use super::*;
use crate::domain::armor::ImpactSegment;
use wot_shared_kernel::{Device, DeviceHealth, SpottingModifiers, VehicleSpotting};

fn fitted_tank() -> Tank {
    let mut tank = tank(vec![]);
    tank.performance.as_mut().unwrap().spotting = Some(VehicleSpotting {
        view_range: 440.0,
        radio_range: 600.0,
        still_concealment: 0.20,
        moving_concealment: 0.10,
        firing_multiplier: 0.25,
        hull_bounds: [Vec3::ZERO, Vec3::ONE],
        hull_offset: Vec3::ZERO,
        turret_offset: Vec3::ZERO,
        turret_top: 1.0,
        gun_mount: Vec3::Y,
        modifiers: SpottingModifiers {
            commander_material: Some(41),
            stationary_view_range: 500.0,
            binocular_delay_seconds: 3.0,
            camouflage_net_bonus: 0.10,
            net_delay_seconds: 3.0,
            static_concealment_bonus: 0.06,
            seasonal_camouflage: [0.0, 0.03, 0.0],
            ..Default::default()
        },
    });
    tank
}

#[test]
fn stationary_equipment_uses_hull_movement_activation_delays_and_nonstacking_bonuses() {
    let mut tank = fitted_tank();
    let start = Instant::now();
    for (delta_ms, moving, view, expected) in [
        (0, false, 440.0, 0.29),
        (2999, false, 440.0, 0.29),
        (3000, false, 500.0, 0.33),
        (3100, true, 440.0, 0.19),
        (3200, false, 440.0, 0.29),
        (6200, false, 500.0, 0.33),
    ] {
        let now = start + Duration::from_millis(delta_ms);
        tank.advance_spotting_effects(moving, now);
        let observation = tank.spotting_state(1, 1, moving, false, now);
        assert_eq!(observation.view_range, view);
        assert!((observation.concealment - expected).abs() < 1e-5);
    }
    let now = start + Duration::from_secs(7);
    tank.season = wot_shared_kernel::ArenaSeason::Winter;
    tank.last_shot = Some(now);
    let observation = tank.spotting_state(1, 1, false, false, now);
    assert!((observation.concealment - 0.075).abs() < 1e-5);
}

#[test]
fn wrecked_optics_damaged_radio_and_commander_affect_the_same_spotting_state_as_repairs() {
    let mut tank = fitted_tank();
    let now = Instant::now();
    let damage = |device, damage| {
        Some(DeviceStrike {
            explosion: false,
            device,
            damage,
            can_ignite_engine: false,
            health: Some(DeviceHealth {
                maximum: 10,
                repaired: 5,
                repair_seconds: 20.0,
                fire_chance: 0.0,
            }),
            impact: ImpactSegment {
                part: 0,
                start: [0; 3],
                end: [0; 3],
            },
        })
    };
    let _ = tank.apply_criticals(&[damage(Device::Radio, 5), damage(Device::Optics, 5)], now);
    let damaged = tank.spotting_state(1, 1, false, false, now);
    assert_eq!((damaged.radio_range, damaged.view_range), (300.0, 440.0));
    let _ = tank.apply_criticals(
        &[
            damage(Device::Radio, 5),
            damage(Device::Optics, 5),
            damage(Device::Crew(41), 1),
        ],
        now,
    );
    let destroyed = tank.spotting_state(1, 1, false, false, now);
    assert_eq!(destroyed.radio_range, 0.0);
    assert!(!destroyed.sixth_sense_available);
    assert!((destroyed.view_range - 440.0 * 0.15 * 0.57).abs() < 1e-4);
    tank.condition.restore(false);
    tank.condition.restore(true);
    let restored = tank.spotting_state(1, 1, false, false, now);
    assert!(restored.sixth_sense_available);
    assert_eq!((restored.view_range, restored.radio_range), (440.0, 600.0));
}

#[test]
fn strongest_active_stun_sets_view_range_until_its_own_expiry() {
    for hits in [[(150, 0.8), (90, 0.75)], [(90, 0.75), (150, 0.8)]] {
        let mut tank = fitted_tank();
        for (tick, factor) in hits {
            tank.apply_stun_vision(tick, factor);
        }
        tank.apply_stun_vision(45, 0.9);
        tank.apply_stun_vision(90, 0.9);
        assert_eq!(tank.view_range(), 330.0);
        assert!(!tank.expire_stun_vision(89));
        assert!(tank.expire_stun_vision(90));
        assert_eq!(tank.view_range(), 352.0);
        assert!(tank.expire_stun_vision(150));
        assert_eq!(tank.view_range(), 440.0);
    }
}

#[test]
fn siege_traverse_preserves_binoculars_and_camouflage_until_the_vehicle_translates() {
    let mut tank = fitted_tank();
    let time = Instant::now();
    let performance = tank.performance.as_mut().unwrap();
    let travel_speed = performance.forward_speed;
    performance.mobility.hydraulic_siege = Some(wot_shared_kernel::HydraulicSiege {
        enter_seconds: 2.0,
        exit_seconds: 1.3,
        damaged_engine_factor: 2.0,
        speed_delta: [-5.0, -3.0],
    });
    let pose = (Vec3::ZERO, Vec3::ZERO);
    let pivot = (Vec3::ZERO, Vec3::Z);
    assert!(tank.update_spotting_motion(&mut Some(pose), pivot));
    tank.advance_spotting_effects(false, time);
    assert_eq!(tank.switch_siege(true, time), "accepted");
    assert!(matches!(tank.fire(time), Err("siege_switch_in_progress")));
    assert!(tank.update_spotting_motion(&mut Some(pose), pivot));
    assert!(tank.finish_siege_switch(time + Duration::from_secs(2)));
    assert_eq!(
        tank.performance.as_ref().unwrap().forward_speed,
        travel_speed - 5.0
    );
    // EU replay 1976, one hundred millisecond samples during a stationary siege turn.
    let mut anchor = None;
    for (x, y, z, yaw) in [
        (-500.1464, 21.375288, -260.0562, 0.30735603),
        (-500.14578, 21.374393, -260.0562, 0.335847),
        (-500.14523, 21.372692, -260.05374, 0.39644676),
        (-500.14722, 21.371841, -260.05273, 0.41362885),
        (-500.14975, 21.372166, -260.05566, 0.38339835),
        (-500.15253, 21.372692, -260.0568, 0.32155174),
    ] {
        assert!(!tank.update_spotting_motion(&mut anchor, (Vec3::new(x, y, z), Vec3::Z * yaw)));
    }
    let now = time + Duration::from_secs(4);
    let moving = tank.update_spotting_motion(&mut Some(pose), pivot);
    assert!(!moving);
    tank.advance_spotting_effects(moving, now);
    let observation = tank.spotting_state(1, 1, moving, false, now);
    assert_eq!(observation.view_range, 500.0);
    assert!((observation.concealment - 0.33).abs() < 1e-5);
    let moved = tank.update_spotting_motion(&mut Some(pivot), (Vec3::X, Vec3::Z));
    assert!(moved);
    tank.advance_spotting_effects(moved, now);
    let observation = tank.spotting_state(1, 1, moved, false, now);
    assert_eq!(observation.view_range, 440.0);
    assert!((observation.concealment - 0.19).abs() < 1e-5);
    assert_eq!(tank.switch_siege(false, now), "accepted");
    assert!(tank.finish_siege_switch(now + Duration::from_secs(2)));
    assert!(tank.update_spotting_motion(&mut Some(pose), pivot));
    assert_eq!(
        tank.performance.as_ref().unwrap().forward_speed,
        travel_speed
    );
}

#[test]
fn suspension_noise_and_slow_unpowered_coasting_use_a_stationary_reference() {
    let mut tank = fitted_tank();
    let mut anchor = Some((Vec3::ZERO, Vec3::ZERO));
    let pose = |metres, degrees: f32| (Vec3::X * metres, Vec3::Z * degrees.to_radians());
    for x in [0.003, -0.003, 0.001, 0.009, 0.016] {
        assert!(!tank.update_spotting_motion(&mut anchor, pose(x, 0.01)));
    }
    assert!(tank.update_spotting_motion(&mut anchor, pose(0.022, 0.01)));
    assert!(tank.update_spotting_motion(&mut anchor, pose(0.022, 0.2)));
    tank.drive(4);
    assert!(tank.update_spotting_motion(&mut anchor, pose(0.022, 0.21)));
    tank.drive(1);
    tank.sync_physics(Vec3::ZERO, Vec3::ZERO, 0.1, 0.0, true);
    assert!(tank.update_spotting_motion(&mut anchor, pose(0.024, 0.21)));
}
