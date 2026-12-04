use super::*;
use crate::domain::movement::{GroundContact, LEFT, RIGHT};
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::prelude::{Aabb, ContactModificationContext, PhysicsHooks};

struct TrackVelocity {
    support: RigidBodyHandle,
    forward_mps: f32,
    yaw_rate: f32,
    belts: [Aabb; 2],
}

#[derive(Default)]
pub(super) struct VehicleTraction(HashMap<ColliderHandle, TrackVelocity>);

impl VehicleTraction {
    pub(super) fn drive(&mut self, world: &PhysicsWorld, chassis: &Chassis, tank: &mut Tank) {
        let flags = tank.drive_readback().0;
        if flags == 0 || tank.health <= 0 || tank.condition.immobilized() || tank.is_tipped() {
            return;
        }
        let Some(body) = world.bodies.get(chassis.body) else {
            return;
        };
        let up = body.rotation() * Vector::Y;
        let mut support = None;
        let mut strongest = 0.0;
        for (own, pair) in chassis
            .active_contacts(world)
            .filter(|(own, _)| *own == chassis.collider)
        {
            let first = own == pair.collider1;
            let other = if first {
                pair.collider2
            } else {
                pair.collider1
            };
            let Some(collider) = world
                .colliders
                .get(other)
                .filter(|c| contacts::vehicle_id(c).is_some())
            else {
                continue;
            };
            let Some((handle, peer)) = collider
                .parent()
                .and_then(|h| Some((h, world.bodies.get(h)?)))
            else {
                continue;
            };
            let reaction = pair.total_impulse() * if first { -1.0 } else { 1.0 };
            if reaction.y > strongest
                && reaction.dot(up) > 0.0
                && peer.center_of_mass().y < body.center_of_mass().y
            {
                strongest = reaction.y;
                support = Some((handle, peer));
            }
        }
        let Some((handle, peer)) = support else {
            return;
        };
        let forward = body.rotation() * Vector::Z;
        let relative = body.linvel() - peer.velocity_at_point(body.center_of_mass());
        let speed = relative.dot(forward);
        let yaw = (body.angvel() - peer.angvel()).dot(up);
        let demand = tank.drive_demand(
            STEP_SECONDS,
            GroundContact {
                surface_loads: [strongest, 0.0, 0.0],
                pitch: game_direction(body).y,
            },
            speed,
            yaw,
        );
        if demand.requests_travel || (flags & (LEFT | RIGHT) != 0 && demand.yaw_acceleration != 0.0)
        {
            self.0.insert(
                chassis.collider,
                TrackVelocity {
                    support: handle,
                    forward_mps: (speed + demand.longitudinal_acceleration * STEP_SECONDS)
                        .clamp(-MAX_LINEAR_SPEED, MAX_LINEAR_SPEED),
                    yaw_rate: (yaw + demand.yaw_acceleration * STEP_SECONDS)
                        .clamp(-MAX_ANGULAR_SPEED, MAX_ANGULAR_SPEED),
                    belts: [-1.0, 1.0].map(|side| {
                        chassis
                            .running_gear
                            .bounds(side)
                            .loosened(chassis.contact_hull.border_radius)
                    }),
                },
            );
        }
    }

    pub(super) fn configure_hook(&self, world: &mut PhysicsWorld, chassis: &mut Chassis) -> bool {
        use rapier3d::prelude::ActiveHooks;
        let active = self.0.contains_key(&chassis.collider);
        // Refresh once after releasing the tracks so recycled contacts carry zero belt velocity.
        let enabled = active || chassis.drove_on_vehicle;
        chassis.drove_on_vehicle = active;
        let flag = ActiveHooks::MODIFY_SOLVER_CONTACTS;
        if world
            .colliders
            .get(chassis.collider)
            .is_some_and(|c| c.active_hooks().contains(flag) != enabled)
            && let Some(part) = world.colliders.get_mut(chassis.collider)
        {
            let mut hooks = part.active_hooks();
            hooks.set(flag, enabled);
            part.set_active_hooks(hooks);
        }
        active
    }
}

impl PhysicsHooks for VehicleTraction {
    fn modify_solver_contacts(&self, context: &mut ContactModificationContext<'_>) {
        for (own, body, peer, first) in [
            (
                context.collider1,
                context.rigid_body1,
                context.rigid_body2,
                true,
            ),
            (
                context.collider2,
                context.rigid_body2,
                context.rigid_body1,
                false,
            ),
        ] {
            let Some(drive) = self.0.get(&own).filter(|d| Some(d.support) == peer) else {
                continue;
            };
            let Some(body) = body.and_then(|h| context.bodies.get(h)) else {
                continue;
            };
            let pose = *body.position();
            let Some(contact) = context.rigid_mut() else {
                return;
            };
            let sign = if first { -1.0 } else { 1.0 };
            let normal = *contact.normal * sign;
            if normal.y <= 0.0 || normal.dot(pose.rotation * Vector::Y) <= 0.0 {
                continue;
            }
            let forward = pose.rotation * Vector::Z;
            let tangent = (forward - normal * normal.dot(forward)).normalize_or_zero();
            for point in contact.solver_contacts.iter_mut() {
                let anchor = if first { point.anchor1 } else { point.anchor2 };
                let local = pose.inverse_transform_point(anchor);
                if drive.belts.iter().any(|b| b.contains_local_point(local)) {
                    point.tangent_velocity =
                        tangent * (sign * (drive.forward_mps - drive.yaw_rate * local.x));
                }
            }
        }
    }
}
