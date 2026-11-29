use super::*;
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::prelude::{Aabb, SharedShape};
use std::sync::Arc;
use wot_shared_kernel::{ArmorMesh, Device};

// Limit convex construction after deduplication. The resource reader already
// bounds the number of triangle vertices we may inspect during preparation.
const MAX_CONVEX_POINTS: usize = 4_096;

#[derive(Default)]
pub(super) struct ShapeCache(Vec<(Arc<ArmorMesh>, [Option<SharedShape>; 2])>);

impl ShapeCache {
    pub(super) fn tracks(&mut self, mesh: &Arc<ArmorMesh>) -> [Option<SharedShape>; 2] {
        if let Some((_, shapes)) = self.0.iter().find(|(cached, _)| Arc::ptr_eq(cached, mesh)) {
            return shapes.clone();
        }
        let shapes = track_shapes(mesh);
        self.0.push((mesh.clone(), shapes.clone()));
        shapes
    }
}

fn track_shapes(mesh: &ArmorMesh) -> [Option<SharedShape>; 2] {
    let mut sides = [Vec::new(), Vec::new()];
    for triangle in &mesh.triangles {
        if !triangle
            .plate
            .device
            .is_some_and(|device| matches!(device.device, Device::TrackLeft | Device::TrackRight))
        {
            continue;
        }
        let points = triangle.vertices.map(physics_vec);
        if points.iter().all(|p| p.is_finite()) {
            let right = (points[0].x + points[1].x + points[2].x) > 0.0;
            sides[usize::from(right)].extend(points);
        }
    }
    sides.map(|mut points| {
        points.sort_unstable_by(|a, b| {
            a.x.total_cmp(&b.x)
                .then(a.y.total_cmp(&b.y))
                .then(a.z.total_cmp(&b.z))
        });
        points.dedup();
        if points.len() < 4 {
            return None;
        }
        if points.len() > MAX_CONVEX_POINTS {
            // Preserve the asset's height, width, length and sloping ends.
            let mut extremes = Vec::with_capacity(26);
            for x in [-1.0, 0.0, 1.0] {
                for y in [-1.0, 0.0, 1.0] {
                    for z in [-1.0, 0.0, 1.0] {
                        let axis = Vector::new(x, y, z);
                        if axis != Vector::ZERO
                            && let Some(&point) = points
                                .iter()
                                .max_by(|a, b| a.dot(axis).total_cmp(&b.dot(axis)))
                        {
                            extremes.push(point);
                        }
                    }
                }
            }
            points = extremes;
        }
        let shape = SharedShape::convex_hull(&points)?;
        let volume = shape.mass_properties(1.0).mass();
        (volume.is_finite() && volume > 0.0).then_some(shape)
    })
}

type Section = (Pose, SharedShape);

struct Side {
    sections: Vec<Section>,
    bounds: Aabb,
}

pub(super) struct RunningGear([Side; 2]);

impl RunningGear {
    pub(super) fn mounted(
        tank: &Tank,
        half: Vec3,
        center: Vector,
        track_width: f32,
        cache: &mut ShapeCache,
    ) -> Self {
        let mut sections = [Vec::new(), Vec::new()];
        if let Some(profile) = &tank.performance {
            for wheel in &profile.mobility.wheels {
                if let Some(dimensions) = wheel.dimensions {
                    let pose = Pose::from_parts(
                        physics_vec(wheel.center),
                        Rotation::from_rotation_z(std::f32::consts::FRAC_PI_2),
                    );
                    let shape = SharedShape::cylinder(dimensions.width * 0.5, dimensions.radius);
                    sections[usize::from(wheel.center.x > 0.0)].push((pose, shape));
                }
            }
            if let Some(armor) = &profile.armor[0] {
                let pose = Pose::from_translation(physics_vec(armor.offset));
                for (side, track) in sections.iter_mut().zip(cache.tracks(&armor.mesh)) {
                    if let Some(shape) = track {
                        side.push((pose, shape));
                    }
                }
            }
        }
        let side = |mut sections: Vec<Section>, sign: f32| {
            let bounds = sections
                .iter()
                .map(|(pose, shape)| shape.compute_aabb(pose))
                .reduce(|a, b| a.merged(&b))
                .unwrap_or_else(|| {
                    let radius = (tank.parameters.fallback_track_height_metres * 0.5)
                        .min(half.y)
                        .min(half.z)
                        .min(half.x * 0.5);
                    let x = sign * track_width.min(half.x - radius);
                    let local = Vector::new(center.x + x, center.y - half.y + radius, center.z);
                    let pose = Pose::from_translation(local);
                    let shape = SharedShape::capsule_z(half.z - radius, radius);
                    let bounds = shape.compute_aabb(&pose);
                    sections.push((pose, shape));
                    bounds
                });
            Side { sections, bounds }
        };
        let [left, right] = sections;
        Self([side(left, -1.0), side(right, 1.0)])
    }

    pub(super) fn bounds(&self, side: f32) -> Aabb {
        self.0[usize::from(side > 0.0)].bounds
    }

    pub(super) fn sections(&self, side: f32) -> &[Section] {
        &self.0[usize::from(side > 0.0)].sections
    }
}
