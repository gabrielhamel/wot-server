use super::*;
use std::sync::Arc;
use wot_shared_kernel::{
    ArmorDevice, ArmorMesh, ArmorTriangle, Device, ExplosiveShell, GunLoading, GunPerformance,
    MountedArmor, ShellBallistics, ShellEffects, VehiclePerformance,
};

fn shot(kind: ShellKind, penetration: f32) -> Shot {
    Shot {
        origin: Vec3::new(0.5, 1.0, -25.0),
        direction: Vec3::Z,
        damage: 100,
        max_distance: 700.0,
        effects: ShellEffects::default(),
        ballistics: ShellBallistics {
            kind,
            caliber_mm: 90.0,
            penetration_mm: [penetration; 2],
            penetration_randomization: 0.0,
            damage_randomization: 0.0,
            uniform_penetration: false,
            uniform_damage: false,
            far_damage: 100.0,
            damage_limited_range: f32::INFINITY,
            device_damage: [0.0; 2],
            explosive: None,
            speed: 500.0,
            gravity: 0.0,
            normalization: 5.0_f32.to_radians(),
            ricochet_cos: 70.0_f32.to_radians().cos(),
            device_protection: Default::default(),
            trace_ricochet: true,
            obstacle_damage: None,
            obstacle_penetration_loss: None,
        },
        penetration_roll: 1.0,
        damage_roll: 1.0,
        travelled: 0.0,
        penetration_loss: 0.0,
        ricocheted: false,
        heat_jet_origin: None,
    }
}

fn plate(thickness_mm: f32, damage_factor: f32) -> ArmorPlate {
    ArmorPlate {
        thickness_mm,
        uses_spall_liner: true,
        damage_factor,
        angled: true,
        ricochets: true,
        caliber_ricochet: true,
        caliber_normalization: true,
        once: false,
        device: None,
    }
}

fn surface(distance: f32, material: u32, plate: ArmorPlate, angle: f32) -> Surface {
    let angle = angle.to_radians();
    Surface {
        distance,
        material,
        plate,
        cosine: angle.cos(),
        track_damage_factor: 1.0,
        blast_armor_mm: plate.thickness_mm,
        normal: Vec3::new(angle.sin(), 0.0, -angle.cos()),
        segment: ImpactSegment {
            part: 1,
            start: [128, 128, 0],
            end: [128, 128, 255],
        },
    }
}

#[test]
fn ap_normalizes_and_uses_both_caliber_rules() {
    let mut shot = shot(ShellKind::ArmorPiercing, 85.0);
    let angled = surface(30.0, 1, plate(50.0, 1.0), 60.0);
    let hit = shot
        .resolve_surfaces(&[angled], &BattleParameters::default())
        .unwrap();
    assert_eq!(hit.outcome, ArmorOutcome::Blocked);
    assert!(hit.effective_mm < 100.0 && hit.effective_mm > 85.0);

    shot.ballistics.caliber_mm = 120.0;
    assert_eq!(
        shot.resolve_surfaces(&[angled], &BattleParameters::default())
            .unwrap()
            .outcome,
        ArmorOutcome::Penetrated
    );
    let steep = surface(30.0, 1, plate(30.0, 1.0), 75.0);
    shot.ballistics.caliber_mm = 90.0;
    let bounce = shot
        .resolve_surfaces(&[steep], &BattleParameters::default())
        .unwrap();
    assert_eq!(bounce.outcome, ArmorOutcome::Ricochet);
    let reflected = bounce.reflected.unwrap();
    assert!(reflected.dot(steep.normal) > 0.0);
    let onward = shot
        .ricochet_from(bounce, &BattleParameters::default())
        .unwrap();
    assert!(onward.ricocheted);
    assert_eq!(onward.penetration_at(0.0), 85.0 * 0.75);
    let clearance = BattleParameters::default().projectile_contact_clearance_metres;
    assert!(
        (onward.max_distance - (shot.max_distance - bounce.distance - clearance)).abs() < 0.0001
    );
    let mut limited = BattleParameters {
        ricochet_range_calibers: 10.0,
        ..Default::default()
    };
    let onward = shot.ricochet_from(bounce, &limited).unwrap();
    assert!((onward.max_distance + clearance - 0.9).abs() < 1e-6);
    limited.ricochet_range_calibers = 0.0;
    assert!(shot.ricochet_from(bounce, &limited).is_none());
    shot.max_distance = bounce.distance + 0.3;
    let onward = shot
        .ricochet_from(bounce, &BattleParameters::default())
        .unwrap();
    assert!(
        (onward.max_distance + BattleParameters::default().projectile_contact_clearance_metres
            - 0.3)
            .abs()
            < 1e-5
    );
    shot.max_distance = bounce.distance;
    assert!(
        shot.ricochet_from(bounce, &BattleParameters::default())
            .is_none()
    );
    assert!(
        onward
            .resolve_surfaces(&[steep], &BattleParameters::default())
            .unwrap()
            .reflected
            .is_none()
    );
    shot.ballistics.caliber_mm = 100.0;
    shot.ballistics.penetration_mm = [45.0; 2];
    assert_eq!(
        shot.resolve_surfaces(&[steep], &BattleParameters::default())
            .unwrap()
            .outcome,
        ArmorOutcome::Blocked,
        "overmatch bypasses ricochet while penetration still depends on effective armor"
    );
}

