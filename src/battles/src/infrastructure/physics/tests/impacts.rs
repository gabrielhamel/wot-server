use super::*;

fn battle_contacts(step: u32) -> impl FnOnce(&mut Vehicles) -> Vec<VehicleImpact> {
    move |vehicles| vehicles.step(step, true)
}

fn countdown_contacts(step: u32) -> impl FnOnce(&mut Vehicles) -> Vec<VehicleImpact> {
    move |vehicles| vehicles.step(step, false)
}

fn set_speeds(speeds: [f32; 2]) -> impl FnOnce(&mut Vehicles) {
    move |vehicles| vehicles.approach(speeds)
}

struct Vehicles {
    physics: ArenaPhysics,
    states: [StepState; 2],
    handles: [RigidBodyHandle; 2],
}

impl Vehicles {
    fn new() -> Self {
        let Fixture {
            mut physics,
            chassis,
            tank,
            ..
        } = Fixture::new(Vec3::Y * 5.0);
        physics.world.gravity = Vector::ZERO;
        let peer = ParticipantId::bot(22);
        let mut other_tank = Tank::new(
            tank.parameters,
            Vec3::new(0.0, 5.0, 7.0),
            Vec3::ZERO,
            100,
            Vec::new(),
            None,
        );
        other_tank.yaw = std::f32::consts::PI;
        let other = Chassis::insert(
            &mut physics.world,
            &mut physics.collision_shapes,
            physics.ground_frame,
            peer,
            &other_tank,
            Vec3::Z * other_tank.yaw,
        );
        let states = [
            StepState::new(ParticipantId(1), &tank, 1),
            StepState::new(peer, &other_tank, 1),
        ];
        let handles = [chassis.body, other.body];
        physics.chassis.insert(1, chassis);
        physics.chassis.insert(peer.0, other);
        Self {
            physics,
            states,
            handles,
        }
    }

    fn step(&mut self, substep: u32, battle_active: bool) -> Vec<VehicleImpact> {
        for (state, body) in self.states.iter_mut().zip(self.handles) {
            state.capture_velocity(&self.physics.world.bodies[body]);
        }
        self.physics.world.step();
        self.physics
            .record_vehicle_impacts(&mut self.states, substep, battle_active);
        assert!(self.states[1].motion.impacts.is_empty());
        std::mem::take(&mut self.states[0].motion.impacts)
    }

    fn approach(&mut self, speeds: [f32; 2]) {
        for (handle, speed) in self.handles.into_iter().zip(speeds) {
            self.physics.world.bodies[handle].set_linvel(Vector::Z * speed, true);
        }
    }
}

#[test]
fn approaching_vehicles_report_one_local_contact_for_both_then_rearm_after_separation() {
    let mut referee = Actor::named("Collision referee").who_can(Vehicles::new());
    referee.attempts_to(set_speeds([8.0, -4.0]));
    let impacts: Vec<_> = (0..30)
        .flat_map(|step| referee.attempts_to(battle_contacts(step)))
        .collect();
    let [impact] = impacts.as_slice() else {
        panic!("expected one impact, got {impacts:?}");
    };
    assert_eq!(
        impact.participants,
        [ParticipantId(1), ParticipantId::bot(22)]
    );
    assert!(impact.substep > 0);
    assert!((impact.closing_speed_mps - 12.0).abs() < 0.05);
    assert!((impact.approach_mps[0] - 8.0).abs() < 0.05);
    assert!((impact.approach_mps[1] - 4.0).abs() < 0.05);
    assert_eq!(impact.turret_contacts, [false; 2]);
    for normal in impact.local_normals {
        assert!(normal.distance(Vec3::Z) < 1e-4, "{normal:?}");
    }
    for point in impact.local_points {
        assert!(
            (point.z - 2.5).abs() < 1e-3 && point.x.abs() < 1e-3,
            "{point:?}"
        );
    }
    assert!((3.6..4.1).contains(&impact.world_point.z), "{impact:?}");
    referee.attempts_to(set_speeds([-4.0, 4.0]));
    for step in 0..30 {
        assert!(referee.attempts_to(battle_contacts(step)).is_empty());
    }
    referee.attempts_to(set_speeds([8.0, -4.0]));
    assert_eq!(
        (0..50)
            .flat_map(|step| referee.attempts_to(battle_contacts(step)))
            .count(),
        1
    );
}

#[test]
fn held_contact_from_the_countdown_stays_harmless_when_both_vehicles_push() {
    let mut referee = Actor::named("Collision referee").who_can(Vehicles::new());
    referee.attempts_to(set_speeds([8.0, -8.0]));
    for step in 0..30 {
        assert!(referee.attempts_to(countdown_contacts(step)).is_empty());
    }
    assert_eq!(
        referee.asks(|vehicles| vehicles.physics.touching_vehicles.len()),
        1
    );
    for step in 0..30 {
        referee.attempts_to(set_speeds([4.0, -4.0]));
        assert!(referee.attempts_to(battle_contacts(step)).is_empty());
    }
}

