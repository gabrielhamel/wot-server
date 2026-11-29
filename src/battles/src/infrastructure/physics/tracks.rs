use super::*;
use crate::domain::{movement::GroundContact, parameters::MAX_GRAVITY};
use glam::DVec2;
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::prelude::{
    GenericJoint, ImpulseJointHandle, ImpulseJointSet, JointAxesMask, JointAxis,
};
use std::f32::consts::TAU;

mod climbing;
mod perimeter;

const CONTACTS_PER_TRACK: usize = 3;
pub(super) const SUPPORT_POINTS: usize = 2 * CONTACTS_PER_TRACK;

#[derive(Default)]
pub(super) struct Support {
    pub climbing: bool,
    pub brake_drift: bool,
    pub wheel_lateral_grip: bool,
    pub tracks: u8,
    pub planted: bool,
    pub grounded: bool,
    pub running_gear_contacts: u8,
    pub landing_point: Option<Vec3>,
    pub scenery: bool,
    pub rejected_impulse: bool,
}

#[derive(Clone, Copy)]
struct Contact {
    collider: ColliderHandle,
    terrain_normal: Vector,
    position: Vector,
    distance: f32,
    on_scenery: bool,
    side: f32,
    longitudinal: f32,
    from_perimeter: bool,
}

pub(super) fn add_support_joint(
    world: &mut PhysicsWorld,
    ground_frame: RigidBodyHandle,
    body: RigidBodyHandle,
    travel: f32,
    half_width: f32,
    half_length: f32,
) -> ImpulseJointHandle {
    let mut joint = GenericJoint::new(JointAxesMask::empty());
    // Each tilt axis can use half the suspension travel at its furthest station.
    let pitch = (travel * 0.5).atan2(half_length);
    let roll = (travel * 0.5).atan2(half_width);
    joint.set_limits(JointAxis::LinY, [-f32::MAX, 0.0]);
    if let Some(body) = world.bodies.get(body) {
        joint.set_local_anchor2(body.local_center_of_mass());
    }
    joint.set_limits(JointAxis::AngX, [-pitch, pitch]);
    joint.set_limits(JointAxis::AngZ, [-roll, roll]);
    joint.set_enabled(false);
    world.insert_impulse_joint(ground_frame, body, joint)
}

fn support_frame(
    contacts: &[Option<Contact>; SUPPORT_POINTS],
    body: &RigidBody,
    half_width: f32,
) -> Option<Pose> {
    let track_ends = |stations: &[Option<Contact>]| {
        let mut supported = stations.iter().flatten();
        let rear = supported.next()?;
        Some((*rear, *supported.next_back().unwrap_or(rear)))
    };
    let (left, right) = contacts.split_at(CONTACTS_PER_TRACK);
    let (left_rear, left_front) = track_ends(left)?;
    let (right_rear, right_front) = track_ends(right)?;
    // Each track contributes a line segment. Their convex hull contains the
    // mass centre exactly when it is between the interpolated rear and front edges.
    let local_center = body.local_center_of_mass();
    let right_share = 0.5 + 0.5 * local_center.x / half_width;
    let rear =
        left_rear.longitudinal + (right_rear.longitudinal - left_rear.longitudinal) * right_share;
    let front = left_front.longitudinal
        + (right_front.longitudinal - left_front.longitudinal) * right_share;
    if !(0.0..=1.0).contains(&right_share) || !(rear..=front).contains(&local_center.z) {
        return None;
    }
    let left_mid = (left_rear.position + left_front.position) * 0.5;
    let right_mid = (right_rear.position + right_front.position) * 0.5;
    let along =
        (left_front.position - left_rear.position) + (right_front.position - right_rear.position);
    let normal = along.cross(right_mid - left_mid).try_normalize()?;
    let rotation = *body.rotation();
    let up = rotation * Vector::Y;
    if normal.y <= 0.0 || normal.dot(up) <= 0.0 {
        return None;
    }
    // A compressed suspension may rebound up to ride height.
    let center = body.center_of_mass();
    let ride_height = (rotation * local_center).dot(normal);
    let height = (center - left_mid).dot(normal);
    let rebound = (ride_height - height).max(0.0);
    let ceiling = center + normal * rebound;
    Some(Pose::from_parts(
        ceiling,
        Rotation::from_rotation_arc(up, normal) * rotation,
    ))
}

fn set_support_frame(
    joints: &mut ImpulseJointSet,
    handle: ImpulseJointHandle,
    frame: Option<Pose>,
) {
    if let Some(joint) = joints.get(handle)
        && (joint.data.is_enabled() != frame.is_some()
            || frame.is_some_and(|pose| pose != joint.data.local_frame1))
        && let Some(joint) = joints.get_mut(handle, false)
    {
        joint.data.set_enabled(frame.is_some());
        if let Some(pose) = frame {
            joint.data.set_local_frame1(pose);
        }
    }
}