#[test]
fn apcr_and_heat_use_their_own_incidence_and_ricochet_rules() {
    let parameters = BattleParameters::default();
    let mut apcr = shot(ShellKind::ArmorPiercing, 200.0);
    apcr.ballistics.normalization = 2.0_f32.to_radians();
    let screen = surface(20.0, 1, plate(10.0, 0.0), 0.0);
    let at_threshold = surface(20.2, 2, plate(30.0, 1.0), 70.0);
    let bounce = apcr
        .resolve_surfaces(&[screen, at_threshold], &parameters)
        .unwrap();
    assert_eq!(bounce.outcome, ArmorOutcome::Ricochet);
    assert_eq!(bounce.first_pierced_screen, Some(screen.segment));
    let reflected = apcr.ricochet_from(bounce, &parameters).unwrap();
    assert_eq!(reflected.penetration_at(0.0), (200.0 - 10.0) * 0.75);
    let mut heat = shot(
        ShellKind::HollowCharge {
            jet_loss_per_metre: 0.5,
        },
        200.0,
    );
    heat.ballistics.ricochet_cos = 85.0_f32.to_radians().cos();
    let below = surface(20.2, 2, plate(10.0, 1.0), 84.9);
    assert_eq!(
        heat.resolve_surfaces(&[below], &parameters)
            .unwrap()
            .outcome,
        ArmorOutcome::Penetrated
    );
    let threshold = surface(20.2, 2, plate(10.0, 1.0), 85.0);
    let bounce = heat.resolve_surfaces(&[threshold], &parameters).unwrap();
    assert_eq!(bounce.outcome, ArmorOutcome::Ricochet);
    assert_eq!(
        heat.ricochet_from(bounce, &parameters)
            .unwrap()
            .penetration_at(0.0),
        200.0
    );
    let jet = heat
        .resolve_surfaces(&[screen, threshold], &parameters)
        .unwrap();
    assert_eq!(jet.outcome, ArmorOutcome::Penetrated);
}

#[test]
fn heat_uses_remaining_penetration_and_loses_power_across_the_gap() {
    let shot = shot(
        ShellKind::HollowCharge {
            jet_loss_per_metre: 0.5,
        },
        150.0,
    );
    let screen = surface(30.0, 1, plate(20.0, 0.0), 0.0);
    let close = surface(30.2, 2, plate(90.0, 1.0), 0.0);
    let far = surface(31.2, 2, plate(90.0, 1.0), 0.0);
    assert_eq!(
        shot.resolve_surfaces(&[screen, close], &BattleParameters::default())
            .unwrap()
            .outcome,
        ArmorOutcome::Penetrated
    );
    assert_eq!(
        shot.resolve_surfaces(&[screen, far], &BattleParameters::default())
            .unwrap()
            .outcome,
        ArmorOutcome::Blocked
    );
}