#[test]
fn a_mounted_turret_can_make_first_contact_and_reports_its_traverse_angle() {
    let mut vehicles = Vehicles::new();
    let mut profile = crate::infrastructure::projectile_tests::profile();
    profile.turret_pivot = Some(Vec3::Y * 0.8);
    profile.turret_bounds = Some([Vec3::new(-0.3, 0.0, -4.0), Vec3::new(0.3, 0.5, 4.0)]);
    let tank = Tank::new(
        BattleParameters::default(),
        Vec3::Y * 5.0,
        Vec3::ZERO,
        100,
        Vec::new(),
        Some(profile),
    );
    let geometry = vehicles.physics.turret_shapes.mounted(&tank).unwrap();
    let chassis = vehicles.physics.chassis.get_mut(&1).unwrap();
    geometry.attach(
        &mut vehicles.physics.world,
        chassis,
        &tank,
        ParticipantId(1),
    );
    let collider = &mut vehicles.physics.world.colliders[chassis.turret.as_ref().unwrap().collider];
    let mut pose = *collider.position_wrt_parent().unwrap();
    pose.rotation = Rotation::from_rotation_y(0.15);
    collider.set_position_wrt_parent(pose);
    let mut referee = Actor::named("Collision referee").who_can(vehicles);
    referee.attempts_to(set_speeds([12.0, 5.0]));
    let impact = (0..30)
        .flat_map(|step| referee.attempts_to(battle_contacts(step)))
        .next()
        .unwrap();
    assert_eq!(impact.turret_contacts, [true, false]);
    assert!((impact.turret_yaw[0] - 0.15).abs() < 1e-4);
    assert!(impact.local_points[0].z > 3.8);
    assert!((impact.closing_speed_mps - 7.0).abs() < 0.05);
    assert!((impact.approach_mps[1] + 5.0).abs() < 0.05);
}

#[test]
fn resting_on_another_vehicle_accumulates_only_vertical_support_until_separation() {
    let mut vehicles = Vehicles::new();
    let [bottom, top] = vehicles.handles;
    vehicles.physics.world.gravity = Vector::NEG_Y * 9.81;
    vehicles.physics.world.bodies[bottom].set_translation(Vector::ZERO, true);
    vehicles.physics.world.bodies[top].set_translation(Vector::Y * 2.2, true);
    let mut samples = Vec::new();
    let mut referee = Actor::named("Collision referee").who_can(vehicles);
    for step in 0..360 {
        for impact in referee.attempts_to(battle_contacts(step)) {
            if let Some(impulse) = impact.pressure_impulse_kns {
                samples.push((step, impulse));
            }
        }
    }
    let vehicles = referee.ability_mut();
    let top_chassis = vehicles
        .physics
        .chassis
        .get_mut(&ParticipantId::bot(22).0)
        .unwrap();
    top_chassis.airborne_steps = 100;
    vehicles.states[1].record_landing(
        &vehicles.physics.world,
        top_chassis,
        &vehicles.physics.parameters,
        true,
    );
    assert_eq!(top_chassis.airborne_steps, 0);
    assert!(!vehicles.states[1].motion.airborne && vehicles.states[1].motion.landing.is_none());
    let resting: Vec<_> = samples.iter().filter(|(step, _)| *step >= 240).collect();
    assert_eq!(resting.len(), 20, "{samples:?}");
    let expected = vehicles.physics.world.bodies[top].mass() * 9.81 * 0.1 / 1000.0;
    for (step, impulse) in resting {
        assert!(
            (impulse - expected).abs() < expected * 0.02,
            "step {step}: {impulse} vs {expected}"
        );
    }
    vehicles.physics.world.bodies[top].set_translation(Vector::X * 20.0 + Vector::Y * 8.0, true);
    for step in 360..400 {
        assert!(referee.attempts_to(battle_contacts(step)).is_empty());
    }
}

#[test]
fn vehicles_in_free_fall_do_not_crush_one_another() {
    let mut vehicles = Vehicles::new();
    let [bottom, top] = vehicles.handles;
    let shape = vehicles.physics.world.colliders[vehicles.physics.chassis[&1].collider]
        .shape()
        .compute_local_aabb();
    let height = shape.half_extents().y * 2.0;
    vehicles.physics.world.bodies[bottom].set_translation(Vector::Y * 50.0, true);
    vehicles.physics.world.bodies[top].set_translation(Vector::Y * (50.0 + height), true);
    vehicles.physics.world.gravity = Vector::NEG_Y * 9.81;
    let mut referee = Actor::named("Collision referee").who_can(vehicles);
    for step in 0..60 {
        let parameters = referee.asks(|vehicles| vehicles.physics.parameters);
        for impact in referee.attempts_to(battle_contacts(step)) {
            if let Some(impulse) = impact.pressure_impulse_kns {
                assert_eq!(
                    crate::domain::ramming::pressure(impulse, Default::default(), &parameters).hp,
                    [0; 2],
                    "step {step} {impulse} kN·s"
                );
            }
        }
    }
}

#[test]
fn ramming_a_compound_hull_uses_the_mounted_contact_face() {
    let mut vehicles = Vehicles::new();
    let part = vehicles.physics.chassis[&1].collider;
    vehicles.physics.world.colliders[part].set_shape(SharedShape::compound(vec![(
        Pose::from_translation(Vector::new(0.7, 0.0, 3.0)),
        SharedShape::cuboid(0.3, 0.3, 0.6),
    )]));
    let mut referee = Actor::named("Collision referee").who_can(vehicles);
    referee.attempts_to(set_speeds([8.0, 0.0]));
    let impact = (0..35)
        .flat_map(|step| referee.attempts_to(battle_contacts(step)))
        .next()
        .unwrap();
    let point = impact.local_points[0];
    assert!(
        (point.z - 3.6).abs() < 0.01 && (point.x - 0.7).abs() < 0.01,
        "{point:?}"
    );
}