fn approaching_solid_contact(world: &PhysicsWorld, chassis: &Chassis, body: &RigidBody) -> bool {
    let Some(hull) = world.colliders.get(chassis.collider) else {
        return false;
    };
    let Some(hull_pose) = hull.position_wrt_parent() else {
        return false;
    };
    let mut bounds = hull.shape().compute_local_aabb().transform_by(hull_pose);
    if let Some(turret) = chassis.turret.as_ref()
        && let Some(collider) = world.colliders.get(turret.collider)
        && let Some(pose) = collider.position_wrt_parent()
    {
        bounds = bounds.merged(&turret.bounds.transform_by(pose));
    }
    let displacement = body.rotation().inverse() * body.linvel() * STEP_SECONDS;
    let angular_travel = (body.angvel().length() * STEP_SECONDS).min(2.0) * chassis.query_radius;
    let skin = Vector::splat(hull.contact_skin() + angular_travel);
    let sweep = Cuboid::new(bounds.half_extents() + displacement.abs() * 0.5 + skin);
    let center = bounds.center() + displacement * 0.5;
    let pose = *body.position() * Pose::from_translation(center);
    world
        .intersect_shape(
            pose,
            &sweep,
            QueryFilter::default().exclude_rigid_body(chassis.body),
        )
        .next()
        .is_some()
}

fn support_surface(_: ColliderHandle, collider: &rapier3d::prelude::Collider) -> bool {
    collider.is_enabled() && collider.parent().is_none() && !collider.is_sensor()
}

fn supported_tracks(surfaces: &[Option<ColliderHandle>; SUPPORT_POINTS]) -> u8 {
    surfaces
        .as_chunks::<CONTACTS_PER_TRACK>()
        .0
        .iter()
        .filter(|track| track.iter().any(Option::is_some))
        .count() as u8
}