#[test]
fn a_heat_jet_crossing_two_angled_screens_has_the_same_power_across_flight_steps() {
    let shot = shot(
        ShellKind::HollowCharge {
            jet_loss_per_metre: 0.5,
        },
        220.0,
    );
    let parameters = BattleParameters::default();
    let first = surface(30.0, 1, plate(40.0, 0.0), 60.0);
    let second = surface(30.2, 2, plate(20.0, 0.0), 60.0);
    let hull = surface(30.6, 3, plate(70.0, 1.0), 0.0);
    // The 40 mm plate costs 80 mm of penetration. Its jet gap starts 40 mm past contact.
    let at_second = (220.0 - 80.0) * (1.0 - (0.2 - 0.04) * 0.5);
    let at_hull = (at_second - 40.0) * (1.0 - (0.4 - 0.02) * 0.5);
    let combined = shot
        .resolve_surfaces(&[first, second, hull], &parameters)
        .unwrap();
    assert_eq!(combined.outcome, ArmorOutcome::Penetrated);
    assert!((combined.remaining_mm - (at_hull - 70.0)).abs() < 0.001);
    let mut continued = shot;
    for layer in [first, second] {
        let local = Surface {
            distance: layer.distance - continued.travelled,
            ..layer
        };
        let pierced = continued.resolve_surfaces(&[local], &parameters).unwrap();
        continued = continued.through_screen(pierced, &parameters).unwrap();
    }
    let local = Surface {
        distance: hull.distance - continued.travelled,
        ..hull
    };
    let split = continued.resolve_surfaces(&[local], &parameters).unwrap();
    assert_eq!(split.outcome, combined.outcome);
    assert!((split.remaining_mm - combined.remaining_mm).abs() < 0.001);
    let steep = Surface {
        cosine: 0.05,
        ..local
    };
    assert_eq!(
        continued
            .resolve_surfaces(&[steep], &parameters)
            .unwrap()
            .outcome,
        ArmorOutcome::Blocked
    );
}

#[test]
fn modern_he_spalls_at_main_armor_and_respects_screen_loss() {
    let mut shot = shot(
        ShellKind::HighExplosive {
            shield_penetration: true,
            obstacle_penetration: true,
        },
        100.0,
    );
    shot.ballistics.explosive = Some(ExplosiveShell {
        spall_damage: [50.0; 2],
        ..ExplosiveShell::default()
    });
    let screen = surface(30.0, 1, plate(20.0, 0.0), 0.0);
    let hull = surface(30.3, 2, plate(60.0, 1.0), 0.0);
    let direct = shot
        .resolve_surfaces(&[hull], &BattleParameters::default())
        .unwrap();
    assert_eq!(
        (direct.outcome, direct.damage),
        (ArmorOutcome::Penetrated, 100)
    );
    let screened = shot
        .resolve_surfaces(&[screen, hull], &BattleParameters::default())
        .unwrap();
    assert_eq!(screened.outcome, ArmorOutcome::Spall);
    assert!((1..50).contains(&screened.damage));
    assert_eq!(screened.material, 2);
    assert_eq!(screened.remaining_mm, 40.0);
    let extreme = surface(30.3, 2, plate(60_000.0, 1.0), 0.0);
    let minimum = shot
        .resolve_surfaces(&[extreme], &BattleParameters::default())
        .unwrap();
    assert_eq!((minimum.outcome, minimum.damage), (ArmorOutcome::Spall, 1));

    let thick_screen = surface(30.0, 1, plate(110.0, 0.0), 0.0);
    let stopped = shot
        .resolve_surfaces(&[thick_screen, hull], &BattleParameters::default())
        .unwrap();
    assert_eq!(
        (stopped.outcome, stopped.damage),
        (ArmorOutcome::ScreenBlocked, 0)
    );
    let no_hull = shot
        .resolve_surfaces(&[screen], &BattleParameters::default())
        .unwrap();
    assert_eq!(
        (no_hull.outcome, no_hull.damage),
        (ArmorOutcome::ScreenPenetrated, 0)
    );
}

#[test]
fn he_reaching_main_armor_after_a_pierced_screen_still_spalls_at_zero_penetration() {
    let mut shot = shot(
        ShellKind::HighExplosive {
            shield_penetration: true,
            obstacle_penetration: true,
        },
        50.0,
    );
    shot.ballistics.explosive = Some(ExplosiveShell {
        spall_damage: [50.0; 2],
        ..Default::default()
    });
    let parameters = BattleParameters::default();
    let screen = surface(20.0, 1, plate(45.0, 0.0), 0.0);
    let hull = surface(20.2, 2, plate(60.0, 1.0), 0.0);
    let pierced = shot.resolve_surfaces(&[screen], &parameters).unwrap();
    assert_eq!(pierced.remaining_mm, 0.0);
    let continued = shot.through_screen(pierced, &parameters).unwrap();
    let local = Surface {
        distance: hull.distance - continued.travelled,
        ..hull
    };
    let split = continued.resolve_surfaces(&[local], &parameters).unwrap();
    let combined = shot.resolve_surfaces(&[screen, hull], &parameters).unwrap();
    assert_eq!(split.outcome, ArmorOutcome::Spall);
    assert_eq!(combined.damage, split.damage);
    let unscreened = shot.resolve_surfaces(&[hull], &parameters).unwrap();
    assert_eq!(
        (unscreened.outcome, unscreened.damage),
        (split.outcome, split.damage)
    );
    let second_screen = Surface {
        plate: plate(1.0, 0.0),
        ..local
    };
    assert_eq!(
        continued
            .resolve_surfaces(&[second_screen], &parameters)
            .unwrap()
            .outcome,
        ArmorOutcome::ScreenBlocked
    );
}

