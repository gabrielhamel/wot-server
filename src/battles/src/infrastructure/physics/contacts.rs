use super::*;
use crate::infrastructure::obstacles::Fragment;
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::parry::query::{NonlinearRigidMotion, ShapeCastHit, ShapeCastOptions};
use rapier3d::parry::shape::Cuboid;
use rapier3d::prelude::{Aabb, Collider, Shape, SharedShape};

pub(super) struct SceneryContact {
    fragment: Fragment,
    normal: Vec2,
    approach_mps: f32,
    pressure: f32,
}

impl Chassis {
    pub(super) fn powered_pusher(
        &self,
        world: &PhysicsWorld,
        players: &HashMap<ParticipantId, Participant>,
        team: Option<u8>,
    ) -> Option<u32> {
        self.active_contacts(world)
            .filter_map(|(own, pair)| {
                let (other, toward) = if pair.collider1 == own {
                    (pair.collider2, -pair.total_impulse())
                } else {
                    (pair.collider1, pair.total_impulse())
                };
                let peer = vehicle_id(world.colliders.get(other)?)?;
                let player = players.get(&peer)?;
                if team.is_some_and(|team| player.team != team)
                    || player.tank.powered_travel_direction() == 0.0
                {
                    return None;
                }
                let push = player
                    .tank
                    .scenery_push_direction()
                    .dot(game_vec(toward).xz());
                (push > 0.0).then_some((push, player.vehicle.entity_id))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.cmp(&a.1)))
            .map(|(_, entity)| entity)
    }
}

pub(super) fn collider_point(
    manifold: &rapier3d::geometry::ContactManifold,
    contact: &rapier3d::geometry::Contact,
    first: bool,
) -> Vector {
    let (point, child) = if first {
        (contact.local_p1, manifold.subshape_pos1())
    } else {
        (contact.local_p2, manifold.subshape_pos2())
    };
    child.map_or(point, |pose| pose.transform_point(point))
}

pub(super) fn vehicle_id(collider: &Collider) -> Option<ParticipantId> {
    collider.parent()?;
    Some(ParticipantId(
        u64::try_from(collider.user_data.checked_sub(1)?).ok()?,
    ))
}

fn apply_fracture_slowdown(body: &mut RigidBody, speed_scale: f32) {
    let velocity = body.linvel();
    body.set_linvel(
        Vector::new(
            velocity.x * speed_scale,
            velocity.y,
            velocity.z * speed_scale,
        ),
        true,
    );
}

fn sweep(
    world: &PhysicsWorld,
    motion: &NonlinearRigidMotion,
    shape: &dyn Shape,
    stop_at_penetration: bool,
    filter: QueryFilter<'_>,
) -> Option<(ColliderHandle, ShapeCastHit)> {
    if motion.angvel.length_squared() * STEP_SECONDS * STEP_SECONDS <= f32::EPSILON {
        let options = ShapeCastOptions {
            max_time_of_impact: STEP_SECONDS,
            stop_at_penetration,
            ..Default::default()
        };
        return world.cast_shape(&motion.start, motion.linvel, shape, options, filter);
    }
    world.cast_shape_nonlinear(
        motion,
        shape,
        0.0,
        STEP_SECONDS,
        stop_at_penetration,
        filter,
    )
}

fn vehicle_sweep(
    world: &PhysicsWorld,
    hull_motion: &NonlinearRigidMotion,
    hull: &dyn Shape,
    turret: Option<&(NonlinearRigidMotion, SharedShape)>,
    stop_at_penetration: bool,
    filter: QueryFilter<'_>,
) -> Option<(ColliderHandle, ShapeCastHit)> {
    let hull_hit = sweep(world, hull_motion, hull, stop_at_penetration, filter);
    let turret_hit = turret.and_then(|(motion, shape)| {
        sweep(world, motion, shape.as_ref(), stop_at_penetration, filter)
    });
    hull_hit
        .into_iter()
        .chain(turret_hit)
        .min_by(|a, b| a.1.time_of_impact.total_cmp(&b.1.time_of_impact))
}