pub(super) fn drive(
    world: &mut PhysicsWorld,
    scenery: &SceneryColliders,
    chassis: &mut Chassis,
    terrain: &Terrain,
    tank: &mut Tank,
    parameters: &BattleParameters,
) -> Support {
    let mut supported = Support::default();
    let Some(body) = world.bodies.get(chassis.body) else {
        return supported;
    };
    if !body.is_dynamic() || !body.is_enabled() {
        set_support_frame(&mut world.impulse_joints, chassis.support_joint, None);
        return supported;
    }
    let planted_frame = world
        .impulse_joints
        .get(chassis.support_joint)
        .filter(|joint| joint.data.is_enabled())
        .map(|joint| joint.data.local_frame1);
    let was_planted = planted_frame.is_some();
    let support_lost = body.is_sleeping()
        && chassis.supported_by.iter().flatten().any(|&handle| {
            !world
                .colliders
                .get(handle)
                .is_some_and(|collider| collider.is_enabled())
        });
    if body.is_sleeping() && !tank.is_driving() && !support_lost {
        if let Some(frame) = planted_frame {
            // Sleeping springs have no rebound velocity. A peer can strike the
            // parked body before its next drive step.
            let resting = Pose::from_parts(body.center_of_mass(), frame.rotation);
            set_support_frame(
                &mut world.impulse_joints,
                chassis.support_joint,
                Some(resting),
            );
        }
        supported.tracks = supported_tracks(&chassis.supported_by);
        supported.grounded = supported.tracks > 0;
        supported.planted = was_planted;
        supported.scenery = chassis
            .supported_by
            .iter()
            .flatten()
            .any(|&h| scenery.contains(h));
        return supported;
    }
    let direction = game_direction(body);
    let rotation = *body.rotation();
    let up = rotation * Vector::Y;
    if up.y <= 0.0 {
        chassis.supported_by.fill(None);
        set_support_frame(&mut world.impulse_joints, chassis.support_joint, None);
        return supported;
    }
    let travel = chassis.suspension_travel;
    let frequency = f64::from(TAU) * f64::from(parameters.suspension_frequency_hz);
    let stiffness = frequency * frequency;
    let damping = 2.0 * frequency * f64::from(parameters.suspension_damping_ratio);
    let gravity_load = parameters.gravity_mps2.max(0.0);
    let reach = travel
        + (f64::from(gravity_load) / stiffness.max(f64::MIN_POSITIVE)).min(f64::from(travel))
            as f32;
    let probe_reach = if was_planted { travel * 2.0 } else { reach };
    let filter = QueryFilter::default().predicate(&support_surface);
    let mut contacts = [None; SUPPORT_POINTS];
    for (side, stations) in [-1.0, 1.0]
        .into_iter()
        .zip(contacts.as_chunks_mut::<CONTACTS_PER_TRACK>().0)
    {
        for (slot, base) in stations
            .iter_mut()
            .zip(chassis.running_gear.suspension_bases(side))
        {
            let Some(base) = base else { continue };
            let origin = body.position().transform_point(*base + Vector::Y * travel);
            let ray = Ray::new(origin, -up);
            if let Some((collider, hit)) =
                world.cast_ray_and_get_normal(&ray, probe_reach, false, filter)
                && hit.normal.y > 0.0
                && hit.normal.dot(up) > 0.0
            {
                let on_scenery = scenery.contains(collider);
                *slot = Some(Contact {
                    collider,
                    terrain_normal: hit.normal,
                    position: ray.point_at(hit.time_of_impact),
                    distance: hit.time_of_impact,
                    on_scenery,
                    side,
                    longitudinal: base.z,
                    from_perimeter: false,
                });
            }
        }
    }
    let suspension_probes = contacts;
    perimeter::fill_contacts(world, scenery, chassis, body, &mut contacts, reach);
    supported.grounded = contacts
        .iter()
        .flatten()
        .any(|c| c.from_perimeter || c.distance <= reach);
    if !supported.grounded {
        chassis.supported_by.fill(None);
        set_support_frame(&mut world.impulse_joints, chassis.support_joint, None);
        if body.is_sleeping()
            && let Some(body) = world.bodies.get_mut(chassis.body)
        {
            body.wake_up(true);
        }
        return supported;
    }
    supported.climbing = climbing::engage(
        world,
        scenery,
        chassis,
        body,
        tank.powered_travel_direction(),
        parameters.track_step_height_scale,
        &mut contacts,
    );
    // Extended probes and obstacle lips define the planted plane. A track shoulder can
    // carry the load at another point in the same station without shifting that plane.
    let suspension = std::array::from_fn(|index| {
        contacts[index]
            .filter(|c| !c.from_perimeter)
            .or(suspension_probes[index])
    });
    let frame = support_frame(&suspension, body, chassis.track_half_width);
    supported.running_gear_contacts = contacts
        .iter()
        .flatten()
        .filter(|c| c.from_perimeter)
        .count() as u8;
    supported.scenery = contacts.iter().flatten().any(|c| c.on_scenery);
    if chassis.airborne_steps > 0 {
        supported.landing_point = contacts
            .iter()
            .flatten()
            .min_by(|a, b| a.distance.total_cmp(&b.distance))
            .map(|contact| game_vec(body.position().inverse_transform_point(contact.position)));
    }
    chassis.supported_by = contacts.map(|c| c.map(|contact| contact.collider));
    supported.tracks = supported_tracks(&chassis.supported_by);
    let approaching_contact = frame.is_some() && approaching_solid_contact(world, chassis, body);
    supported.planted = frame.is_some();
    let forward = rotation * Vector::Z;
    let linear = body.linvel();
    let angular = body.angvel();
    let center = body.center_of_mass();
    let mass = body.mass();
    let ground = if contacts.iter().flatten().all(|c| c.on_scenery) {
        GroundContact {
            surfaces: [4, 0, 0],
            pitch: direction.y,
        }
    } else {
        terrain.ground_contact(
            game_vec(body.translation()).xz(),
            direction.z,
            chassis.track_half_width,
            direction.y,
        )
    };
    let driven = tank.drive_demand(STEP_SECONDS, ground, linear.dot(forward), angular.dot(up));
    let wheel_steering = tank
        .performance
        .as_ref()
        .is_some_and(|profile| !profile.mobility.turns_in_place);
    let grip = ground.average([
        parameters.hard_surface_grip,
        parameters.medium_surface_grip,
        parameters.soft_surface_grip,
    ]);
    let mass_per_point = mass / SUPPORT_POINTS as f32;
    let Some(body) = world.bodies.get_mut(chassis.body) else {
        return supported;
    };
    if body.is_sleeping() {
        if !support_lost
            && driven.longitudinal_acceleration.abs() + driven.yaw_acceleration.abs() == 0.0
        {
            set_support_frame(&mut world.impulse_joints, chassis.support_joint, frame);
            return supported;
        }
        body.wake_up(true);
    }
    let loads = contacts.map(|contact| {
        contact.map(|contact| {
            let normal = contact.terrain_normal;
            let velocity = linear + angular.cross(contact.position - center);
            let spring = f64::from(gravity_load * normal.y)
                + stiffness * f64::from(travel - contact.distance);
            let load = spring - damping * f64::from(velocity.dot(normal));
            (contact, load.clamp(0.0, f64::from(MAX_GRAVITY)) as f32)
        })
    });
    let average_load =
        loads.iter().flatten().map(|(_, load)| load).sum::<f32>() / SUPPORT_POINTS as f32;
    let drive_reference_load = average_load.max(parameters.gravity_mps2).max(f32::EPSILON);
    supported.brake_drift = driven.brake_drift
        && parameters.brake_drift_grip_scale < 1.0
        && grip > 0.0
        && average_load > 0.0;
    let lateral_scale = if supported.brake_drift {
        parameters.brake_drift_grip_scale
    } else {
        1.0
    };
    let lateral_response = if driven.track_locked {
        f64::from(parameters.track_lock_heading_response)
    } else {
        f64::from(parameters.lateral_grip_response_seconds).recip()
    };
    if let Some(frame) = frame
        && !wheel_steering
        && average_load > 0.0
        && grip > 0.0
    {
        let normal = frame.rotation * Vector::Y;
        let tangent = frame.rotation * Vector::Z;
        let heading_change =
            (angular.dot(normal) + driven.yaw_acceleration * STEP_SECONDS) * STEP_SECONDS;
        let turned = Rotation::from_axis_angle(normal, heading_change) * tangent;
        let cornering = (turned - tangent) * (linear.dot(tangent) * mass * lateral_scale);
        if cornering.is_finite() {
            body.apply_impulse(cornering, false);
        } else {
            supported.rejected_impulse = true;
        }
    }
    let hold_grade = !driven.requests_travel && !driven.track_locked;
    for (contact, normal_acceleration) in loads.into_iter().flatten() {
        let normal = contact.terrain_normal;
        let tangent = (forward - normal * normal.dot(forward)).normalize_or_zero();
        let right = normal.cross(tangent);
        let gravity = Vec2::new(world.gravity.dot(right), world.gravity.dot(tangent));
        let normal_gravity = -world.gravity.dot(normal);
        let load_share = normal_acceleration / average_load.max(normal_gravity).max(f32::EPSILON);
        let cornering = if wheel_steering || supported.planted || driven.track_locked {
            0.0
        } else {
            angular.dot(normal) * linear.dot(tangent)
        };
        let lateral =
            f64::from(cornering - gravity.x) - f64::from(linear.dot(right)) * lateral_response;
        let mut requested_grip =
            DVec2::new(lateral * f64::from(lateral_scale), 0.0) * f64::from(load_share);
        let drive_load_share = normal_acceleration / drive_reference_load;
        let steering = -contact.side * driven.yaw_acceleration * chassis.yaw_inertia_per_kg
            / chassis.track_half_width
            * drive_load_share;
        let mut drive_acceleration = driven.longitudinal_acceleration * drive_load_share;
        if hold_grade {
            requested_grip.y -= f64::from(gravity.y * load_share);
            // Service brakes keep their level-ground response. On a grade, holding
            // against gravity uses part of the same grip that can slow the hull.
            let grade_share =
                (gravity.length() / (grip * normal_gravity).max(f32::EPSILON)).min(1.0);
            requested_grip.y += f64::from(drive_acceleration * grade_share);
            drive_acceleration *= 1.0 - grade_share;
        }
        let friction_limit =
            (f64::from(grip) * f64::from(normal_acceleration)).min(f64::from(MAX_GRAVITY));
        let yaw_grip = if wheel_steering {
            // Reserve grip to counter excess yaw before sideways motion saturates
            // the tyres in the same direction and leaves little braking torque.
            let excess_yaw = (angular - up * driven.target_yaw_rate).dot(normal);
            let yaw_slip = normal.cross(contact.position - center).dot(right) * excess_yaw;
            (-f64::from(yaw_slip * load_share * lateral_scale) * lateral_response)
                .clamp(-friction_limit, friction_limit)
        } else {
            0.0
        };
        let friction = requested_grip
            .clamp_length_max(friction_limit - yaw_grip.abs())
            .as_vec2();
        let lateral_grip = friction.x + yaw_grip as f32;
        let impulse = (normal * normal_acceleration
            + right * lateral_grip
            + tangent * (friction.y + drive_acceleration + steering))
            * (STEP_SECONDS * mass_per_point);
        if impulse.is_finite() {
            body.apply_impulse_at_point(impulse, contact.position, false);
            supported.wheel_lateral_grip |= wheel_steering && lateral_grip != 0.0;
        } else {
            supported.rejected_impulse = true;
        }
    }
    // In free suspension, Rapier consumes the spring impulse as gravity advances
    // through its solver iterations. At an impending solid impact, engage the
    // stop immediately so the collision cannot use that clearance to launch the hull.
    let frame = frame.map(|mut frame| {
        let normal = frame.rotation * Vector::Y;
        let incoming = if approaching_contact {
            linear
        } else {
            body.linvel()
        };
        let departure = incoming.dot(normal).max(0.0) * STEP_SECONDS;
        let rebound = (frame.translation - center).dot(normal);
        frame.translation += normal * (departure - rebound).max(0.0);
        frame
    });
    set_support_frame(&mut world.impulse_joints, chassis.support_joint, frame);
    supported
}
