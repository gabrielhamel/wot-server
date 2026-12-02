use glam::{Vec2, Vec3};
use wot_shared_kernel::ballistics::AimTrajectory;

use super::{Geometry, Pose, ShellRange};

/// The strategic view has a two-dimensional contact. Aim just above the local map surface.
pub(super) fn minimap_target(map: &dyn Geometry, vehicle: u32, position: Vec2) -> Option<Pose> {
    let point = Vec3::new(position.x, map.height_at(position)? + 1.0, position.y);
    point.is_finite().then(|| Pose {
        vehicle,
        position: Some(point),
        aim_points: vec![point],
        ..Default::default()
    })
}

/// Check the trajectory produced by the game's gun-angle solver against the local map.
pub(super) fn clear_path(
    clear_segment: impl Fn(Vec3, Vec3) -> bool,
    origin: Vec3,
    target: Vec3,
    shell: &ShellRange,
    direction: Vec3,
) -> bool {
    let Some(arc) = AimTrajectory::to_point(target - origin, shell.speed_mps, shell.gravity_mps2)
    else {
        return false;
    };
    let duration = arc.duration_seconds();
    let impact = origin
        + (direction * shell.speed_mps - Vec3::Y * (0.5 * shell.gravity_mps2 * duration))
            * duration;
    if !impact.is_finite() || impact.distance(target) > 0.1 {
        return false;
    }
    // Limit the deviation of each chord from the game's curve to ten centimetres.
    // Decline extreme trajectories that would exceed the map-query budget.
    let segments = (duration * (shell.gravity_mps2 / 0.8).sqrt())
        .ceil()
        .max(1.0);
    if segments > 128.0 || !shell.metres.is_finite() {
        return false;
    }
    let budget = shell.metres.min(65_536.0);
    let mut previous = origin;
    let mut travelled = 0.0;
    for step in 1..=segments as u32 {
        let next = origin + arc.displacement_at(step as f32 / segments);
        travelled += previous.distance(next);
        if !travelled.is_finite() || travelled > budget || !clear_segment(previous, next) {
            return false;
        }
        previous = next;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_shared_kernel::ballistics::projectile_elevation;

    struct Cover(f32);

    impl Geometry for Cover {
        fn height_at(&self, _: Vec2) -> Option<f32> {
            Some(0.0)
        }

        fn path_clear(&self, _: Vec2, _: Vec2, _: f32, _: f32) -> bool {
            true
        }

        fn shot_clear(&self, start: Vec3, end: Vec3) -> bool {
            if start.z < 50.0 && end.z >= 50.0 {
                let fraction = (50.0 - start.z) / (end.z - start.z);
                return start.lerp(end, fraction).y > self.0;
            }
            true
        }
    }

    #[test]
    fn strategic_aim_clears_low_cover_and_rejects_blocked_or_unreachable_arcs() {
        let origin = Vec3::Y;
        let target = origin + Vec3::Z * 100.0;
        let mut shell = ShellRange {
            metres: 200.0,
            speed_mps: 50.0,
            gravity_mps2: 20.0,
            ..Default::default()
        };
        let elevation = projectile_elevation(100.0, 0.0, shell.speed_mps, shell.gravity_mps2);
        let direction = Vec3::new(0.0, elevation.sin(), elevation.cos());
        assert!(!Cover(3.0).shot_clear(origin, target));
        assert!(clear_path(
            |a, b| Cover(3.0).shot_clear(a, b),
            origin,
            target,
            &shell,
            direction
        ));
        assert!(!clear_path(
            |a, b| Cover(20.0).shot_clear(a, b),
            origin,
            target,
            &shell,
            direction
        ));
        shell.metres = 100.0;
        assert!(!clear_path(
            |a, b| Cover(0.0).shot_clear(a, b),
            origin,
            target,
            &shell,
            direction
        ));
        shell.metres = 200.0;
        shell.speed_mps = 5.0;
        assert!(!clear_path(
            |a, b| Cover(0.0).shot_clear(a, b),
            origin,
            target,
            &shell,
            direction
        ));
    }
}
