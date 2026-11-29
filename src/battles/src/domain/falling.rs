use super::parameters::BattleParameters;

pub(crate) fn damage(descent_mps: f32, maximum_hp: i16, parameters: &BattleParameters) -> u16 {
    let excess = (f64::from(descent_mps).powi(2)
        - f64::from(parameters.fall_safe_speed_mps).powi(2))
    .max(0.0);
    (excess * f64::from(parameters.fall_damage_scale) * f64::from(maximum_hp) / 100.0).round()
        as u16
}
