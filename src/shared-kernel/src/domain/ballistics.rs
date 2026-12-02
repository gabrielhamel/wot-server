//! Trajectory calculations shared by the server simulation and external controllers.

use glam::{Quat, Vec3, Vec3Swizzles};
use std::f32::consts::{PI, TAU};

/// Low trajectory elevation in radians for a shot to the given displacement.
pub fn projectile_elevation(horizontal: f32, height: f32, speed: f32, gravity: f32) -> f32 {
    projectile_launch_rise(horizontal, height, speed, gravity).atan2(horizontal)
}

fn projectile_launch_rise(horizontal: f32, height: f32, speed: f32, gravity: f32) -> f32 {
    if gravity <= 0.0 || horizontal < 0.001 {
        return height;
    }
    let [horizontal, height, speed, gravity] = [horizontal, height, speed, gravity].map(f64::from);
    let squared_speed = speed * speed;
    let rise = gravity * horizontal * horizontal + 2.0 * height * squared_speed;
    let discriminant = squared_speed * squared_speed - gravity * rise;
    if discriminant < 0.0 {
        return (squared_speed / gravity) as f32;
    }
    (rise / (squared_speed + discriminant.sqrt())) as f32
}

/// Gun yaw and pitch in the hull frame for a world-space displacement from the turret pivot.
/// The shot origin is offset from the pivot in the turret frame and rotates with its yaw.
pub fn gun_aim_angles(
    target_from_pivot: Vec3,
    hull: Quat,
    shot_position: Vec3,
    current_yaw: f32,
    speed: f32,
    gravity: f32,
) -> (f32, f32) {
    let world_to_hull = hull.inverse();
    let aim_at = |world_point| {
        let target: Vec3 = world_to_hull * world_point;
        let horizontal = target.xz().length();
        let yaw = if horizontal > f32::EPSILON {
            let offset = (shot_position.x / horizontal).clamp(-1.0, 1.0).asin();
            (target.x.atan2(target.z) - offset + PI).rem_euclid(TAU) - PI
        } else {
            current_yaw
        };
        let from_gun = Quat::from_rotation_y(-yaw) * target - shot_position;
        (yaw, -from_gun.y.atan2(from_gun.z.max(0.0)))
    };
    let mut angles = aim_at(target_from_pivot);
    if gravity > 0.0 {
        // Raising the world aim point changes the required yaw on a banked hull,
        // which also moves the muzzle. Recompute the drop from that muzzle.
        for _ in 0..8 {
            let origin = hull * (Quat::from_rotation_y(angles.0) * shot_position);
            let displacement = target_from_pivot - origin;
            let rise =
                projectile_launch_rise(displacement.xz().length(), displacement.y, speed, gravity);
            let next = aim_at(target_from_pivot + Vec3::Y * (rise - displacement.y));
            let settled = (next.0 - angles.0).abs() <= 1e-6;
            angles = next;
            if settled {
                break;
            }
        }
    }
    angles
}

#[cfg(test)]
mod tests {
    use super::projectile_elevation as elevation;

    #[test]
    fn angle_intersects_target_after_gravity_drop() {
        let (distance, height, speed, gravity) = (300.0, 15.0, 200.0, 9.81);
        let pitch = elevation(distance, height, speed, gravity);
        let seconds = distance / (speed * pitch.cos());
        let impact = speed * pitch.sin() * seconds - 0.5 * gravity * seconds * seconds;
        assert!((impact - height).abs() < 0.001);
        assert!(pitch > elevation(distance, height, speed, 0.0));
    }
}
