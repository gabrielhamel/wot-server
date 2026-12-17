use super::{
    devices::{DeviceStrike, impact_strikes},
    parameters::BattleParameters,
};
use glam::Vec3;
use wot_shared_kernel::Device;

pub(crate) fn damage(descent_mps: f32, maximum_hp: i16, parameters: &BattleParameters) -> u16 {
    let excess = (f64::from(descent_mps).powi(2)
        - f64::from(parameters.fall_safe_speed_mps).powi(2))
    .max(0.0);
    (excess * f64::from(parameters.fall_damage_scale) * f64::from(maximum_hp) / 100.0).round()
        as u16
}

pub(crate) fn contact_module(point: Vec3, outward: Vec3, turret: bool) -> Device {
    let normal = outward.abs();
    if turret || outward.y > normal.x.max(normal.z) {
        Device::Gun
    } else if -outward.z > normal.x.max(normal.y) {
        Device::Engine
    } else if point.x < 0.0 {
        Device::TrackLeft
    } else {
        Device::TrackRight
    }
}

pub(crate) fn critical_strikes(
    hp: u16,
    maximum_hp: i16,
    module: Device,
    parameters: &BattleParameters,
    nearest_crew: impl FnOnce() -> Option<Device>,
) -> [Option<DeviceStrike>; 2] {
    impact_strikes(
        (hp, hp),
        maximum_hp,
        module,
        if module == Device::Gun { 2 } else { 0 },
        parameters.fall_module_damage_multiplier,
        parameters.fall_crew_injury_threshold_percent,
        nearest_crew,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn rear_and_side_landings_select_the_contact_module() {
        let driver = Actor::named("Driver").who_can(contact_module);
        assert_eq!(
            driver.asks(|contact| contact(Vec3::X, Vec3::NEG_Z, false)),
            Device::Engine
        );
        assert_eq!(
            driver.asks(|contact| contact(Vec3::NEG_X, Vec3::NEG_X, false)),
            Device::TrackLeft
        );
        assert_eq!(
            driver.asks(|contact| contact(Vec3::X, Vec3::X, false)),
            Device::TrackRight
        );
    }

    #[test]
    fn module_damage_and_crew_injury_can_be_tuned_independently() {
        let mut driver = Actor::named("Driver").who_can(BattleParameters {
            fall_module_damage_multiplier: 0.0,
            ..Default::default()
        });
        let crew = || Some(Device::Crew(1));
        let [module, injury] =
            driver.asks(|settings| critical_strikes(30, 100, Device::Engine, settings, crew));
        assert!(module.is_none());
        assert_eq!(injury.unwrap().device, Device::Crew(1));

        driver.attempts_to(|settings| settings.fall_module_damage_multiplier = 2.0);
        driver.attempts_to(|settings| settings.fall_crew_injury_threshold_percent = 50.0);
        let [module, injury] =
            driver.asks(|settings| critical_strikes(30, 100, Device::Engine, settings, crew));
        assert_eq!(module.unwrap().damage, 60);
        assert!(injury.is_none());
    }
}