impl StepState {
    pub(super) fn break_approaching_scenery(
        &mut self,
        world: &mut PhysicsWorld,
        geometry: &mut SceneryColliders,
        tank: &Chassis,
        scenery: &mut Scenery,
    ) {
        let Some(body) = world.bodies.get(tank.body) else {
            return;
        };
        if !body.is_dynamic() || !body.is_enabled() || body.is_sleeping() {
            return;
        }
        let velocity = body.linvel();
        let angular = body.angvel();
        if velocity == Vector::ZERO
            && angular == Vector::ZERO
            && self.press == Vec2::ZERO
            && self.pivot_press == 0.0
        {
            return;
        }
        let pose = *body.position() * Pose::from_translation(tank.hull_center);
        let mass_center = body.center_of_mass();
        let local_com = pose.inverse_transform_point(mass_center);
        let mut bounds = tank.contact_hull.compute_aabb(&pose);
        if let Some(turret) = &tank.turret
            && let Some(local) = world
                .colliders
                .get(turret.collider)
                .and_then(Collider::position_wrt_parent)
        {
            bounds.merge(&turret.bounds.transform_by(&(*body.position() * *local)));
        }
        // Translation sweeps the current footprint. Each point can also move at
        // most this arc length about the hull's centre of mass in one substep.
        let radius = tank.query_radius.max(
            tank.contact_hull.inner_shape.half_extents.length()
                + tank.contact_hull.border_radius
                + local_com.length(),
        );
        let rotation_travel = Vector::splat((angular.length() * STEP_SECONDS).min(2.0) * radius);
        let travel = velocity * STEP_SECONDS;
        let bounds = Aabb::new(
            bounds.mins + travel.min(Vector::ZERO) - rotation_travel,
            bounds.maxs + travel.max(Vector::ZERO) + rotation_travel,
        );
        let breakable = |handle, _: &Collider| geometry.fragment(handle).is_some();
        if world
            .intersect_aabb_conservative(bounds, QueryFilter::default().predicate(&breakable))
            .next()
            .is_none()
        {
            return;
        }
        let Some(hull) = world.colliders.get(tank.collider) else {
            return;
        };
        let cuboid = Cuboid::new(
            tank.contact_hull.inner_shape.half_extents - Vector::Y * (tank.suspension_travel * 0.5),
        );
        let hull_pose = *hull.position();
        // The tracks reach low props while the raised chassis clears its supporting deck.
        // Rounding by the solver's contact skin also gives continuous normals at mesh edges.
        let blocker = RoundCuboid {
            inner_shape: cuboid,
            border_radius: hull.contact_skin(),
        };
        let solid_shape = hull
            .shape()
            .as_compound()
            .map(|_| hull.shared_shape().clone());
        let blocker = solid_shape
            .as_ref()
            .map_or(&blocker as &dyn Shape, |shape| shape.as_ref());
        let mut hull_motion = NonlinearRigidMotion::new(
            hull_pose,
            hull_pose.inverse_transform_point(mass_center),
            velocity,
            angular,
        );
        let mut turret_motion = tank.turret.as_ref().and_then(|turret| {
            let collider = world.colliders.get(turret.collider)?;
            let pose = *body.position() * *collider.position_wrt_parent()?;
            Some((
                NonlinearRigidMotion::new(
                    pose,
                    pose.inverse_transform_point(mass_center),
                    velocity,
                    angular,
                ),
                collider.shared_shape().clone(),
            ))
        });
        let mut motion = NonlinearRigidMotion::new(pose, local_com, velocity, angular);
        for _ in 0..self.damage.remaining_contact_budget() {
            let breakable = |handle, collider: &Collider| {
                collider.is_enabled() && geometry.fragment(handle).is_some()
            };
            let Some((handle, hit)) = vehicle_sweep(
                world,
                &motion,
                &tank.contact_hull,
                turret_motion.as_ref(),
                true,
                QueryFilter::default().predicate(&breakable),
            ) else {
                return;
            };
            let Some(fragment) = geometry.fragment(handle) else {
                return;
            };
            let solid = |handle, collider: &Collider| {
                collider.is_enabled() && geometry.fragment(handle).is_none()
            };
            let filter = QueryFilter::default()
                .exclude_sensors()
                .exclude_rigid_body(tank.body)
                .predicate(&solid);
            if vehicle_sweep(
                world,
                &hull_motion,
                blocker,
                turret_motion.as_ref(),
                false,
                filter,
            )
            .is_some_and(|(_, b)| b.time_of_impact <= hit.time_of_impact)
            {
                return;
            }
            let normal = game_vec(hit.normal1).xz().normalize_or_zero();
            let contact_velocity = motion.linvel + angular.cross(hit.witness1 - mass_center);
            let approach_mps = -contact_velocity.dot(hit.normal1);
            let speed = approach_mps.clamp(0.0, MAX_LINEAR_SPEED);
            if world.colliders.get(handle).is_some_and(Collider::is_sensor) {
                if !self
                    .damage
                    .break_light_fragile(scenery, fragment, normal, speed)
                {
                    return;
                }
                geometry.sync(scenery, &mut world.colliders);
                continue;
            }
            let press = (-self.press.dot(normal)).max(self.pivot_press).max(0.0);
            if self.damage.impact_damage(speed, press) < scenery.remaining_health(fragment) {
                // Let an actual hull or peer push supply its full impulse before charging partial damage.
                self.track_contact = Some(SceneryContact {
                    fragment,
                    normal,
                    approach_mps,
                    pressure: press,
                });
                return;
            }
            let before = self.damage.speed_scale;
            if !self
                .damage
                .damage_contact(scenery, fragment, normal, speed, press)
            {
                return;
            }
            self.motion.scenery_contact = true;
            geometry.sync(scenery, &mut world.colliders);
            if geometry.contains(handle) {
                return;
            }
            if let Some(body) = world.bodies.get_mut(tank.body) {
                apply_fracture_slowdown(body, self.damage.speed_scale / before);
                motion.linvel = body.linvel();
                hull_motion.linvel = body.linvel();
                if let Some((motion, _)) = &mut turret_motion {
                    motion.linvel = body.linvel();
                }
            }
        }
    }