#[test]
fn he_detonation_uses_the_shell_radius_and_device_curve_until_the_next_hull_plate() {
    let mut shot = shot(
        ShellKind::HighExplosive {
            shield_penetration: true,
            obstacle_penetration: true,
        },
        200.0,
    );
    shot.ballistics.device_damage = [244.0; 2];
    shot.ballistics.explosive = Some(ExplosiveShell {
        explosion_radius: 5.05,
        edge_factor: 1.0,
        spall_radius: 1.0,
        spall_damage: [50.0; 2],
        spall_device_damage: [120.0; 2],
        ..Default::default()
    });
    let front = surface(20.0, 1, plate(50.0, 1.0), 0.0);
    let far_plate = surface(23.0, 2, plate(50.0, 1.0), 0.0);
    let mut device = surface(22.0, 3, plate(0.0, 0.0), 0.0);
    device.plate.device = Some(ArmorDevice {
        device: Device::Optics,
        projectile_chance: 0.0,
        explosion_chance: 1.0,
        can_ignite_engine: false,
        health: None,
    });
    let parameters = BattleParameters::default();
    let direct = shot
        .resolve_surfaces(&[front, device, far_plate], &parameters)
        .unwrap();
    let hits: Vec<_> = direct
        .devices
        .iter()
        .flatten()
        .map(|strike| (strike.device, strike.damage, strike.explosion))
        .collect();
    assert_eq!(hits, [(Device::Optics, 244, true)]);
    let occluded = shot
        .resolve_surfaces(
            &[
                front,
                far_plate,
                Surface {
                    distance: 24.0,
                    ..device
                },
            ],
            &parameters,
        )
        .unwrap();
    assert!(!occluded.explosion_reached_device);
    let out_of_range = shot
        .resolve_surfaces(
            &[
                front,
                Surface {
                    distance: 25.1,
                    ..device
                },
            ],
            &parameters,
        )
        .unwrap();
    assert!(!out_of_range.explosion_reached_device);
    shot.ballistics.penetration_mm = [10.0; 2];
    let exterior = shot
        .resolve_surfaces(&[front, device], &parameters)
        .unwrap();
    assert!(!exterior.explosion_reached_device);
    let spall = shot
        .resolve_surfaces(
            &[
                front,
                Surface {
                    distance: 20.8,
                    ..device
                },
            ],
            &parameters,
        )
        .unwrap();
    assert!(
        spall
            .devices
            .iter()
            .flatten()
            .any(|strike| strike.device == Device::Optics
                && strike.damage == 120
                && strike.explosion)
    );
}

#[test]
fn conventional_he_explosions_resolve_exposed_devices_and_hull_absorption_separately() {
    let mut shot = shot(
        ShellKind::HighExplosive {
            shield_penetration: false,
            obstacle_penetration: false,
        },
        10.0,
    );
    shot.ballistics.device_damage = [100.0; 2];
    shot.ballistics.explosive = Some(ExplosiveShell {
        artillery_radius: 5.0,
        edge_factor: 1.0,
        splash_factor: 0.5,
        armor_absorption: 1.0,
        ..Default::default()
    });
    let mut screen = surface(29.8, 1, plate(10.0, 0.0), 0.0);
    screen.plate.once = true;
    let hull = surface(30.0, 2, plate(40.0, 1.0), 0.0);
    let mut module = surface(30.2, 3, plate(0.0, 0.0), 0.0);
    module.plate.device = Some(ArmorDevice {
        device: Device::Engine,
        can_ignite_engine: true,
        health: None,
        projectile_chance: 0.0,
        explosion_chance: 1.0,
    });
    let path = ArmorPath {
        surfaces: vec![screen, screen, hull, module],
        external_limit: 30.0,
    };
    assert_eq!(path.exposed_blast_armor(), Some((30.0, 50.0)));
    let parameters = BattleParameters::default();
    let hit = shot.resolve_surfaces(&[hull, module], &parameters).unwrap();
    assert_eq!(hit.damage, 10);
    let engine = hit.devices[0].unwrap();
    assert_eq!(engine.device, Device::Engine);
    assert!(engine.explosion);
    assert_eq!(engine.damage, 10);

    let shell = shot.ballistics.explosive.unwrap();
    for (standoff, reaches_engine) in [(0.2, true), (2.0, false)] {
        let mut blast = BlastDevices::default();
        let hull = Surface {
            distance: standoff,
            ..hull
        };
        let engine = Surface {
            distance: standoff + 0.1,
            ..module
        };
        blast.sample_surfaces(
            [hull, engine].into_iter(),
            shell,
            100.0,
            0.9,
            Default::default(),
        );
        assert_eq!(
            blast
                .strikes(&shot, &parameters)
                .iter()
                .any(Option::is_some),
            reaches_engine
        );
    }

    module.distance = 31.0;
    let hit = shot.resolve_surfaces(&[hull, module], &parameters).unwrap();
    assert!(hit.devices.iter().all(Option::is_none));
    module.distance = 30.2;
    shot.ballistics.device_protection.indirect.insert(3);
    let hit = shot.resolve_surfaces(&[hull, module], &parameters).unwrap();
    assert_eq!(hit.damage, 10);
    assert!(hit.devices.iter().all(Option::is_none));
}

