use super::*;
use crate::domain::vehicle::Aim;
use std::{
    f32::consts::{FRAC_PI_2, PI},
    sync::Arc,
};
use wot_shared_kernel::{ArmorMesh, MountedArmor};

fn aim_at(aim: Aim) -> impl FnOnce(&mut Fixture) -> bool {
    move |scene| scene.tank.aim_at(aim)
}

fn turret_yaw(scene: &Fixture) -> f32 {
    scene.tank.turret_yaw()
}

fn traverse_for(steps: usize) -> impl FnOnce(&mut Fixture) {
    move |scene| {
        for _ in 0..steps {
            turret::advance_aim(
                &mut scene.physics.world,
                &scene.chassis,
                &mut scene.tank,
                &mut 0.0,
            );
        }
    }
}

fn fixture(position: Vec3, bounds: [Vec3; 2], vertices: Option<Vec<Vec3>>) -> Fixture {
    let mut profile = crate::infrastructure::projectile_tests::profile();
    profile.turret_pivot = Some(Vec3::Y * 2.0);
    profile.turret_bounds = Some(bounds);
    if let Some(points) = vertices {
        let sample = profile.armor[1].as_ref().unwrap().mesh.triangles[0];
        profile.armor[2] = Some(MountedArmor {
            offset: Vec3::ZERO,
            mesh: Arc::new(ArmorMesh {
                bounds,
                triangles: points
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|v| wot_shared_kernel::ArmorTriangle {
                        vertices: *v,
                        ..sample
                    })
                    .collect(),
                engine_compartment: None,
            }),
        });
    }
    let mut fixture = Fixture::with_profile(position, Some(profile));
    let old_mass = fixture.body().mass();
    let old_center = fixture.body().local_center_of_mass();
    let geometry = fixture
        .physics
        .turret_shapes
        .mounted(&fixture.tank)
        .unwrap();
    geometry.attach(
        &mut fixture.physics.world,
        &mut fixture.chassis,
        &fixture.tank,
        ParticipantId(1),
    );
    assert_eq!(fixture.body().mass(), old_mass);
    assert_eq!(fixture.body().local_center_of_mass(), old_center);
    fixture
}

#[test]
fn overturned_turret_supports_the_roof_while_both_tracks_and_hull_are_clear() {
    let a = Vec3::new(-1.0, 0.0, -1.1);
    let b = Vec3::new(1.0, 0.0, -1.1);
    let c = Vec3::new(-1.0, 0.0, 1.1);
    let d = Vec3::new(1.0, 0.0, 1.1);
    let roof = |p: Vec3| p * 0.8 + Vec3::Y;
    let bounds = [a, d + Vec3::Y];
    let mut scene = fixture(
        Vec3::Y * 4.0,
        bounds,
        Some(vec![
            a,
            b,
            c,
            b,
            c,
            d,
            roof(a),
            roof(b),
            roof(c),
            roof(b),
            roof(c),
            roof(d),
        ]),
    );
    let turret = scene.chassis.turret.as_ref().unwrap().collider;
    assert!(
        scene.physics.world.colliders[turret]
            .shape()
            .as_convex_polyhedron()
            .is_some()
    );
    scene.physics.world.bodies[scene.chassis.body]
        .set_rotation(Rotation::from_rotation_z(PI), true);
    let mut driver = test_driver(scene);
    driver.attempts_to(check_ground_contact(240, false));
    let scene = driver.ability_mut();
    let world = &scene.physics.world;
    let roof = world.colliders[turret].compute_aabb().mins.y;
    let hull = world.colliders[scene.chassis.collider]
        .compute_aabb()
        .mins
        .y;
    assert!(roof.abs() < 0.08 && hull > 0.9, "roof {roof}, hull {hull}");
    assert!(can_settle_overturned(
        world,
        &scene.chassis,
        &scene.tank.parameters,
        false,
    ));
    let mut state = StepState::new(ParticipantId(1), &scene.tank, 1);
    state.contacts(
        &mut scene.physics.world,
        &mut scene.physics.scenery,
        &scene.chassis,
        &mut Scenery::default(),
        1.0,
        false,
    );
    assert!(state.motion.turret_contact);
}

#[test]
fn turret_traverses_about_its_mount_and_stops_at_an_obstacle_above_the_hull() {
    let mut scene = fixture(
        Vec3::ZERO,
        [Vec3::new(-0.35, 0.0, -0.4), Vec3::new(0.35, 1.0, 2.4)],
        None,
    );
    let turret = scene.chassis.turret.as_ref().unwrap().collider;
    let wall =
        scene.physics.world.colliders.insert(
            ColliderBuilder::cuboid(0.1, 0.25, 2.5).translation(Vector::new(1.3, 2.5, 0.0)),
        );
    scene.physics.world.detect_collisions(&(), &());
    let mut driver = test_driver(scene);
    assert!(driver.attempts_to(aim_at(Aim::HullAngles {
        yaw: FRAC_PI_2,
        pitch: 0.0
    })));
    driver.attempts_to(traverse_for(150));
    let blocked = driver.asks(turret_yaw);
    assert!((0.2..0.5).contains(&blocked), "blocked at {blocked}");
    let pose = driver.ability().physics.world.colliders[turret]
        .position_wrt_parent()
        .unwrap();
    assert!(
        (pose.translation.x - blocked.sin()).abs() < 1e-4,
        "{pose:?}"
    );
    let scene = driver.ability_mut();
    scene.physics.world.remove_collider(wall);
    scene.physics.world.detect_collisions(&(), &());
    driver.attempts_to(traverse_for(150));
    assert!((driver.asks(turret_yaw) - FRAC_PI_2).abs() < 1e-5);
}

