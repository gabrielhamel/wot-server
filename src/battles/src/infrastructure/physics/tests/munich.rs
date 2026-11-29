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
    mounted_tracks(resources, vehicle, hull_bounds, "french/F118_Char_Mle_75")
}

fn mounted_tracks(
    resources: &ResourceBundle,
    mut vehicle: VehiclePerformance,
    hull_bounds: [Vec3; 2],
    name: &str,
) -> VehiclePerformance {
    vehicle.mobility.collision_bounds = Some(hull_bounds);
    let mut mesh = resources
        .read(format!("vehicles/{name}/collision_client/Chassis.armor"))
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
        let mut fixture = munich_fixture(
            &resources,
            &scenery,
            position,
            Vec3::Z * yaw,
            profile.clone(),
        );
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

fn munich_fixture(
    resources: &ResourceBundle,
    scenery: &Scenery,
    position: Vec3,
    direction: Vec3,
    profile: VehiclePerformance,
) -> Fixture {
    let geometry = "spaces/17_munchen";
    let terrain = Terrain::load(resources, geometry).unwrap();
    let parameters = BattleParameters::default();
    let mut physics = ArenaPhysics::new(
        &terrain,
        scenery,
        [Vec2::splat(-500.0), Vec2::splat(500.0)],
        parameters,
    )
    .unwrap();
    let tank = Tank::new(
        parameters,
        position,
        direction,
        100,
        Vec::new(),
        Some(profile),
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
        scenery,
        [(position - Vec3::splat(10.0), position + Vec3::splat(10.0))],
    );
    Fixture {
        terrain,
        physics,
        chassis,
        tank,
    }
}

fn carro(resources: &ResourceBundle) -> VehiclePerformance {
    let mut vehicle = profile();
    vehicle.mobility.track_half_width = 1.30118;
    vehicle.mobility.track_half_length = 1.96036;
    vehicle.mobility.max_climb_angle = Some(25_f32.to_radians());
    mounted_tracks(
        resources,
        vehicle,
        [
            Vec3::new(-1.67859, -0.00136, -3.44836),
            Vec3::new(1.669181, 1.526714, 3.23022),
        ],
        "italy/It20_Carro_Combattimento_45t",
    )
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Munich collision data"]
fn munich_replay_obstacles_curb_preserves_approach_speed() {
    use crate::infrastructure::obstacles::test_wall_faces;
    let resources = ResourceBundle::open(std::path::Path::new(
        &std::env::var_os("WOT_RESOURCE_DIR").unwrap(),
    ))
    .unwrap();
    let profile = carro(&resources);
    for (height, yaw, command) in [
        (0.45, 0.0, 1),
        (0.45, std::f32::consts::PI, 2),
        (2.0, 0.0, 1),
    ] {
        let scenery = Scenery::test_mesh(test_wall_faces([-6.0, 6.0], [5.0, 6.0], height, None));
        let mut scene = Fixture::with_profile(Vec3::ZERO, Some(profile.clone()));
        scene.physics.scenery = scenery.physics_colliders().unwrap();
        scene.physics.scenery.update_near(
            &mut scene.physics.world,
            &scenery,
            [(Vec3::splat(-10.0), Vec3::splat(10.0))],
        );
        let body = &mut scene.physics.world.bodies[scene.chassis.body];
        body.set_rotation(Rotation::from_rotation_y(yaw), true);
        body.set_linvel(Vector::Z * 5.0, true);
        scene.tank.drive(command);
        let mut minimum_speed = f32::INFINITY;
        for _ in 0..150 {
            scene.step();
            let body = scene.body();
            if (1.0..9.0).contains(&body.translation().z) {
                minimum_speed = minimum_speed.min(body.linvel().z);
            }
        }
        eprintln!(
            "obstacle {height} m, command {command}: minimum {minimum_speed:.2} m/s, final {:?}",
            scene.tank.position
        );
        if height < 1.0 {
            assert!(scene.tank.position.z > 9.0 && minimum_speed > 4.4);
        } else {
            assert!(scene.tank.position.z < 5.0 && scene.body().linvel().z.abs() < 0.1);
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Munich collision data"]
fn munich_replay_obstacles_carro_steers_off_rubble() {
    let resources = ResourceBundle::open(std::path::Path::new(
        &std::env::var_os("WOT_RESOURCE_DIR").unwrap(),
    ))
    .unwrap();
    let scenery = Scenery::new(Arc::new(
        Obstacles::load(&resources, "spaces/17_munchen", 17).unwrap(),
    ));
    let start = Vec3::new(-141.43387, 1.0274514, -144.1832);
    let mut scene = munich_fixture(
        &resources,
        &scenery,
        start,
        Vec3::new(0.54350126, 0.17549174, -2.7831197),
        carro(&resources),
    );
    scene.tank.drive(4);
    let first = scene.step();
    assert!(first.grounded && !first.planted && first.running_gear_contacts > 0);
    for _ in 1..100 {
        scene.step();
    }
    scene.tank.drive(1);
    for _ in 100..300 {
        scene.step();
    }
    let position = scene.tank.position;
    eprintln!("Carro rubble escape from {start:?} to {position:?}");
    assert!(position.xz().distance(start.xz()) > 5.0 && position.y < 0.0);
}
