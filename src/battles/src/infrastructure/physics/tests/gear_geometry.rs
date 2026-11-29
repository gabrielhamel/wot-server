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
    let fixture = Fixture::with_profile(Vec3::ZERO, Some(vehicle));
    let gear = &fixture.chassis.running_gear;
    for (side, height) in [(-1.0, 0.9), (1.0, 1.2)] {
        let bounds = gear.bounds(side);
        assert_eq!(bounds.maxs.y, height);
        assert!((bounds.maxs.z - 3.4).abs() < 0.001);
        assert!((bounds.mins.z + 2.2).abs() < 0.001);
        assert_eq!(gear.sections(side).len(), 1);
        assert!(gear.sections(side)[0].1.as_convex_polyhedron().is_some());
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
    let fixture = Fixture::with_profile(Vec3::ZERO, Some(vehicle));
    let gear = &fixture.chassis.running_gear;
    for side in [-1.0, 1.0] {
        assert_eq!(gear.sections(side).len(), 2);
        let between_wheels = Vector::new(side, 0.6, 0.);
        for (pose, shape) in gear.sections(side) {
            assert!(!shape.contains_point(pose, between_wheels));
        }
        let extent = gear.bounds(side).half_extents();
        assert!((extent.x - 0.2).abs() < 0.001 && (extent.y - 0.6).abs() < 0.001);
    }
}