#[test]
fn recovery_checks_the_turret_under_a_low_overhang() {
    let mut scene = fixture(Vec3::Y * 4.0, [Vec3::new(-1.0, 0.0, -1.0), Vec3::ONE], None);
    scene.physics.world.bodies[scene.chassis.body]
        .set_rotation(Rotation::from_rotation_z(PI), true);
    scene.physics.world.detect_collisions(&(), &());
    let mut driver = test_driver(scene);
    assert!(driver.asks(recovery_pose(1.0)).is_some());
    driver
        .ability_mut()
        .physics
        .world
        .colliders
        .insert(ColliderBuilder::cuboid(0.2, 0.1, 0.4).translation(Vector::new(0.7, 2.7, 0.0)));
    driver
        .ability_mut()
        .physics
        .world
        .detect_collisions(&(), &());
    assert!(driver.asks(recovery_pose(1.0)).is_none());
}

#[test]
fn contact_on_both_vehicle_parts_counts_the_other_participant_once() {
    let mut scene = fixture(Vec3::ZERO, [Vec3::new(-1.0, 0.0, -1.0), Vec3::ONE], None);
    let world = &mut scene.physics.world;
    let (body, _) = world.insert(
        RigidBodyBuilder::fixed().translation(Vector::X * 1.4),
        ColliderBuilder::cuboid(0.6, 0.6, 0.6)
            .translation(Vector::Y)
            .user_data(3),
    );
    world.colliders.insert_with_parent(
        ColliderBuilder::cuboid(0.6, 0.5, 0.6)
            .translation(Vector::Y * 2.5)
            .user_data(3),
        body,
        &mut world.bodies,
    );
    let mut driver = test_driver(scene);
    driver.attempts_to(|scene| scene.physics.world.step());
    let scene = driver.ability_mut();
    let mut state = StepState::new(ParticipantId(1), &scene.tank, 1);
    state.contacts(
        &mut scene.physics.world,
        &mut scene.physics.scenery,
        &scene.chassis,
        &mut Scenery::default(),
        1.0,
        false,
    );
    assert!(state.motion.turret_contact);
    assert_eq!(state.motion.contact_peers, vec![ParticipantId(2)]);
}

#[test]
fn traverse_cannot_pass_an_obstacle_between_two_clear_angles() {
    let mut scene = fixture(
        Vec3::ZERO,
        [Vec3::new(-0.15, 0.0, 0.0), Vec3::new(0.15, 1.0, 2.4)],
        None,
    );
    scene.tank.performance.as_mut().unwrap().gun.turret_traverse = FRAC_PI_2 / STEP_SECONDS;
    scene
        .physics
        .world
        .colliders
        .insert(ColliderBuilder::cuboid(0.05, 0.2, 0.05).translation(Vector::new(1.5, 2.5, 1.5)));
    scene.physics.world.detect_collisions(&(), &());
    let mut driver = test_driver(scene);
    driver.attempts_to(aim_at(Aim::HullAngles {
        yaw: FRAC_PI_2,
        pitch: 0.0,
    }));
    driver.attempts_to(traverse_for(1));
    assert!(
        (0.4..std::f32::consts::FRAC_PI_4).contains(&driver.asks(turret_yaw)),
        "traversed to {}",
        driver.asks(turret_yaw)
    );
    driver.attempts_to(aim_at(Aim::HullAngles {
        yaw: -FRAC_PI_2,
        pitch: 0.0,
    }));
    driver.attempts_to(traverse_for(3));
    assert!((driver.asks(turret_yaw) + FRAC_PI_2).abs() < 1e-5);
}