#[test]
fn a_ray_can_strike_an_off_center_part_or_pass_through_empty_space() {
    let mesh = Arc::new(ArmorMesh {
        engine_compartment: None,
        bounds: [Vec3::new(-1.0, 0.0, -0.2), Vec3::new(1.0, 2.0, 0.2)],
        triangles: vec![ArmorTriangle {
            vertices: [
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(1.0, 1.0, 0.0),
                Vec3::new(0.0, 2.0, 0.0),
            ],
            material: 1,
            plate: plate(40.0, 1.0),
        }],
    });
    let armor = [
        None,
        None,
        Some(MountedArmor {
            offset: Vec3::ZERO,
            mesh,
        }),
        None,
    ];
    let tank = Tank::new(
        BattleParameters::default(),
        Vec3::ZERO,
        Vec3::ZERO,
        100,
        vec![],
        Some(VehiclePerformance {
            artillery: false,
            forward_speed: 12.0,
            reverse_speed: 5.0,
            hull_traverse: 0.5,
            mobility: Default::default(),
            ramming: Default::default(),
            turret_bounds: None,
            turret_pivot: Some(Vec3::ZERO),
            armor,
            spotting: None,
            spotting_crew: None,
            device_health: Default::default(),
            crew_hit_chance_factor: 1.0,
            gunner_materials: vec![],
            gun: GunPerformance {
                turret_traverse: 0.0,
                gun_traverse: 0.0,
                yaw_limits: None,
                min_pitch: vec![],
                max_pitch: vec![],
                aiming_time: 0.0,
                base_dispersion_angle: None,
                dispersion_turret_rotation: 0.0,
                dispersion_after_shot: 0.0,
                dispersion_multiplier: 1.0,
                dispersion_additive_multiplier: 1.0,
                dispersion_while_damaged: 1.0,
                shot_position: Some(Vec3::ZERO),
                barrel_tip_z: None,
                overturned_shot_interval_factor: 1.0,
                loading: GunLoading {
                    capacity: 1,
                    reload_time: 1.0,
                    intra_clip_time: 0.0,
                    forced_reload_time: 0.0,
                    autoreload_times: vec![],
                },
                shell_damage: Default::default(),
                shell_ranges: Default::default(),
                shell_effects: Default::default(),
                shell_ballistics: Default::default(),
            },
        }),
    );
    let mut shot = shot(ShellKind::ArmorPiercing, 100.0);
    let mut tank = tank;
    tank.performance
        .as_mut()
        .unwrap()
        .ramming
        .armor_protection_factor = 1.5;
    assert_eq!(
        shot.armor_path(&tank, 30.0).unwrap().exposed_blast_armor(),
        Some((25.0, 60.0))
    );
    let he = Shot {
        ballistics: ShellBallistics {
            kind: ShellKind::HighExplosive {
                shield_penetration: false,
                obstacle_penetration: false,
            },
            penetration_mm: [10.0; 2],
            explosive: Some(ExplosiveShell {
                artillery_radius: 5.0,
                armor_absorption: 1.0,
                splash_factor: 0.9,
                ..Default::default()
            }),
            ..shot.ballistics
        },
        ..shot
    };
    let hit = he
        .resolve_armor(
            42,
            &he.armor_path(&tank, 30.0).unwrap(),
            &BattleParameters::default(),
            true,
            None,
        )
        .unwrap();
    assert_eq!((hit.outcome, hit.damage), (ArmorOutcome::DirectBlast, 30));
    let triangle = &mut Arc::get_mut(
        &mut tank.performance.as_mut().unwrap().armor[2]
            .as_mut()
            .unwrap()
            .mesh,
    )
    .unwrap()
    .triangles[0];
    triangle.plate.uses_spall_liner = false;
    triangle.plate.device = Some(ArmorDevice {
        device: Device::Crew(7),
        can_ignite_engine: false,
        health: None,
        projectile_chance: 0.5,
        explosion_chance: 0.25,
    });
    tank.performance.as_mut().unwrap().crew_hit_chance_factor = 0.4;
    assert_eq!(
        shot.armor_path(&tank, 30.0).unwrap().exposed_blast_armor(),
        Some((25.0, 40.0))
    );
    let hit = he
        .resolve_armor(
            42,
            &he.armor_path(&tank, 30.0).unwrap(),
            &BattleParameters::default(),
            true,
            None,
        )
        .unwrap();
    assert_eq!((hit.outcome, hit.damage), (ArmorOutcome::DirectBlast, 50));
    let path = shot.armor_path(&tank, shot.max_distance).unwrap();
    let crew = path.surfaces[0].plate.device.unwrap();
    assert_eq!((crew.projectile_chance, crew.explosion_chance), (0.2, 0.1));
    assert_eq!(path.first_distance(), 25.0);
    let hit = shot
        .resolve_armor(42, &path, &BattleParameters::default(), true, None)
        .unwrap();
    assert_eq!(hit.distance, 25.0);
    assert_eq!(hit.segment.part, 2);
    assert_eq!(hit.segment.start[0], 191);
    assert_eq!(hit.segment.end[0], 191);
    assert!(hit.segment.start[2] < hit.segment.end[2]);
    assert!(shot.armor_path(&tank, 24.9).is_none());
    shot.origin.x = -0.5;
    assert!(shot.armor_path(&tank, shot.max_distance).is_none());
}

