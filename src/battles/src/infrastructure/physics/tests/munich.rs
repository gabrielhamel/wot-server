use super::*;
use crate::infrastructure::{ResourceBundle, obstacles::Obstacles, projectile_tests::profile};
use byteorder::{LittleEndian, ReadBytesExt};
use std::sync::Arc;
use wot_shared_kernel::{
    ArmorDevice, ArmorMesh, ArmorTriangle, Device, MountedArmor, VehiclePerformance, Wheel,
    WheelDimensions,
};

fn char_mle_75(resources: &ResourceBundle) -> VehiclePerformance {
    let mut vehicle = profile();
    vehicle.turret_pivot = Some(Vec3::new(-0.001262, 1.571066, 0.540389));
    vehicle.mobility.track_half_width = 1.26023;
    vehicle.mobility.track_half_length = 1.68764;
    vehicle.mobility.max_climb_angle = Some(25_f32.to_radians());
    let hull_bounds = [
        Vec3::new(-1.603197, -0.000046, -2.764115),
        Vec3::new(1.595877, 1.650296, 3.266784),
    ];
    mounted_vehicle(
        resources,
        vehicle,
        hull_bounds,
        "french/F118_Char_Mle_75",
        1.16368,
    )
}

fn mounted_vehicle(
    resources: &ResourceBundle,
    mut vehicle: VehiclePerformance,
    hull_bounds: [Vec3; 2],
    name: &str,
    hull_y: f32,
) -> VehiclePerformance {
    vehicle.mobility.collision_bounds = Some(hull_bounds);
    let plate = vehicle.armor[1].as_ref().unwrap().mesh.triangles[0].plate;
    vehicle.armor[0] = Some(load_mesh(resources, name, "Chassis", plate, Vec3::ZERO));
    vehicle.armor[1] = Some(load_mesh(resources, name, "Hull", plate, Vec3::Y * hull_y));
    vehicle.armor[2] = Some(load_mesh(resources, name, "Turret_01", plate, Vec3::ZERO));
    vehicle
}

