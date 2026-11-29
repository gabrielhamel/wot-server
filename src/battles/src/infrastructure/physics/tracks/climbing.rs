use super::*;
use crate::domain::parameters::MAX_PHYSICS_DISTANCE;
use rapier3d::parry::{
    query::{ShapeCastHit, ShapeCastOptions},
    shape::Ball,
};
use rapier3d::prelude::{Collider, QueryPipeline, Shape};

struct LedgeQuery<'a> {
    geometry: QueryPipeline<'a>,
    scenery: &'a SceneryColliders,
    approach: Vector,
    up: Vector,
    skin: f32,
    tolerance: f32,
    stroke: f32,
}

impl LedgeQuery<'_> {
    fn lip(
        &self,
        wall: ColliderHandle,
        surface: Vector,
        normal: Vector,
        base: Vector,
        height: f32,
        support: Option<Contact>,
    ) -> Option<ShapeCastHit> {
        if !self.scenery.contains(wall)
            || self.scenery.fragment(wall).is_some()
            || normal.dot(self.approach) >= 0.0
        {
            return None;
        }
        // Measure from the supporting surface when the nose is already pitched above it.
        let floor = support.map_or(base.y, |contact| {
            let d = surface - contact.position;
            let normal = contact.terrain_normal;
            (contact.position.y - (normal.x * d.x + normal.z * d.z) / normal.y).min(base.y)
        });
        let ceiling = floor + height;
        if !ceiling.is_finite() || ceiling <= base.y + self.skin {
            return None;
        }
        // A sphere finds both solid caps and the exposed edges of thin two-sided walls.
        let cast_down = |point: Vector| {
            let top = Vector::new(point.x, ceiling + 2.0 * self.tolerance, point.z);
            self.geometry.cast_shape(
                &Pose::from_translation(top),
                Vector::NEG_Y,
                &Ball::new(self.tolerance),
                ShapeCastOptions::with_max_time_of_impact(top.y - base.y),
            )
        };
        let (mut cap, mut hit) = cast_down(surface)?;
        // The box can meet the foot of a ramp before the rounded end of a
        // track can reach it. Sample the same slope over a suspension stroke
        // to give the tread a load while the nose starts pitching up.
        if normal.y > f32::EPSILON.sqrt() && hit.witness1.y <= surface.y + self.tolerance {
            let grade = -normal.dot(self.approach) / normal.y;
            let probe = height.min(self.stroke);
            if grade * probe <= self.skin + self.tolerance {
                return None;
            }
            (cap, hit) = cast_down(surface + self.approach * probe)?;
            if hit.witness1.y <= surface.y + self.tolerance {
                return None;
            }
        }
        (cap == wall
            && hit.time_of_impact > 0.0
            && hit.normal1.dot(self.up) > 0.0
            && hit.witness1.y > base.y + self.skin
            && hit.witness1.y <= ceiling)
            .then_some(hit)
    }
}