#[test]
fn disabling_combat_rng_uses_nominal_rolls_and_guarantees_module_and_crew_strikes() {
    let mut shot = shot(ShellKind::ArmorPiercing, 100.0);
    shot.ballistics.device_damage = [50.0; 2];
    let entry = surface(30.0, 1, plate(50.0, 1.0), 0.0);
    let mut engine = surface(30.25, 2, plate(0.0, 0.0), 0.0);
    engine.plate.device = Some(ArmorDevice {
        device: Device::Engine,
        can_ignite_engine: true,
        health: None,
        projectile_chance: 0.0,
        explosion_chance: 0.0,
    });
    let mut crew = surface(30.5, 3, plate(0.0, 0.0), 0.0);
    crew.plate.device = engine.plate.device.map(|device| ArmorDevice {
        device: Device::Crew(7),
        ..device
    });
    let mut beyond = crew;
    beyond.distance = 31.0;
    beyond.plate.device = crew.plate.device.map(|device| ArmorDevice {
        device: Device::Crew(8),
        ..device
    });
    let surfaces = [entry, engine, crew, beyond];
    let mut parameters = BattleParameters::default();
    let hit = shot.resolve_surfaces(&surfaces, &parameters).unwrap();
    assert!(hit.devices.iter().all(Option::is_none));

    parameters.combat_rng = false;
    assert_eq!(roll(0.25, true, &parameters), 1.0);
    assert_eq!(roll(0.25, false, &parameters), 1.0);
    let hit = shot.resolve_surfaces(&surfaces, &parameters).unwrap();
    assert_eq!(hit.damage, 100);
    assert_eq!(
        hit.devices
            .iter()
            .flatten()
            .map(|hit| (hit.device, hit.damage))
            .collect::<Vec<_>>(),
        [(Device::Engine, 50), (Device::Crew(7), 50)]
    );
    shot.ballistics
        .device_protection
        .direct
        .insert(crew.material as u8);
    let hit = shot.resolve_surfaces(&surfaces, &parameters).unwrap();
    assert_eq!(
        hit.devices
            .iter()
            .flatten()
            .map(|strike| strike.device)
            .collect::<Vec<_>>(),
        [Device::Engine]
    );
    shot.ballistics
        .device_protection
        .indirect
        .insert(engine.material as u8);
    shot.ballistics.kind = ShellKind::HighExplosive {
        shield_penetration: true,
        obstacle_penetration: true,
    };
    shot.ballistics.penetration_mm = [1.0; 2];
    shot.ballistics.explosive = Some(ExplosiveShell {
        spall_radius: 0.75,
        spall_damage: [25.0; 2],
        spall_device_damage: [25.0; 2],
        ..Default::default()
    });
    let spall_hits = shot
        .resolve_surfaces(&surfaces, &parameters)
        .unwrap()
        .devices;
    assert_eq!(
        spall_hits
            .iter()
            .flatten()
            .map(|strike| strike.device)
            .collect::<Vec<_>>(),
        [Device::Crew(7)]
    );
}

