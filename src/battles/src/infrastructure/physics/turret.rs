use super::*;
use crate::domain::parameters::MAX_PHYSICS_DISTANCE;
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::parry::query::details::intersection_test_aabb_triangle;
use rapier3d::parry::query::{Contact, NonlinearRigidMotion, contact, distance};
use rapier3d::parry::shape::Triangle;
use rapier3d::prelude::{Aabb, Shape, SharedShape};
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
    pub(super) bounds: Aabb,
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

struct TraverseSweep<'a> {
    motion: NonlinearRigidMotion,
    shape: &'a dyn Shape,
    bounds: Aabb,
    skin: f32,
    surface_travel: f32,
    fraction: f32,
}

impl TraverseSweep<'_> {
    fn test_part(&mut self, shape: &dyn Shape, stationary: &NonlinearRigidMotion) {
        let mut safe = 0.0;
        // Separation can shrink by at most the distance travelled by the outermost
        // point. If the bounded search exhausts its budget, keep the last proven pose.
        for _ in 0..24 {
            if safe >= self.fraction {
                return;
            }
            let pose = self.motion.position_at_time(safe);
            let Ok(gap) = distance(&pose, self.shape, &stationary.start, shape) else {
                break;
            };
            if !gap.distance.is_finite() {
                break;
            }
            let clear = gap.distance - self.skin;
            if clear <= MIN_COLLIDER_HALF_EXTENT {
                if safe == 0.0
                    && let Ok(Some(touch)) = contact(
                        &pose,
                        self.shape,
                        &stationary.start,
                        shape,
                        self.skin + MIN_COLLIDER_HALF_EXTENT,
                    )
                {
                    self.clip_against_contact_plane(touch);
                    return;
                }
                break;
            }
            safe += clear / self.surface_travel;
        }
        self.fraction = self.fraction.min(safe);
    }

    fn clip_against_contact_plane(&mut self, touch: Contact) {
        // At rest the separation can be zero. The convex part may still turn
        // parallel to, or away from, its existing contact plane.
        let corners;
        let vertices = if let Some(polyhedron) = self.shape.as_convex_polyhedron() {
            polyhedron.points()
        } else {
            corners = self.shape.compute_local_aabb().vertices();
            &corners
        };
        let inverse = self.motion.start.rotation.inverse();
        let normal = inverse * touch.normal1;
        let angle = self.motion.angvel.length();
        let axis = inverse * self.motion.angvel.normalize_or_zero();
        let pivot = self.motion.local_center;
        let start = vertices
            .iter()
            .map(|&p| (p - pivot).dot(normal))
            .fold(f32::NEG_INFINITY, f32::max);
        let limit =
            start + (touch.dist - self.skin).max(0.0) + (start.abs() + 1.0) * (4.0 * f32::EPSILON);
        let clears = |fraction: f32| {
            let turn = angle * fraction;
            let (sin, cos) = turn.sin_cos();
            vertices.iter().all(|&point| {
                let arm = point - pivot;
                let parallel = axis * axis.dot(arm);
                let a = (arm - parallel).dot(normal);
                let b = axis.cross(arm).dot(normal);
                let peak_angle = b.atan2(a).rem_euclid(std::f32::consts::TAU);
                let peak = if peak_angle <= turn {
                    a.hypot(b)
                } else {
                    a.max(a * cos + b * sin)
                };
                parallel.dot(normal) + peak <= limit
            })
        };
        if !clears(self.fraction) {
            let mut safe = 0.0;
            let mut blocked = self.fraction;
            for _ in 0..12 {
                let mid = (safe + blocked) * 0.5;
                if clears(mid) {
                    safe = mid;
                } else {
                    blocked = mid;
                }
            }
            self.fraction = safe;
        }
    }

    fn test_triangle(
        &mut self,
        triangle: &Triangle,
        bounds: &Aabb,
        stationary: &NonlinearRigidMotion,
    ) {
        if intersection_test_aabb_triangle(bounds, triangle) {
            self.test_part(triangle, stationary);
        }
    }

    fn test_obstacle(&mut self, shape: &dyn Shape, pose: Pose) {
        let bounds = self.bounds.transform_by(&pose.inverse());
        let stationary = NonlinearRigidMotion::constant_position(pose);
        if let Some(mesh) = shape.as_trimesh() {
            for index in mesh.bvh().leaves(|node| node.aabb().intersects(&bounds)) {
                self.test_triangle(&mesh.triangle(index), &bounds, &stationary);
                if self.fraction == 0.0 {
                    break;
                }
            }
        } else if let Some(field) = shape.as_heightfield() {
            field.map_elements_in_local_aabb(&bounds, &mut |_, triangle| {
                self.test_triangle(triangle, &bounds, &stationary)
            });
        } else if let Some(plane) = shape.as_halfspace() {
            let n = plane.normal;
            if bounds.center().dot(n) <= bounds.half_extents().dot(n.abs()) {
                self.test_part(shape, &stationary);
            }
        } else if shape.compute_local_aabb().intersects(&bounds) {
            self.test_part(shape, &stationary);
        }
    }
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
        let delta = to - from;
        let motion = NonlinearRigidMotion::new(
            start,
            start.inverse_transform_point(pivot),
            Vector::ZERO,
            *body.rotation() * Vector::Y * delta,
        );
        let end = *body.position() * local_pose(turret.pivot, turret.offset, to);
        // Every vertex stays within this arc sagitta of the chord joining its endpoints.
        let sagitta = 2.0
            * turret.rotation_radius
            * (delta.abs().min(std::f32::consts::TAU) * 0.25)
                .sin()
                .powi(2);
        let bounds = turret
            .bounds
            .transform_by(&start)
            .merged(&turret.bounds.transform_by(&end))
            .loosened(sagitta);
        let mut sweep = TraverseSweep {
            motion,
            shape: collider.shape(),
            bounds,
            skin: collider.contact_skin(),
            surface_travel: (turret.rotation_radius * delta.abs()).max(f32::EPSILON),
            fraction: 1.0,
        };
        // The broad phase still indexes earlier turrets at the start of this substep.
        let search = bounds.loosened(*earlier_turret_travel);
        let filter = QueryFilter::default().exclude_rigid_body(chassis.body);
        for (_, other) in world
            .intersect_aabb_conservative(search, filter)
            .filter(|(_, c)| c.is_enabled())
        {
            let other_pose = other
                .parent()
                .and_then(|parent| world.bodies.get(parent))
                .zip(other.position_wrt_parent())
                .map_or(*other.position(), |(body, local)| *body.position() * *local);
            sweep.test_obstacle(other.shape(), other_pose);
            if sweep.fraction == 0.0 {
                break;
            }
        }
        from + delta * sweep.fraction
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
