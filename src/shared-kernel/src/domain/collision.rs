//! Ray intersections with stock game collision geometry.
use glam::Vec3;

pub fn clip_ray([min, max]: [Vec3; 2], origin: Vec3, direction: Vec3) -> Option<[f32; 2]> {
    let mut near = f32::NEG_INFINITY;
    let mut far = f32::INFINITY;
    for axis in 0..3 {
        if direction[axis].abs() < 1e-7 {
            if origin[axis] < min[axis] || origin[axis] > max[axis] {
                return None;
            }
        } else {
            let a = (min[axis] - origin[axis]) / direction[axis];
            let b = (max[axis] - origin[axis]) / direction[axis];
            near = near.max(a.min(b));
            far = far.min(a.max(b));
        }
    }
    (near <= far).then_some([near, far])
}

pub fn triangle_distance(a: Vec3, b: Vec3, c: Vec3, origin: Vec3, direction: Vec3) -> Option<f32> {
    let ab = b - a;
    let ac = c - a;
    let cross = direction.cross(ac);
    let determinant = ab.dot(cross);
    if determinant.abs() < 1e-8 {
        return None;
    }
    let offset = origin - a;
    let u = offset.dot(cross) / determinant;
    let cross = offset.cross(ab);
    let v = direction.dot(cross) / determinant;
    let distance = ac.dot(cross) / determinant;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && distance > 1e-4).then_some(distance)
}