#[test]
fn penetrating_shell_traces_devices_before_the_next_hull_surface() {
    let mut shot = shot(ShellKind::ArmorPiercing, 100.0);
    shot.ballistics.device_damage = [50.0; 2];
    let entry = surface(30.0, 1, plate(50.0, 1.0), 0.0);
    let mut engine = surface(30.25, 2, plate(0.0, 0.0), 0.0);
    engine.plate.device = Some(ArmorDevice {
        device: Device::Engine,
        can_ignite_engine: true,
        health: None,
        projectile_chance: 1.0,
        explosion_chance: 0.0,
    });
    let exit = surface(30.5, 3, plate(50.0, 1.0), 0.0);
    let hit = shot
        .resolve_surfaces(&[entry, engine, exit], &BattleParameters::default())
        .unwrap();
    assert_eq!(hit.outcome, ArmorOutcome::Penetrated);
    assert_eq!(hit.devices[0].unwrap().device, Device::Engine);
    assert_eq!(hit.devices[0].unwrap().damage, 50);
    let no_reserve = Surface {
        plate: plate(100.0, 1.0),
        ..entry
    };
    let empty = shot
        .resolve_surfaces(&[no_reserve, engine], &BattleParameters::default())
        .unwrap();
    assert_eq!(empty.outcome, ArmorOutcome::Penetrated);
    assert!(empty.devices.iter().all(Option::is_none));
    let beyond = surface(29.8, 3, plate(50.0, 1.0), 0.0);
    let blocked = shot
        .resolve_surfaces(&[beyond, entry, engine], &BattleParameters::default())
        .unwrap();
    assert!(blocked.devices.iter().all(Option::is_none));
}

#[test]
fn once_only_internal_materials_take_one_hit_roll_and_one_penetration_charge() {
    let parameters = BattleParameters::default();
    let hull = surface(30.0, 1, plate(50.0, 1.0), 0.0);
    let mut driver = surface(30.1, 42, plate(0.0, 0.0), 0.0);
    driver.plate.once = true;
    driver.plate.device = Some(ArmorDevice {
        device: Device::Crew(42),
        can_ignite_engine: false,
        health: None,
        projectile_chance: 0.33,
        explosion_chance: 0.15,
    });
    let second_face = Surface {
        distance: 30.2,
        ..driver
    };
    let mut ap = shot(ShellKind::ArmorPiercing, 65.0);
    ap.ballistics.device_damage = [50.0; 2];
    let mut he = shot(
        ShellKind::HighExplosive {
            shield_penetration: true,
            obstacle_penetration: true,
        },
        20.0,
    );
    he.ballistics.explosive = Some(ExplosiveShell {
        spall_damage: [50.0; 2],
        spall_device_damage: [25.0; 2],
        spall_radius: 1.0,
        piercing_spalls: true,
        ..Default::default()
    });
    for shell in [ap, he] {
        for once in [true, false] {
            let mut faces = [hull, driver, second_face];
            faces[1].plate.once = once;
            faces[2].plate.once = once;
            // Both crew chances miss on the first draw (0.603) and succeed on the second (0.005).
            fastrand::seed(0);
            let hit = shell.resolve_surfaces(&faces, &parameters).unwrap();
            assert_eq!(hit.devices.iter().flatten().count(), usize::from(!once));
        }
    }

    let mut first = surface(30.1, 8, plate(10.0, 0.0), 0.0);
    first.plate.once = true;
    let back = Surface {
        distance: 30.2,
        ..first
    };
    driver.distance = 30.3;
    driver.plate.device.as_mut().unwrap().projectile_chance = 1.0;
    let hit = ap
        .resolve_surfaces(&[hull, first, back, driver], &parameters)
        .unwrap();
    assert_eq!(hit.devices[0].unwrap().device, Device::Crew(42));
}

#[test]
fn layered_and_secondary_impacts_keep_distance_loss_and_remaining_penetration() {
    let mut shot = shot(ShellKind::ArmorPiercing, 100.0);
    shot.ballistics.penetration_mm = [100.0, 55.0];
    let screen = surface(150.0, 1, plate(25.0, 0.0), 0.0);
    let hit = shot
        .resolve_surfaces(&[screen], &BattleParameters::default())
        .unwrap();
    assert_eq!(hit.outcome, ArmorOutcome::ScreenPenetrated);
    assert_eq!(hit.remaining_mm, 65.0);
    let next = shot
        .through_screen(hit, &BattleParameters::default())
        .unwrap();
    assert!((next.penetration_at(100.0) - 55.0).abs() < 0.002);
    assert!(next.max_distance < shot.max_distance);
    let armor = surface(100.0, 2, plate(60.0, 1.0), 0.0);
    assert_eq!(
        next.resolve_surfaces(&[armor], &BattleParameters::default())
            .unwrap()
            .outcome,
        ArmorOutcome::Blocked
    );
}

