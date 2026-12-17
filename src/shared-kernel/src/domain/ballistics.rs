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

/// The low arc used by world-point aiming, evaluated from a specific muzzle origin.
#[derive(Clone, Copy)]
pub struct AimTrajectory {
    velocity: Vec3,
    gravity: f32,
    duration: f32,
}

impl AimTrajectory {
    pub fn to_point(displacement: Vec3, speed: f32, gravity: f32) -> Option<Self> {
        if speed <= 0.0 || gravity < 0.0 || !displacement.is_finite() {
            return None;
        }
        let delta = displacement.as_dvec3();
        let speed_squared = f64::from(speed).powi(2);
        let gravity64 = f64::from(gravity);
        let energy = speed_squared - gravity64 * delta.y;
        let discriminant = energy * energy - gravity64.powi(2) * delta.length_squared();
        if discriminant < 0.0 {
            return None;
        }
        let duration =
            (2.0 * delta.length_squared() / (energy + discriminant.sqrt())).sqrt() as f32;
        if !duration.is_finite() || duration <= 0.0 {
            return None;
        }
        let velocity = displacement / duration + Vec3::Y * (0.5 * gravity * duration);
        velocity.is_finite().then_some(Self {
            velocity,
            gravity,
            duration,
        })
    }

    pub fn duration_seconds(self) -> f32 {
        self.duration
    }

    pub fn displacement_at(self, fraction: f32) -> Vec3 {
        let t = self.duration * fraction;
        (self.velocity - Vec3::Y * (0.5 * self.gravity * t)) * t
    }

    pub fn impact_direction(self) -> Vec3 {
        (self.velocity - Vec3::Y * (self.gravity * self.duration)).normalize_or_zero()
    }

    /// Approximate the simulation's accumulated segment lengths along the arc.
    pub fn travel_distance(self) -> f32 {
        if self.gravity == 0.0 {
            return self.velocity.length() * self.duration;
        }
        let dt = self.duration / 8.0;
        (0..8)
            .map(|i| {
                (self.velocity - Vec3::Y * (self.gravity * dt * (i as f32 + 0.5))).length() * dt
            })
            .sum()
    }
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
    use super::{AimTrajectory, projectile_elevation as elevation};
    use glam::Vec3;
    use wot_screenplay::Actor;

    fn gunner_with_speed(speed: f32) -> Actor<f32> {
        Actor::named("Gunner").who_can(speed)
    }

    fn trajectory_to(target: Vec3, gravity: f32) -> impl FnOnce(&f32) -> Option<AimTrajectory> {
        move |&speed| AimTrajectory::to_point(target, speed, gravity)
    }

    fn elevation_to(distance: f32, height: f32, gravity: f32) -> impl FnOnce(&f32) -> f32 {
        move |&speed| elevation(distance, height, speed, gravity)
    }

    #[test]
    fn reachable_arc_reaches_the_world_point_with_a_descending_arrival() {
        let gunner = gunner_with_speed(45.0);
        let target = Vec3::new(0.0, 0.0, 180.0);
        let arc = gunner.asks(trajectory_to(target, 10.0)).unwrap();
        assert!(arc.displacement_at(1.0).abs_diff_eq(target, 0.001));
        assert!(arc.displacement_at(0.5).y > 5.0);
        assert!(arc.impact_direction().y < 0.0);
        assert!(arc.travel_distance() > target.length());
        assert!(gunner.asks(trajectory_to(Vec3::Z * 300.0, 10.0)).is_none());

        let direct = gunner.asks(trajectory_to(target, 0.0)).unwrap();
        assert_eq!(direct.travel_distance(), target.length());
        assert_eq!(direct.impact_direction(), Vec3::Z);
    }

    #[test]
    fn angle_intersects_target_after_gravity_drop() {
        let (distance, height, speed, gravity) = (300.0, 15.0, 200.0, 9.81);
        let gunner = gunner_with_speed(speed);
        let pitch = gunner.asks(elevation_to(distance, height, gravity));
        let seconds = distance / (speed * pitch.cos());
        let impact = speed * pitch.sin() * seconds - 0.5 * gravity * seconds * seconds;
        assert!((impact - height).abs() < 0.001);
        assert!(pitch > gunner.asks(elevation_to(distance, height, 0.0)));
    }
}
