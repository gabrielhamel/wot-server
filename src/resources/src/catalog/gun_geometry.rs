use crate::pxml::{Element, Value};
use glam::{Vec2, Vec3};

pub struct GunGeometry {
    pub yaw_limits: Option<[f32; 2]>,
    pub min_pitch: Vec<(f32, f32)>,
    pub max_pitch: Vec<(f32, f32)>,
    pub shot_position: Option<Vec3>,
}

impl GunGeometry {
    pub fn read(
        local: Option<&Element>,
        base: &Element,
        gun_position: Option<Vec3>,
    ) -> Option<Self> {
        let yaw_limits = field(local, base, &["turretYawLimits"])
            .and_then(Value::as_vec2)
            .filter(|yaw| yaw.is_finite() && yaw.x <= yaw.y)
            .filter(|yaw| yaw.x > -179.0 || yaw.y < 179.0)
            .map(|yaw| [yaw.x.to_radians(), yaw.y.to_radians()]);
        let min_pitch = pitch_curve(field(local, base, &["pitchLimits", "minPitch"])?)?;
        let max_pitch = pitch_curve(field(local, base, &["pitchLimits", "maxPitch"])?)?;
        Some(Self {
            yaw_limits,
            min_pitch,
            max_pitch,
            shot_position: gun_position.map(|position| {
                position + module_vector(local, base, "shotOffset").unwrap_or(Vec3::ZERO)
            }),
        })
    }
}

pub fn track_carrying_point(local: Option<&Element>, base: &Element) -> Option<Vec2> {
    field(local, base, &["topRightCarryingPoint"])?
        .as_vec2()
        .filter(|point| (0.1..=5.0).contains(&point.x))
}

pub fn turret_position(hull: &Element) -> Option<Vec3> {
    hull.get_child_element("turretPositions")?
        .iter_children_all()
        .next()?
        .1
        .as_vec3()
        .filter(|position| position.is_finite())
}

pub fn module_vector(local: Option<&Element>, base: &Element, name: &str) -> Option<Vec3> {
    field(local, base, &[name])
        .and_then(Value::as_vec3)
        .filter(|value| value.is_finite())
}

fn field<'a>(local: Option<&'a Element>, base: &'a Element, path: &[&str]) -> Option<&'a Value> {
    local
        .and_then(|element| element.get_child_value_at(path))
        .or_else(|| base.get_child_value_at(path))
}

fn pitch_curve(value: &Value) -> Option<Vec<(f32, f32)>> {
    let values = value.as_float_list()?;
    let (pairs, remainder) = values.as_chunks::<2>();
    if !remainder.is_empty() || pairs.len() < 2 {
        return None;
    }
    let points = pairs
        .iter()
        .map(|&[yaw, pitch]| (yaw, pitch.to_radians()))
        .collect::<Vec<_>>();
    (points
        .iter()
        .all(|(yaw, pitch)| yaw.is_finite() && pitch.is_finite())
        && points.windows(2).all(|pair| pair[0].0 < pair[1].0))
    .then_some(points)
}
