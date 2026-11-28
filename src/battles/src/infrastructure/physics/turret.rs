use super::*;
use crate::domain::parameters::MAX_PHYSICS_DISTANCE;
use rapier3d::parry::query::{NonlinearRigidMotion, cast_shapes_nonlinear, intersection_test};
use rapier3d::prelude::{Aabb, SharedShape};
use std::sync::Arc;
use wot_shared_kernel::ArmorMesh;

// Cap convex-hull construction work while preparing an arena. Larger assets use the
// equipped model's own bounds, just like a bundle containing bounds without triangles.
const MAX_CONVEX_INPUT_TRIANGLES: usize = 4_096;

#[derive(Default)]
pub(super) struct ShapeCache(Vec<(Arc<ArmorMesh>, LocalShape)>);

#[derive(Clone)]
struct LocalShape {
    shape: SharedShape,
    center: Vector,
}

pub(super) struct Geometry {
    local: LocalShape,
    pivot: Vector,
    offset: Vector,
}

pub(super) struct Turret {
    pub(super) collider: ColliderHandle,
    bounds: Aabb,
    rotation_radius: f32,
    pivot: Vector,
    offset: Vector,
}

impl ShapeCache {
    pub(super) fn mounted(&mut self, tank: &Tank) -> Option<Geometry> {
        let profile = tank.performance.as_ref()?;
        let armor = profile.armor[2].as_ref();
        let offset = armor.map_or(Vec3::ZERO, |armor| armor.offset);
        let pivot = tank.turret_pivot();
        if !(0.0..=MAX_PHYSICS_DISTANCE).contains(&(offset.length() + pivot.length())) {
            return None;
        }
        let local = if let Some(armor) = armor {
            if let Some((_, shape)) = self
                .0
                .iter()
                .find(|(mesh, _)| Arc::ptr_eq(mesh, &armor.mesh))
            {
                shape.clone()
            } else {
                let shape = LocalShape::from_mesh(&armor.mesh)
                    .or_else(|| LocalShape::from_bounds(armor.mesh.bounds))?;
                self.0.push((armor.mesh.clone(), shape.clone()));
                shape
            }
        } else {
            LocalShape::from_bounds(profile.turret_bounds?)?
        };
        Some(Geometry {
            offset: physics_vec(offset) + local.center,
            pivot: physics_vec(pivot),
            local,
        })
    }
}

impl LocalShape {
    fn from_mesh(mesh: &ArmorMesh) -> Option<Self> {
        if mesh.triangles.len() > MAX_CONVEX_INPUT_TRIANGLES {
            return None;
        }
        let mut points: Vec<_> = mesh
            .triangles
            .iter()
            .flat_map(|triangle| triangle.vertices)
            .map(physics_vec)
            .collect();
        points.sort_unstable_by(|a, b| {
            a.x.total_cmp(&b.x)
                .then(a.y.total_cmp(&b.y))
                .then(a.z.total_cmp(&b.z))
        });
        points.dedup();
        if points.len() < 4 || points.iter().any(|point| !point.is_finite()) {
            return None;
        }
        let shape = SharedShape::convex_hull(&points)?;
        // Some projectile meshes omit a roof component present in the model bounds.
        if mesh.bounds[1].y - shape.compute_local_aabb().maxs.y > MIN_COLLIDER_HALF_EXTENT {
            return None;
        }
        let mass = shape.mass_properties(1.0).mass();
        (mass > 0.0 && mass.is_finite()).then_some(Self {
            shape,
            center: Vector::ZERO,
        })
    }

    fn from_bounds([min, max]: [Vec3; 2]) -> Option<Self> {
        let half = (max - min) * 0.5;
        if !half.is_finite() || half.min_element() < MIN_COLLIDER_HALF_EXTENT {
            return None;
        }
        Some(Self {
            shape: SharedShape::cuboid(half.x, half.y, half.z),
            center: physics_vec(min + half),
        })
    }
}

impl Geometry {
    pub(super) fn reach(&self, center_of_mass: Vector) -> f32 {
        let bounds = self.local.shape.compute_local_aabb();
        (self.pivot - center_of_mass).length()
            + (bounds.mins + self.offset)
                .abs()
                .max((bounds.maxs + self.offset).abs())
                .length()
    }