fn load_mesh(
    resources: &ResourceBundle,
    name: &str,
    part: &str,
    plate: wot_shared_kernel::ArmorPlate,
    offset: Vec3,
) -> MountedArmor {
    let mut bounds_reader = resources
        .read(format!("vehicles/{name}/collision_client/{part}.bounds"))
        .unwrap();
    assert_eq!(
        bounds_reader
            .read_u32::<LittleEndian>()
            .unwrap()
            .to_le_bytes(),
        *b"WVB1"
    );
    let bounds = std::array::from_fn(|_| {
        Vec3::from_array(std::array::from_fn(|_| {
            bounds_reader.read_f32::<LittleEndian>().unwrap()
        }))
    });
    let mut mesh = resources
        .read(format!("vehicles/{name}/collision_client/{part}.armor"))
        .unwrap();
    assert_eq!(
        mesh.read_u32::<LittleEndian>().unwrap().to_le_bytes(),
        *b"WVA1"
    );
    let count = mesh.read_u32::<LittleEndian>().unwrap();
    let triangles = (0..count)
        .map(|_| {
            let material = mesh.read_u32::<LittleEndian>().unwrap();
            let vertices = std::array::from_fn(|_| {
                Vec3::from_array(std::array::from_fn(|_| {
                    mesh.read_f32::<LittleEndian>().unwrap()
                }))
            });
            let device = match material {
                23 => Device::TrackLeft,
                24 => Device::TrackRight,
                _ => Device::Gun,
            };
            let mut plate = plate;
            plate.device = Some(ArmorDevice {
                device,
                can_ignite_engine: false,
                projectile_chance: 0.0,
                explosion_chance: 0.0,
                health: None,
            });
            ArmorTriangle {
                material,
                vertices,
                plate,
            }
        })
        .collect();
    MountedArmor {
        offset,
        mesh: Arc::new(ArmorMesh {
            bounds,
            triangles,
            engine_compartment: None,
        }),
    }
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
            BattleParameters::default(),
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
    parameters: BattleParameters,
) -> Fixture {
    let geometry = "spaces/17_munchen";
    let terrain = Terrain::load(resources, geometry).unwrap();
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
    let mut chassis = Chassis::insert(
        &mut physics.world,
        &mut physics.collision_shapes,
        physics.ground_frame,
        ParticipantId(1),
        &tank,
        direction,
        RigidBodyType::Dynamic,
    );
    assert_eq!(
        physics.world.colliders[chassis.collider]
            .shape()
            .as_compound()
            .unwrap()
            .shapes()
            .len(),
        tank.performance
            .as_ref()
            .map_or(3, |profile| (profile.mobility.wheels.len() + 1).max(3))
    );
    let turret = physics.turret_shapes.mounted(&tank).unwrap();
    turret.attach(&mut physics.world, &mut chassis, &tank, ParticipantId(1));
    let turret_handle = chassis.turret.as_ref().unwrap().collider;
    assert!(
        physics.world.colliders[turret_handle]
            .shape()
            .as_convex_polyhedron()
            .is_some()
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
    vehicle.turret_pivot = Some(Vec3::new(0.000839, 1.487835, 0.181641));
    vehicle.mobility.track_half_width = 1.30118;
    vehicle.mobility.track_half_length = 1.96036;
    vehicle.mobility.max_climb_angle = Some(25_f32.to_radians());
    mounted_vehicle(
        resources,
        vehicle,
        [
            Vec3::new(-1.67859, -0.00136, -3.44836),
            Vec3::new(1.669181, 1.526714, 3.23022),
        ],
        "italy/It20_Carro_Combattimento_45t",
        0.988815,
    )
}

fn ebr(resources: &ResourceBundle) -> VehiclePerformance {
    let mut vehicle = profile();
    vehicle.forward_speed = 70.0 / 3.6;
    vehicle.reverse_speed = 50.0 / 3.6;
    vehicle.hull_traverse = 34_f32.to_radians();
    vehicle.turret_pivot = Some(Vec3::new(0.0, 1.428515, -0.007033));
    vehicle.mobility.mass_kg = 17_000.0;
    vehicle.mobility.power_per_kg = 31.15;
    vehicle.mobility.track_half_width = 1.17927;
    vehicle.mobility.track_half_length = 2.01876;
    vehicle.mobility.max_climb_angle = Some(25_f32.to_radians());
    vehicle.mobility.terrain_resistance = [1.0, 1.35, 1.95];
    vehicle.mobility.turns_in_place = false;
    for side in [-1.0, 1.0] {
        for direction in [-1.0, 1.0] {
            for (x, y, z, radius, steering_limit) in [
                (1.02554, 0.610064, 2.1392, 0.609, Some(0.35)),
                (1.02554, 0.580628, 0.704743, 0.59, None),
            ] {
                vehicle.mobility.wheels.push(Wheel {
                    center: Vec3::new(side * x, y, direction * z),
                    dimensions: Some(WheelDimensions {
                        radius,
                        width: 0.35,
                    }),
                    steering_limit,
                });
            }
        }
    }
    mounted_vehicle(
        resources,
        vehicle,
        [
            Vec3::new(-1.003873, 0.386241, -2.40694),
            Vec3::new(1.003873, 1.464033, 2.4092),
        ],
        "french/F108_Panhard_EBR_105",
        1.20215,
    )
}

fn advance_scenery(
    scene: &mut Fixture,
    scenery: &mut Scenery,
    state: &mut StepState,
) -> (f32, f32) {
    state.break_approaching_scenery(
        &mut scene.physics.world,
        &mut scene.physics.scenery,
        &scene.chassis,
        scenery,
    );
    let support = tracks::drive(
        &mut scene.physics.world,
        &scene.physics.scenery,
        &mut scene.chassis,
        &scene.terrain,
        &mut scene.tank,
        &scene.physics.parameters,
    );
    state.capture_velocity(scene.body());
    scene.physics.world.step();
    let solved = (scene.body().linvel().length(), scene.body().angvel().y);
    state.contacts(
        &mut scene.physics.world,
        &mut scene.physics.scenery,
        &scene.chassis,
        scenery,
        6.0 * scene.physics.parameters.scenery_push_force_scale,
        true,
    );
    scene.sync_tank(support.grounded);
    solved
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Munich collision data"]
fn munich_replay_obstacles_ebr_does_not_accelerate_through_debris() {
    let resources = ResourceBundle::open(std::path::Path::new(
        &std::env::var_os("WOT_RESOURCE_DIR").unwrap(),
    ))
    .unwrap();
    let mut scenery = Scenery::new(Arc::new(
        Obstacles::load(&resources, "spaces/17_munchen", 17).unwrap(),
    ));
    let start = Vec3::new(-11.810112, 0.15559494, 6.5627184);
    let orientation = Vec3::new(-0.037369587, 0.032216094, -0.23899823);
    let parameters = BattleParameters::from_overrides(&BTreeMap::from([(
        "scenery_light_fragile_max_health".to_owned(),
        0.0,
    )]))
    .unwrap();
    let mut scene = munich_fixture(
        &resources,
        &scenery,
        start,
        orientation,
        ebr(&resources),
        parameters,
    );
    let body = &mut scene.physics.world.bodies[scene.chassis.body];
    body.set_linvel(Vector::new(-1.565, -0.636, 18.742), true);
    body.set_angvel(Vector::NEG_Y * 0.44, true);
    scene.tank.drive(1 | 8);
    let mut broken = 0;
    let mut post_solve_fractures = 0;
    let mut peak_yaw = 0.0_f32;
    let mut peak_speed_gain = 0.0_f32;
    let mut peak_yaw_change = 0.0_f32;
    for _ in 0..15 {
        let mut state = StepState::new(ParticipantId(1), &scene.tank, 6);
        for _ in 0..6 {
            let (solved_speed, solved_yaw) = advance_scenery(&mut scene, &mut scenery, &mut state);
            let body = scene.body();
            peak_speed_gain = peak_speed_gain.max(body.linvel().length() - solved_speed);
            peak_yaw = peak_yaw.max(body.angvel().y.abs());
            peak_yaw_change = peak_yaw_change.max((body.angvel().y - solved_yaw).abs());
        }
        broken += state.damage.broken.len();
        post_solve_fractures += state.motion.post_solve_fractures;
    }
    eprintln!(
        "EBR: {broken} fragments ({post_solve_fractures} after solve), peak yaw {peak_yaw:.2} rad/s, fracture speed gain {peak_speed_gain:.2} m/s"
    );
    assert!(post_solve_fractures > 0 && peak_yaw < 3.0 && peak_speed_gain < 0.1);
    assert!(peak_yaw_change < f32::EPSILON);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Munich collision data"]
fn munich_replay_obstacles_light_fragiles_keep_wheeled_and_tracked_vehicles_moving() {
    let resources = ResourceBundle::open(std::path::Path::new(
        &std::env::var_os("WOT_RESOURCE_DIR").unwrap(),
    ))
    .unwrap();
    let obstacles = Arc::new(Obstacles::load(&resources, "spaces/17_munchen", 17).unwrap());
    let start = Vec3::new(-44.44263, -0.09343416, -89.506325);
    let direction = Vec3::new(0.0, -0.004482824, 0.5797657);
    let forward = Vec3::new(direction.z.sin(), 0.0, direction.z.cos());
    for (name, profile) in [("EBR", ebr(&resources)), ("Carro", carro(&resources))] {
        let approach_speed = profile.forward_speed.min(14.7);
        let mut scenery = Scenery::new(obstacles.clone());
        let mut scene = munich_fixture(
            &resources,
            &scenery,
            start,
            direction,
            profile,
            BattleParameters::default(),
        );
        scene.physics.world.bodies[scene.chassis.body]
            .set_linvel(physics_vec(forward * approach_speed), true);
        scene.tank.drive(1);
        let mut light_fractures = 0;
        let mut minimum_speed = f32::INFINITY;
        let mut peak_yaw = 0.0_f32;
        for _ in 0..5 {
            let mut state = StepState::new(ParticipantId(1), &scene.tank, 6);
            for _ in 0..6 {
                advance_scenery(&mut scene, &mut scenery, &mut state);
                minimum_speed = minimum_speed.min(game_vec(scene.body().linvel()).dot(forward));
                peak_yaw = peak_yaw.max(scene.body().angvel().y.abs());
            }
            light_fractures += state.damage.light_fragile_fractures;
        }
        eprintln!(
            "{name}: {light_fractures} light fragments, minimum speed {minimum_speed:.2} m/s, peak yaw {peak_yaw:.2} rad/s"
        );
        assert!(light_fractures > 0 && minimum_speed > approach_speed - 0.3 && peak_yaw < 0.5);
    }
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
        scene.physics.scenery = scenery.physics_colliders(0).unwrap();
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
fn munich_replay_obstacles_carro_steers_and_reverses_off_rubble() {
    let resources = ResourceBundle::open(std::path::Path::new(
        &std::env::var_os("WOT_RESOURCE_DIR").unwrap(),
    ))
    .unwrap();
    let mut scenery = Scenery::new(Arc::new(
        Obstacles::load(&resources, "spaces/17_munchen", 17).unwrap(),
    ));
    let start = Vec3::new(-141.43387, 1.0274514, -144.1832);
    let mut scene = munich_fixture(
        &resources,
        &scenery,
        start,
        Vec3::new(0.54350126, 0.17549174, -2.7831197),
        carro(&resources),
        BattleParameters::default(),
    );
    scene.tank.drive(8);
    let first = scene.step();
    assert!(first.grounded && !first.planted && first.running_gear_contacts > 0);
    let mut broken = 0;
    for tick in 0..60 {
        if tick == 17 {
            scene.tank.drive(2);
        }
        let mut state = StepState::new(ParticipantId(1), &scene.tank, 6);
        for _ in 0..6 {
            advance_scenery(&mut scene, &mut scenery, &mut state);
        }
        broken += state.damage.broken.len();
    }
    let position = scene.tank.position;
    eprintln!("Carro rubble escape from {start:?} to {position:?}, {broken} breaks");
    assert!(position.xz().distance(start.xz()) > 5.0 && position.y < 0.0);
}