    pub(super) fn contacts(
        &mut self,
        world: &mut PhysicsWorld,
        geometry: &mut SceneryColliders,
        tank: &Chassis,
        scenery: &mut Scenery,
        pressure_per_impulse: f32,
        can_damage: bool,
    ) {
        let before = self.damage.broken.len();
        let speed_scale = self.damage.speed_scale;
        let push_impulse = tank
            .active_contacts(world)
            .filter_map(|(own, pair)| {
                let first = pair.collider1 == own;
                let other = if first {
                    pair.collider2
                } else {
                    pair.collider1
                };
                world.colliders.get(other)?.parent()?;
                Some(if first {
                    -pair.total_impulse()
                } else {
                    pair.total_impulse()
                })
            })
            .sum::<Vector>();
        let push_impulse = game_vec(push_impulse).xz();
        for (own, pair) in tank.active_contacts(world) {
            let first = pair.collider1 == own;
            self.motion.body_contact = true;
            self.motion.turret_contact |= own != tank.collider;
            let other = if first {
                pair.collider2
            } else {
                pair.collider1
            };
            let Some(collider) = world.colliders.get(other) else {
                continue;
            };
            if let Some(id) = vehicle_id(collider) {
                if !self.motion.contact_peers.contains(&id) {
                    self.motion.contact_peers.push(id);
                }
                continue;
            }
            if !geometry.contains(other) {
                continue;
            }
            self.motion.scenery_contact = true;
            if !can_damage {
                continue;
            }
            let Some(fragment) = geometry.fragment(other) else {
                continue;
            };
            let Some((manifold, contact)) = pair.find_deepest_contact() else {
                continue;
            };
            let incoming_normal = if first {
                -manifold.data.normal
            } else {
                manifold.data.normal
            };
            let local = collider_point(manifold, contact, first);
            let Some(part) = world.colliders.get(own) else {
                continue;
            };
            let point = part.position().transform_point(local);
            let velocity = self.velocity + self.angular_velocity.cross(point - self.mass_center);
            let normal = game_vec(incoming_normal).xz().normalize_or_zero();
            if scenery.remaining_health(fragment) > 0 {
                let hit = SceneryContact {
                    fragment,
                    normal,
                    approach_mps: -velocity.dot(incoming_normal),
                    pressure: (-self.press.dot(normal)).max(self.pivot_press).max(0.0),
                };
                self.damage_scenery(scenery, hit, push_impulse, pressure_per_impulse);
            }
        }
        if let Some(hit) = self.track_contact.take() {
            self.damage_scenery(scenery, hit, push_impulse, pressure_per_impulse);
        }
        if self.damage.broken.len() > before {
            self.motion.post_solve_fractures += self.damage.broken.len() - before;
            geometry.sync(scenery, &mut world.colliders);
            // The solved response also includes suspension and neighbouring contacts.
            // Replaying isolated collider impulses in reverse can add speed or spin.
            if let Some(body) = world.bodies.get_mut(tank.body) {
                apply_fracture_slowdown(body, self.damage.speed_scale / speed_scale);
            }
        }
    }

    fn damage_scenery(
        &mut self,
        scenery: &mut Scenery,
        hit: SceneryContact,
        push_impulse: Vec2,
        pressure_per_impulse: f32,
    ) {
        let impulse = (-push_impulse.dot(hit.normal)).max(0.0);
        self.motion.scenery_push_impulse_ns = self.motion.scenery_push_impulse_ns.max(impulse);
        let incoming_speed = hit.approach_mps.clamp(0.0, MAX_LINEAR_SPEED);
        let speed = (hit.approach_mps + impulse / self.damage.mass_kg).clamp(0.0, MAX_LINEAR_SPEED);
        let load = hit.pressure.max(impulse * pressure_per_impulse);
        // The same impulse can arrive as an impact or sustained pressure against a barrier.
        // Charge its larger contribution once.
        let (speed, pressure) = if self.damage.kinetic_damage(speed) + hit.pressure
            >= self.damage.kinetic_damage(incoming_speed) + load
        {
            (speed, hit.pressure)
        } else {
            (incoming_speed, load)
        };
        self.damage
            .damage_contact(scenery, hit.fragment, hit.normal, speed, pressure);
    }
}
