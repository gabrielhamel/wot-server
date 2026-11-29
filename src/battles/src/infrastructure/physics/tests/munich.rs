use super::*;
use crate::infrastructure::{ResourceBundle, obstacles::Obstacles, projectile_tests::profile};
use byteorder::{LittleEndian, ReadBytesExt};
use std::sync::Arc;
use wot_shared_kernel::{
    ArmorDevice, ArmorMesh, ArmorTriangle, Device, MountedArmor, VehiclePerformance,
};

fn char_mle_75(resources: &ResourceBundle) -> VehiclePerformance {
    let mut vehicle = profile();
    vehicle.mobility.track_half_width = 1.26023;
    vehicle.mobility.track_half_length = 1.68764;
    vehicle.mobility.max_climb_angle = Some(25_f32.to_radians());
    let hull_bounds = [
        Vec3::new(-1.603197, -0.000046, -2.764115),
        Vec3::new(1.595877, 1.650296, 3.266784),
    ];
    vehicle.mobility.collision_bounds = Some(hull_bounds);
    let mut mesh = resources
        .read("vehicles/french/F118_Char_Mle_75/collision_client/Chassis.armor")
        .unwrap();
    assert_eq!(
        mesh.read_u32::<LittleEndian>().unwrap().to_le_bytes(),
        *b"WVA1"
    );
    let count = mesh.read_u32::<LittleEndian>().unwrap();
    let plate = vehicle.armor[1].as_ref().unwrap().mesh.triangles[0].plate;
    let triangles = (0..count)
        .filter_map(|_| {
            let material = mesh.read_u32::<LittleEndian>().unwrap();
            let vertices = std::array::from_fn(|_| {
                Vec3::from_array(std::array::from_fn(|_| {
                    mesh.read_f32::<LittleEndian>().unwrap()
                }))
            });
            let device = match material {
                23 => Device::TrackLeft,
                24 => Device::TrackRight,
                _ => return None,
            };
            let mut plate = plate;
            plate.device = Some(ArmorDevice {
                device,
                can_ignite_engine: false,
                projectile_chance: 0.0,
                explosion_chance: 0.0,
                health: None,
            });
            Some(ArmorTriangle {
                material,
                vertices,
                plate,
            })
        })
        .collect();
    vehicle.armor[0] = Some(MountedArmor {
        offset: Vec3::ZERO,
        mesh: Arc::new(ArmorMesh {
            bounds: hull_bounds,
            triangles,
            engine_compartment: None,
        }),
    });
    vehicle
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Munich collision data"]
fn munich_replay_obstacles_allow_a_standing_start() {
    let resources = ResourceBundle::open(std::path::Path::new(
        &std::env::var_os("WOT_RESOURCE_DIR").unwrap(),
    ))
    .unwrap();
    let geometry = "spaces/17_munchen";
    let scenery = Scenery::new(Arc::new(Obstacles::load(&resources, geometry, 17).unwrap()));
    let profile = char_mle_75(&resources);
    for (position, yaw, minimum_progress) in [
        (
            Vec3::new(-125.31487, -0.17014492, -140.32664),
            -0.65292734_f32,
            2.0,
        ),
        (
            Vec3::new(-95.9847, -0.1701678, -112.67946),
            1.8621898_f32,
            4.0,
        ),
    ] {
        let terrain = Terrain::load(&resources, geometry).unwrap();
        let parameters = BattleParameters::default();
        let mut physics = ArenaPhysics::new(
            &terrain,
            &scenery,
            [Vec2::splat(-500.0), Vec2::splat(500.0)],
            parameters,
        )
        .unwrap();
        let direction = Vec3::Z * yaw;
        let tank = Tank::new(
            parameters,
            position,
            direction,
            100,
            Vec::new(),
            Some(profile.clone()),
        );
        let chassis = Chassis::insert(
            &mut physics.world,
            &mut physics.track_shapes,
            physics.ground_frame,
            ParticipantId(1),
            &tank,
            direction,
            RigidBodyType::Dynamic,
        );
        physics.scenery.update_near(
            &mut physics.world,
            &scenery,
            [(position - Vec3::splat(10.0), position + Vec3::splat(10.0))],
        );
        let mut fixture = Fixture {
            terrain,
            physics,
            chassis,
            tank,
        };
        fixture.tank.drive(1);
        let mut climbed = false;
        let mut peak = position.y;
        for _ in 0..150 {
            climbed |= fixture.step().climbing;
            peak = peak.max(fixture.tank.position.y);
        }
        let forward = Vec3::new(yaw.sin(), 0.0, yaw.cos());
        let progress = (fixture.tank.position - position).dot(forward);
        eprintln!(
            "Munich start {position:?}: advanced {progress:.2} m and rose {:.2} m",
            peak - position.y
        );
        assert!(
            climbed && progress > minimum_progress && (0.3..1.5).contains(&(peak - position.y)),
            "start {position:?}, finish {:?}, progress {progress}, peak {peak}",
            fixture.tank.position
        );
    }
}