pub(super) fn engage(
    world: &PhysicsWorld,
    scenery: &SceneryColliders,
    chassis: &Chassis,
    body: &RigidBody,
    throttle: f32,
    scale: f32,
    contacts: &mut [Option<Contact>; SUPPORT_POINTS],
) -> bool {
    if throttle == 0.0 || scale == 0.0 {
        return false;
    }
    let pose = body.position();
    let forward = pose.rotation * Vector::Z * throttle;
    let Some(approach) = (forward - Vector::Y * forward.y).try_normalize() else {
        return false;
    };
    let filter = QueryFilter::default()
        .exclude_sensors()
        .exclude_rigid_body(chassis.body)
        .predicate(&|_, collider: &Collider| collider.is_enabled());
    let query = LedgeQuery {
        geometry: world.query_pipeline_with_filter(filter),
        scenery,
        approach,
        up: pose.rotation * Vector::Y,
        skin: chassis.contact_hull.border_radius,
        stroke: chassis.suspension_travel,
        tolerance: world
            .integration_parameters
            .allowed_linear_error()
            .max(f32::EPSILON),
    };
    let lead = chassis.hull_center.z + throttle * chassis.contact_hull.inner_shape.half_extents.z;
    let step_distance = body.linvel().dot(approach).max(0.0) * STEP_SECONDS;
    let mut engaged = false;
    for (side, stations) in [-1.0, 1.0]
        .into_iter()
        .zip(contacts.as_chunks_mut::<CONTACTS_PER_TRACK>().0)
    {
        let gear = chassis.running_gear.bounds(side);
        let gear_height = gear.maxs.y - gear.mins.y;
        let height =
            (f64::from(gear_height) * f64::from(scale)).min(f64::from(MAX_PHYSICS_DISTANCE)) as f32;
        let end = if throttle > 0.0 {
            gear.maxs.z
        } else {
            gear.mins.z
        };
        // The chassis collider encloses hull overhangs, including the space above the tread.
        let overhang = ((lead - end) * throttle).clamp(0.0, gear_height);
        let inset = gear.half_extents().z.min(gear.half_extents().y);
        let reach = inset + overhang + query.skin + query.tolerance + step_distance.min(inset);
        let nose = pose.transform_point(Vector::new(gear.center().x, gear.mins.y, end));
        let lower = query.skin + query.tolerance;
        let half_height = ((gear_height - lower) * 0.5).max(query.tolerance);
        let face = Cuboid::new(Vector::new(
            gear.half_extents().x,
            half_height,
            query.tolerance,
        ));
        let start = Pose::from_parts(
            nose + query.up * (lower + half_height) - approach * inset,
            pose.rotation,
        );
        let swept = face.compute_swept_aabb(
            &start,
            &Pose::from_parts(start.translation + approach * reach, pose.rotation),
        );
        if !query
            .geometry
            .intersect_aabb_conservative(swept)
            .any(|(handle, _)| scenery.contains(handle))
        {
            continue;
        }
        let support = stations.iter().flatten().copied().min_by(|a, b| {
            (a.longitudinal - end)
                .abs()
                .total_cmp(&(b.longitudinal - end).abs())
        });
        // A large face can have many equally close witness points. Prefer the
        // tread centre, then its shoulders, to keep the suspension lever arm stable.
        let crossing = [gear.center().x, gear.mins.x, gear.maxs.x]
            .into_iter()
            .find_map(|x| {
                let base = pose.transform_point(Vector::new(x, gear.mins.y, end));
                let ray = Ray::new(base - approach * inset + Vector::Y * lower, approach);
                let (wall, hit) = query.geometry.cast_ray_and_get_normal(&ray, reach, false)?;
                let lip = query.lip(
                    wall,
                    ray.point_at(hit.time_of_impact),
                    hit.normal,
                    base,
                    height,
                    support,
                )?;
                Some((wall, lip, base))
            })
            .or_else(|| {
                let (wall, hit) = query.geometry.cast_shape(
                    &start,
                    approach,
                    &face,
                    ShapeCastOptions::with_max_time_of_impact(reach),
                )?;
                let x = pose
                    .inverse_transform_point(hit.witness1)
                    .x
                    .clamp(gear.mins.x, gear.maxs.x);
                let base = pose.transform_point(Vector::new(x, gear.mins.y, end));
                let lip = query.lip(wall, hit.witness1, hit.normal1, base, height, support)?;
                Some((wall, lip, base))
            });
        if let Some((wall, hit, base)) = crossing {
            let gap = (hit.witness1 - base).dot(query.up);
            if gap <= 0.0 {
                continue;
            }
            // The planted frame can move through one suspension stroke as a track
            // takes up the lip. Fitting directly to the full ledge height can kick
            // a long hull off the ground in a single solver step.
            let compression = gap.min(chassis.suspension_travel);
            let contact = Contact {
                collider: wall,
                terrain_normal: hit.normal1,
                position: hit.witness1 - query.up * (gap - compression),
                distance: chassis.suspension_travel - compression,
                on_scenery: true,
                side,
                longitudinal: end,
                from_perimeter: false,
            };
            let station = if throttle > 0.0 {
                &mut stations[CONTACTS_PER_TRACK - 1]
            } else {
                &mut stations[0]
            };
            *station = Some(contact);
            engaged = true;
        }
    }
    engaged
}