    pub(super) fn attach(
        self,
        world: &mut PhysicsWorld,
        chassis: &mut Chassis,
        tank: &Tank,
        id: ParticipantId,
    ) {
        let Some(body) = world.bodies.get(chassis.body) else {
            return;
        };
        chassis.query_radius = chassis
            .query_radius
            .max(self.reach(body.local_center_of_mass()) + tank.parameters.contact_skin_metres);
        let bounds = self.local.shape.compute_local_aabb();
        let rotation_radius = self.reach(self.pivot);
        let position = local_pose(self.pivot, self.offset, tank.turret_yaw());
        let collider = world.colliders.insert_with_parent(
            ColliderBuilder::new(self.local.shape)
                .position(position)
                .mass(0.0)
                .contact_skin(tank.parameters.contact_skin_metres)
                .user_data(u128::from(id.0) + 1),
            chassis.body,
            &mut world.bodies,
        );
        chassis.turret = Some(Turret {
            collider,
            bounds,
            rotation_radius,
            pivot: self.pivot,
            offset: self.offset,
        });
    }
}

fn local_pose(pivot: Vector, offset: Vector, yaw: f32) -> Pose {
    let rotation = Rotation::from_rotation_y(yaw);
    Pose::from_parts(pivot + rotation * offset, rotation)
}

pub(super) fn advance_aim(
    world: &mut PhysicsWorld,
    chassis: &Chassis,
    tank: &mut Tank,
    earlier_turret_travel: &mut f32,
) -> bool {
    let Some(turret) = chassis.turret.as_ref() else {
        return tank.advance_gun(STEP_SECONDS);
    };
    let old = tank.turret_yaw();
    let pending = tank.advance_gun_with_clearance(STEP_SECONDS, |from, to| {
        if from == to {
            return to;
        }
        let (Some(body), Some(collider)) = (
            world.bodies.get(chassis.body),
            world.colliders.get(turret.collider),
        ) else {
            return from;
        };
        let start = *body.position() * local_pose(turret.pivot, turret.offset, from);
        let pivot = body.position().transform_point(turret.pivot);
        let motion = NonlinearRigidMotion::new(
            start,
            start.inverse_transform_point(pivot),
            Vector::ZERO,
            *body.rotation() * Vector::Y * (to - from),
        );
        let shape = collider.shape();
        let filter = QueryFilter::default().exclude_rigid_body(chassis.body);
        let delta = to - from;
        let bounds = turret.bounds.transform_by(&start);
        // The broad phase still indexes earlier turrets at the start of this substep.
        let travel =
            Vector::splat(turret.rotation_radius * delta.abs().min(2.0) + *earlier_turret_travel);
        let swept = Aabb::new(bounds.mins - travel, bounds.maxs + travel);
        let skin_fraction =
            collider.contact_skin() / (turret.rotation_radius * delta.abs()).max(f32::EPSILON);
        let mut fraction = 1.0;
        for (_, other) in world
            .intersect_aabb_conservative(swept, filter)
            .filter(|(_, collider)| collider.is_enabled())
        {
            let other_pose = other
                .parent()
                .and_then(|parent| world.bodies.get(parent))
                .zip(other.position_wrt_parent())
                .map_or(*other.position(), |(body, local)| *body.position() * *local);
            let stationary = NonlinearRigidMotion::constant_position(other_pose);
            if let Ok(Some(hit)) = cast_shapes_nonlinear(
                &motion,
                shape,
                &stationary,
                other.shape(),
                0.0,
                fraction,
                false,
            ) {
                fraction = fraction.min((hit.time_of_impact - skin_fraction).max(0.0));
            }
            let end = motion.position_at_time(fraction);
            if intersection_test(&end, shape, &other_pose, other.shape())
                .is_ok_and(|hit| hit.intersecting)
            {
                return from;
            }
        }
        from + delta * fraction
    });
    let yaw = tank.turret_yaw();
    if yaw != old
        && let Some(collider) = world.colliders.get_mut(turret.collider)
    {
        collider.set_position_wrt_parent(local_pose(turret.pivot, turret.offset, yaw));
        *earlier_turret_travel =
            earlier_turret_travel.max(turret.rotation_radius * (yaw - old).abs().min(2.0));
        if let Some(body) = world.bodies.get_mut(chassis.body) {
            body.wake_up(true);
        }
    }
    pending
}