#[test]
fn two_turrets_approaching_the_same_gap_in_one_substep_see_each_others_traverse() {
    let mut scene = fixture(
        Vec3::new(-2.0, 0.0, 0.0),
        [Vec3::new(-0.15, 0.0, 0.0), Vec3::new(0.15, 1.0, 2.4)],
        None,
    );
    scene.tank.performance.as_mut().unwrap().gun.turret_traverse = FRAC_PI_2 / STEP_SECONDS;
    let mut other = Tank::new(
        scene.tank.parameters,
        Vec3::new(1.8, 0.0, -1.7),
        Vec3::ZERO,
        100,
        Vec::new(),
        scene.tank.performance.clone(),
    );
    let mut chassis = Chassis::insert(
        &mut scene.physics.world,
        &mut scene.physics.collision_shapes,
        scene.physics.ground_frame,
        ParticipantId(2),
        &other,
        Vec3::ZERO,
    );
    let geometry = scene.physics.turret_shapes.mounted(&other).unwrap();
    geometry.attach(
        &mut scene.physics.world,
        &mut chassis,
        &other,
        ParticipantId(2),
    );
    scene.physics.world.detect_collisions(&(), &());
    let mut driver = test_driver(scene);
    driver.attempts_to(aim_at(Aim::HullAngles {
        yaw: FRAC_PI_2,
        pitch: 0.0,
    }));
    other.aim_at(Aim::HullAngles {
        yaw: -std::f32::consts::FRAC_PI_4,
        pitch: 0.0,
    });
    let scene = driver.ability_mut();
    let mut earlier_travel = 0.0;
    turret::advance_aim(
        &mut scene.physics.world,
        &scene.chassis,
        &mut scene.tank,
        &mut earlier_travel,
    );
    turret::advance_aim(
        &mut scene.physics.world,
        &chassis,
        &mut other,
        &mut earlier_travel,
    );
    assert!((driver.asks(turret_yaw) - FRAC_PI_2).abs() < 1e-5);
    assert!(
        other.turret_yaw() > -std::f32::consts::FRAC_PI_4 + 0.01,
        "second yaw {}",
        other.turret_yaw()
    );
}

#[test]
fn model_bounds_supply_the_roof_when_projectile_triangles_omit_it() {
    let bounds = [Vec3::ZERO, Vec3::ONE];
    let scene = fixture(
        Vec3::ZERO,
        bounds,
        Some(vec![
            Vec3::ZERO,
            Vec3::X,
            Vec3::Z,
            Vec3::ZERO,
            Vec3::Z,
            Vec3::Y * 0.6,
        ]),
    );
    let driver = test_driver(scene);
    let collider = driver.asks(|scene| {
        let handle = scene.chassis.turret.as_ref().unwrap().collider;
        &scene.physics.world.colliders[handle]
    });
    assert!(collider.shape().as_cuboid().is_some());
    assert!((collider.compute_aabb().maxs.y - 3.0).abs() < 1e-5);
}

#[test]
fn fast_traverse_finds_placed_scenery_triangles_and_raised_terrain_cells() {
    let wall = ColliderBuilder::trimesh(
        vec![
            Vector::new(-3.0, -0.3, 0.0),
            Vector::new(3.0, -0.3, 0.0),
            Vector::new(3.0, 0.3, 0.0),
            Vector::new(-3.0, 0.3, 0.0),
        ],
        vec![[0, 1, 2], [2, 3, 0]],
    )
    .unwrap()
    .rotation(Vector::Y * FRAC_PI_2)
    .translation(Vector::new(1.2, 2.5, 0.0));
    let deck = ColliderBuilder::heightfield(
        rapier3d::prelude::Array2::from_fn(2, 2, |_, _| 0.0),
        Vector::new(0.5, 1.0, 6.0),
    )
    .translation(Vector::new(1.45, 2.5, 0.0));

    for obstacle in [wall, deck] {
        let mut scene = fixture(
            Vec3::ZERO,
            [Vec3::new(-0.35, 0.0, -0.4), Vec3::new(0.35, 1.0, 2.4)],
            None,
        );
        scene.tank.performance.as_mut().unwrap().gun.turret_traverse = FRAC_PI_2 / STEP_SECONDS;
        scene.physics.world.colliders.insert(obstacle);
        scene.physics.world.detect_collisions(&(), &());
        let mut driver = test_driver(scene);
        driver.attempts_to(aim_at(Aim::HullAngles {
            yaw: FRAC_PI_2,
            pitch: 0.0,
        }));
        driver.attempts_to(traverse_for(1));
        let yaw = driver.asks(turret_yaw);
        assert!((0.2..0.5).contains(&yaw), "blocked at {yaw}");
    }
}

#[test]
fn a_turret_touching_ground_can_traverse_away_from_the_contact() {
    let mut scene = fixture(
        Vec3::new(0.0, 0.35, 0.0),
        [Vec3::new(-0.35, 0.0, 0.4), Vec3::new(0.35, 1.0, 2.4)],
        None,
    );
    scene.physics.world.bodies[scene.chassis.body]
        .set_rotation(Rotation::from_rotation_z(-FRAC_PI_2), true);
    scene.physics.world.detect_collisions(&(), &());
    scene.tank.performance.as_mut().unwrap().gun.turret_traverse = FRAC_PI_2 / STEP_SECONDS;
    let mut driver = test_driver(scene);
    driver.attempts_to(aim_at(Aim::HullAngles {
        yaw: -FRAC_PI_2,
        pitch: 0.0,
    }));
    driver.attempts_to(traverse_for(1));
    assert!((driver.asks(turret_yaw) + FRAC_PI_2).abs() < 1e-5);
}
