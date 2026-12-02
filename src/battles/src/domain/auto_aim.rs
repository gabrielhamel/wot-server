use glam::Vec3;

use super::vehicle::Tank;

pub(crate) fn target_point(tank: &Tank) -> Vec3 {
    let Some(hull) = tank
        .performance
        .as_ref()
        .and_then(|profile| profile.armor[1].as_ref())
    else {
        return tank.position;
    };
    let (origin, rotation) = tank.armor_pose(1, hull.offset);
    let [minimum, maximum] = hull.mesh.bounds;
    if !minimum.is_finite() || !maximum.is_finite() {
        return tank.position;
    }
    let middle = (minimum + maximum) * 0.5;
    let mut offset = (tank.turret_pivot() - hull.offset).as_dvec3()
        * f64::from(tank.parameters.auto_aim_turret_offset_factor);
    let max_turret_offset = (f64::from(maximum.z) - f64::from(minimum.z)).abs()
        * f64::from(tank.parameters.auto_aim_longitudinal_limit);
    offset.z = offset.z.clamp(-max_turret_offset, max_turret_offset);
    origin + rotation * (Vec3::new(middle.x, 0.0, middle.z) + offset.as_vec3())
}
