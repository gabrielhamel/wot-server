use super::*;
use crate::infrastructure::projectile_tests::profile;
use std::sync::Arc;
use wot_shared_kernel::{
    ArmorDevice, ArmorMesh, ArmorTriangle, Device, MountedArmor, Wheel, WheelDimensions,
};

#[test]
fn equipped_track_surfaces_determine_each_sides_height_and_reach() {
    let mut vehicle = profile();
    let sample = vehicle.armor[1].as_ref().unwrap().mesh.triangles[0];
    let mut triangles = vec![sample];
    for (side, device, height) in [
        (-1.0, Device::TrackLeft, 0.9),
        (1.0, Device::TrackRight, 1.2),
    ] {
        let mut plate = sample.plate;
        plate.device = Some(ArmorDevice {
            device,
            can_ignite_engine: false,
            projectile_chance: 0.0,
            explosion_chance: 0.0,
            health: None,
        });
        for x in [side * 1.4, side] {
            let a = Vec3::new(x, 0., -2.);
            let b = Vec3::new(x, height, -2.4);
            let c = Vec3::new(x, height, 3.2);
            let d = Vec3::new(x, 0., 2.6);
            triangles.extend([[a, b, c], [c, d, a]].map(|vertices| ArmorTriangle {
                vertices,
                plate,
                material: 1,
            }));
        }
    }
    let mesh = Arc::new(ArmorMesh {
        bounds: [Vec3::splat(-4.0), Vec3::splat(4.0)],
        triangles,
        engine_compartment: None,
    });
    vehicle.armor[0] = Some(MountedArmor {
        mesh,
        offset: Vec3::Z * 0.2,
    });
    let driver = test_driver(Fixture::with_profile(Vec3::ZERO, Some(vehicle)));
    let gear = driver.asks(|scene| &scene.chassis.running_gear);
    for (side, height) in [(-1.0, 0.9), (1.0, 1.2)] {
        let bounds = gear.bounds(side);
        assert_eq!(bounds.maxs.y, height);
        assert!((bounds.maxs.z - 3.4).abs() < 0.001);
        assert!((bounds.mins.z + 2.2).abs() < 0.001);
        assert_eq!(gear.sections(side).len(), 1);
        assert!(
            gear.sections(side)[0]
                .shape
                .as_convex_polyhedron()
                .is_some()
        );
    }
}

#[test]
fn wheel_surfaces_preserve_gaps_between_axles_and_use_mounted_tyre_width() {
    let mut vehicle = profile();
    for x in [-1.0, 1.0] {
        for z in [-2.0, 2.0] {
            vehicle.mobility.wheels.push(Wheel {
                center: Vec3::new(x, 0.6, z),
                dimensions: Some(WheelDimensions {
                    radius: 0.6,
                    width: 0.4,
                }),
                steering_limit: None,
            });
        }
    }
    let driver = test_driver(Fixture::with_profile(Vec3::ZERO, Some(vehicle)));
    let gear = driver.asks(|scene| &scene.chassis.running_gear);
    for side in [-1.0, 1.0] {
        assert_eq!(gear.sections(side).len(), 2);
        let between_wheels = Vector::new(side, 0.6, 0.);
        for section in gear.sections(side) {
            assert!(!section.shape.contains_point(&section.pose, between_wheels));
        }
        let extent = gear.bounds(side).half_extents();
        assert!((extent.x - 0.2).abs() < 0.001 && (extent.y - 0.6).abs() < 0.001);
    }
}

#[test]
fn an_ebr_only_gets_traction_where_a_tyre_reaches_the_crossbar() {
    fn at_crossbar(z: f32) -> Actor<Fixture> {
        let mut vehicle = profile();
        for x in [-1.25, 1.25] {
            for axle in [-2.0, -0.70474, 0.70474, 2.0] {
                vehicle.mobility.wheels.push(Wheel {
                    center: Vec3::new(x, 0.59, axle),
                    dimensions: Some(WheelDimensions {
                        radius: 0.59,
                        width: 0.4,
                    }),
                    steering_limit: None,
                });
            }
        }
        let mut scene = Fixture::with_profile(Vec3::Y * 4.0, Some(vehicle));
        scene
            .physics
            .world
            .colliders
            .insert(ColliderBuilder::cuboid(2.0, 0.2, 0.05).translation(Vector::new(0.0, 3.8, z)));
        scene.physics.world.detect_collisions(&(), &());
        let mut driver = test_driver(scene);
        driver.attempts_to(drive(1));
        driver
    }

    let mut gap = at_crossbar(0.0);
    gap.attempts_to(check_ground_contact(25, false));
    assert!(gap.asks(Fixture::body).translation().z.abs() < 0.005);

    let mut on_unprobed_axle = at_crossbar(0.70474);
    let support = on_unprobed_axle.attempts_to(Fixture::step);
    assert_eq!(support.running_gear_contacts, 2);
    assert!(support.grounded && support.tracks == 2);
}

#[test]
fn a_two_axle_vehicle_balances_and_drives_with_four_distinct_wheel_probes() {
    let mut vehicle = profile();
    for x in [-0.9, 0.9] {
        for z in [-0.8, 0.8] {
            vehicle.mobility.wheels.push(Wheel {
                center: Vec3::new(x, 0.35, z),
                dimensions: Some(WheelDimensions {
                    radius: 0.35,
                    width: 0.25,
                }),
                steering_limit: None,
            });
        }
    }
    let scene = Fixture::with_profile(Vec3::ZERO, Some(vehicle));
    for side in [-1.0, 1.0] {
        let [rear, middle, front] = scene.chassis.running_gear.suspension_bases(side);
        assert_eq!(*rear, Some(Vector::new(side * 0.9, 0.0, -0.8)));
        assert_eq!(*middle, None);
        assert_eq!(*front, Some(Vector::new(side * 0.9, 0.0, 0.8)));
    }
    let mut driver = test_driver(scene);
    driver.attempts_to(drive(1));
    for _ in 0..90 {
        let support = driver.attempts_to(Fixture::step);
        assert!(support.planted && support.tracks == 2);
        assert_eq!(support.running_gear_contacts, 0);
    }
    assert!(driver.asks(Fixture::body).translation().z > 2.0);
}
