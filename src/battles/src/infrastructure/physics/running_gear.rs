use super::*;
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::prelude::{Aabb, SharedShape};
use std::sync::Arc;
use wot_shared_kernel::{ArmorMesh, Device};

// Limit convex construction after deduplication. The resource reader already
// bounds the number of triangle vertices we may inspect during preparation.
const MAX_CONVEX_POINTS: usize = 4_096;

#[derive(Default)]
pub(super) struct ShapeCache {
    tracks: Vec<(Arc<ArmorMesh>, [Option<SharedShape>; 2])>,
    hulls: Vec<(Arc<ArmorMesh>, SharedShape)>,
}

impl ShapeCache {
    pub(super) fn tracks(&mut self, mesh: &Arc<ArmorMesh>) -> [Option<SharedShape>; 2] {
        if let Some((_, shapes)) = self
            .tracks
            .iter()
            .find(|(cached, _)| Arc::ptr_eq(cached, mesh))
        {
            return shapes.clone();
        }
        let shapes = track_shapes(mesh);
        self.tracks.push((mesh.clone(), shapes.clone()));
        shapes
    }

    pub(super) fn hull(&mut self, mesh: &Arc<ArmorMesh>) -> Option<SharedShape> {
        if let Some((_, shape)) = self
            .hulls
            .iter()
            .find(|(cached, _)| Arc::ptr_eq(cached, mesh))
        {
            return Some(shape.clone());
        }
        let shape = convex_shape(
            mesh.triangles
                .iter()
                .flat_map(|t| t.vertices.map(physics_vec))
                .collect(),
        )?;
        self.hulls.push((mesh.clone(), shape.clone()));
        Some(shape)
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
    sides.map(convex_shape)
}

pub(super) fn convex_shape(mut points: Vec<Vector>) -> Option<SharedShape> {
    points.sort_unstable_by(|a, b| {
        a.x.total_cmp(&b.x)
            .then(a.y.total_cmp(&b.y))
            .then(a.z.total_cmp(&b.z))
    });
    points.dedup();
    if points.len() < 4 || points.iter().any(|point| !point.is_finite()) {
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
}

pub(super) struct Section {
    pub pose: Pose,
    pub shape: SharedShape,
    pub wheel_station: Option<usize>,
}

impl Section {
    fn new(pose: Pose, shape: SharedShape) -> Self {
        Self {
            pose,
            shape,
            wheel_station: None,
        }
    }

    fn wheel_bottom(&self) -> Option<Vector> {
        Some(self.pose.translation - Vector::Y * self.shape.as_cylinder()?.radius)
    }
}

fn suspension_bases(sections: &[Section], side: f32, carrying: Vec2) -> [Option<Vector>; 3] {
    let mut axles: Vec<_> = sections.iter().filter_map(Section::wheel_bottom).collect();
    axles.sort_by(|a, b| a.z.total_cmp(&b.z).then(a.y.total_cmp(&b.y)));
    axles.dedup_by(|a, b| a.z == b.z);
    match axles.as_slice() {
        [] => [-1.0, 0.0, 1.0]
            .map(|station| Some(Vector::new(side * carrying.x, 0.0, station * carrying.y))),
        [axle] => [None, Some(*axle), None],
        [rear, middle @ .., front] => {
            let midpoint = (rear.z + front.z) * 0.5;
            let central = middle
                .iter()
                .min_by(|a, b| (a.z - midpoint).abs().total_cmp(&(b.z - midpoint).abs()));
            [Some(*rear), central.copied(), Some(*front)]
        }
    }
}

struct Side {
    sections: Vec<Section>,
    bounds: Aabb,
    suspension_bases: [Option<Vector>; 3],
}

pub(super) struct RunningGear([Side; 2]);

impl RunningGear {
    pub(super) fn mounted(
        tank: &Tank,
        half: Vec3,
        center: Vector,
        carrying: Vec2,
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
                    sections[usize::from(wheel.center.x > 0.0)].push(Section::new(pose, shape));
                }
            }
            if let Some(armor) = &profile.armor[0] {
                let pose = Pose::from_translation(physics_vec(armor.offset));
                for (side, track) in sections.iter_mut().zip(cache.tracks(&armor.mesh)) {
                    if let Some(shape) = track {
                        side.push(Section::new(pose, shape));
                    }
                }
            }
        }
        let side = |mut sections: Vec<Section>, sign: f32| {
            let bounds = sections
                .iter()
                .map(|section| section.shape.compute_aabb(&section.pose))
                .reduce(|a, b| a.merged(&b))
                .unwrap_or_else(|| {
                    let radius = (tank.parameters.fallback_track_height_metres * 0.5)
                        .min(half.y)
                        .min(half.z)
                        .min(half.x * 0.5);
                    let x = sign * carrying.x.min(half.x - radius);
                    let local = Vector::new(center.x + x, center.y - half.y + radius, center.z);
                    let pose = Pose::from_translation(local);
                    let shape = SharedShape::capsule_z(half.z - radius, radius);
                    let bounds = shape.compute_aabb(&pose);
                    sections.push(Section::new(pose, shape));
                    bounds
                });
            let suspension_bases = suspension_bases(&sections, sign, carrying);
            for section in &mut sections {
                if let Some(wheel) = section.wheel_bottom() {
                    section.wheel_station = suspension_bases
                        .iter()
                        .enumerate()
                        .filter_map(|(slot, base)| Some((slot, (base.as_ref()?.z - wheel.z).abs())))
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(slot, _)| slot);
                }
            }
            Side {
                sections,
                bounds,
                suspension_bases,
            }
        };
        let [left, right] = sections;
        Self([side(left, -1.0), side(right, 1.0)])
    }

    pub(super) fn collision_parts(
        &self,
        center: Vector,
        clearance: f32,
    ) -> Vec<(Pose, SharedShape)> {
        self.0
            .iter()
            .flat_map(|side| &side.sections)
            .filter_map(|section| {
                let mut pose = section.pose;
                pose.translation -= center;
                let part = if let Some(polyhedron) = section.shape.as_convex_polyhedron() {
                    // The virtual suspension bears the lowest tread first. Clip its
                    // available stroke from the solid collider without moving its nose.
                    let bottom = section.shape.compute_local_aabb().mins.y;
                    let top = section.shape.compute_local_aabb().maxs.y;
                    let plane = bottom + clearance.min((top - bottom) * 0.5);
                    let points = polyhedron.points();
                    let mut clipped: Vec<_> =
                        points.iter().copied().filter(|p| p.y >= plane).collect();
                    for edge in polyhedron.edges() {
                        let [Some(&a), Some(&b)] = edge.vertices.map(|i| points.get(i as usize))
                        else {
                            continue;
                        };
                        if (a.y < plane) != (b.y < plane) {
                            clipped.push(a.lerp(b, (plane - a.y) / (b.y - a.y)));
                        }
                    }
                    convex_shape(clipped)?
                } else {
                    let height = section.shape.compute_aabb(&section.pose).extents().y;
                    pose.translation.y += clearance.min(height * 0.5);
                    section.shape.clone()
                };
                Some((pose, part))
            })
            .collect()
    }

    pub(super) fn bounds(&self, side: f32) -> Aabb {
        self.0[usize::from(side > 0.0)].bounds
    }

    pub(super) fn suspension_bases(&self, side: f32) -> &[Option<Vector>; 3] {
        &self.0[usize::from(side > 0.0)].suspension_bases
    }

    pub(super) fn sections(&self, side: f32) -> &[Section] {
        &self.0[usize::from(side > 0.0)].sections
    }
}