#[test]
fn shell_curves_can_limit_reach_before_the_nominal_range() {
    use wot_shared_kernel::shell_zero_distance;
    let reach = shell_zero_distance([50.0, 5.0]);
    assert_eq!(reach, 550.0);
    assert_eq!(shell_value_at_distance([50.0, 5.0], reach), 0.0);
    assert!(shell_zero_distance([50.0; 2]).is_infinite());
}

#[test]
fn across_hull_tracks_require_penetration_of_both_hull_faces() {
    let mut shot = shot(ShellKind::ArmorPiercing, 90.0);
    shot.ballistics.device_damage = [50.0; 2];
    let track = |distance, material, device| {
        let mut contact = surface(distance, material, plate(10.0, 0.0), 0.0);
        contact.plate.once = true;
        contact.plate.device = Some(ArmorDevice {
            device,
            can_ignite_engine: false,
            health: None,
            projectile_chance: 1.0,
            explosion_chance: 0.0,
        });
        contact
    };
    let left = track(29.5, 1, Device::TrackLeft);
    let entry = surface(30.0, 3, plate(20.0, 1.0), 0.0);
    let mut exit = surface(32.0, 3, plate(20.0, 1.0), 0.0);
    exit.normal = -exit.normal;
    let right = track(32.5, 2, Device::TrackRight);
    let parameters = BattleParameters::default();
    let devices = |hit: ArmorHit| {
        hit.devices
            .into_iter()
            .flatten()
            .map(|strike| strike.device)
            .collect::<Vec<_>>()
    };
    for (budget, expected) in [
        (90.0, vec![Device::TrackLeft, Device::TrackRight]),
        (55.0, vec![Device::TrackLeft]),
        (40.0, vec![Device::TrackLeft]),
    ] {
        shot.ballistics.penetration_mm = [budget; 2];
        let hit = shot
            .resolve_surfaces(&[left, entry, exit, right], &parameters)
            .unwrap();
        assert_eq!(hit.outcome, ArmorOutcome::Penetrated);
        assert_eq!(hit.damage, 100);
        assert_eq!(devices(hit), expected);
    }
    shot.ballistics.penetration_mm = [90.0; 2];
    assert_eq!(
        devices(shot.resolve_surfaces(&[left, right], &parameters).unwrap()),
        [Device::TrackLeft, Device::TrackRight],
    );
    assert_eq!(
        devices(
            shot.resolve_surfaces(&[left, entry, right], &parameters)
                .unwrap()
        ),
        [Device::TrackLeft],
    );
}

#[test]
fn amx_30_b_shell_can_break_a_fresh_hwk_40_track_at_the_ends() {
    use crate::domain::devices::Condition;
    use std::{collections::BTreeMap, time::Instant};
    use wot_shared_kernel::DeviceHealth;

    let parameters = BattleParameters::default();
    let mut shot = shot(ShellKind::ArmorPiercing, 260.0);
    shot.damage = 390;
    shot.ballistics.far_damage = 390.0;
    shot.ballistics.device_damage = [150.0; 2];
    let mut contact = surface(30.0, 1, plate(20.0, 0.0), 0.0);
    contact.plate.device = Some(ArmorDevice {
        device: Device::TrackLeft,
        can_ignite_engine: false,
        health: Some(DeviceHealth {
            maximum: 240,
            repaired: 180,
            repair_seconds: 6.0,
            fire_chance: 0.0,
        }),
        projectile_chance: 1.0,
        explosion_chance: 1.0,
    });
    for (factor, damage, broken) in [(1.0, 390, true), (1.0 / 3.0, 130, false)] {
        contact.track_damage_factor = factor;
        let hit = shot.resolve_surfaces(&[contact], &parameters).unwrap();
        assert_eq!(hit.damage, 0);
        assert_eq!(hit.devices[0].unwrap().damage, damage);
        let mut condition = Condition::default();
        condition.apply(
            &hit.devices,
            &BTreeMap::new(),
            false,
            Instant::now(),
            &parameters,
        );
        assert_eq!(condition.immobilized(), broken);
    }
}
