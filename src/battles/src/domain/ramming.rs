use super::parameters::BattleParameters;
use super::{armor::ImpactSegment, devices::DeviceStrike};
use glam::Vec3;
use wot_shared_kernel::Device;
use wot_shared_kernel::RammingModifiers;

#[derive(Clone, Copy)]
pub(crate) struct RammingVehicle {
    pub mass_kg: f32,
    pub armor_mm: f32,
    pub modifiers: RammingModifiers,
}

#[derive(Default)]
pub(crate) struct RammingDamage {
    pub hp: [u16; 2],
    pub energy_kilojoules: f32,
}

pub(crate) fn resolve(
    approach_speed_mps: f32,
    vehicles: [RammingVehicle; 2],
    parameters: &BattleParameters,
) -> RammingDamage {
    if !approach_speed_mps.is_finite()
        || approach_speed_mps <= 0.0
        || vehicles
            .iter()
            .any(|vehicle| !vehicle.mass_kg.is_finite() || vehicle.mass_kg <= 0.0)
    {
        return RammingDamage::default();
    }
    let [first, second] = vehicles;
    let kinetic_kj_per_kg = 0.5 * f64::from(approach_speed_mps).powi(2) / 1000.0;
    let combined_mass = f64::from(first.mass_kg) + f64::from(second.mass_kg);
    let incoming_hp = |receiver: RammingVehicle, other: RammingVehicle| {
        let kinetic_hp = kinetic_kj_per_kg
            * f64::from(other.mass_kg)
            * f64::from(parameters.ramming_damage_per_kilojoule);
        let absorbed_hp = f64::from(receiver.armor_mm)
            * f64::from(parameters.ramming_armor_absorption_per_mm)
            * f64::from(receiver.modifiers.armor_protection_factor);
        let damage = (kinetic_hp - absorbed_hp).max(0.0)
            * f64::from(other.modifiers.damage_dealt_factor)
            * f64::from(receiver.modifiers.damage_received_factor);
        damage.round().clamp(0.0, f64::from(u16::MAX)) as u16
    };
    RammingDamage {
        hp: [incoming_hp(first, second), incoming_hp(second, first)],
        energy_kilojoules: (combined_mass * kinetic_kj_per_kg).min(f64::from(f32::MAX)) as f32,
    }
}

pub(crate) fn critical_strikes(
    hp: u16,
    maximum_hp: i16,
    point: Vec3,
    normal: Vec3,
    turret: bool,
    nearest_crew: impl FnOnce() -> Option<Device>,
    parameters: &BattleParameters,
) -> [Option<DeviceStrike>; 2] {
    if hp == 0 {
        return [None; 2];
    }
    let module = if turret {
        Device::Gun
    } else if normal.z < 0.0 && normal.z.abs() > normal.x.abs().max(normal.y.abs()) {
        Device::Engine
    } else if point.x < 0.0 {
        Device::TrackLeft
    } else {
        Device::TrackRight
    };
    let strike = |device, damage| DeviceStrike {
        device,
        damage,
        can_ignite_engine: false,
        health: None,
        impact: ImpactSegment {
            part: if turret { 2 } else { 0 },
            start: [0; 3],
            end: [0; 3],
        },
    };
    let module_damage =
        (f64::from(hp) * f64::from(parameters.ramming_module_damage_multiplier)).round() as u16;
    let crew_threshold =
        f64::from(maximum_hp) * f64::from(parameters.ramming_crew_injury_threshold_percent) / 100.0;
    [
        (module_damage > 0).then(|| strike(module, module_damage)),
        (f64::from(hp) >= crew_threshold)
            .then(nearest_crew)
            .flatten()
            .map(|device| strike(device, 1)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vehicle(mass_kg: f32, armor_mm: f32) -> RammingVehicle {
        RammingVehicle {
            mass_kg,
            armor_mm,
            modifiers: RammingModifiers::default(),
        }
    }

    #[test]
    fn opposite_mass_share_and_squared_approach_speed() {
        let pair = [vehicle(75_000.0, 0.0), vehicle(25_000.0, 0.0)];
        let parameters = BattleParameters::default();
        let impact = resolve(10.0, pair, &parameters);
        assert_eq!(impact.energy_kilojoules, 5000.0);
        assert_eq!(impact.hp, [125, 375]);
        assert_eq!(resolve(20.0, pair, &parameters).hp, [500, 1500]);
        assert_eq!(
            resolve(10.0, [pair[1], pair[0]], &parameters).hp,
            [375, 125]
        );
    }

    #[test]
    fn local_armor_and_liner_can_absorb_all_incoming_hp() {
        let pair = [vehicle(30_000.0, 100.0), vehicle(30_000.0, 30.0)];
        let parameters = BattleParameters::default();
        assert_eq!(resolve(10.0, pair, &parameters).hp, [40, 117]);
        let mut equipped = pair;
        equipped[0].modifiers.armor_protection_factor = 1.5;
        assert_eq!(resolve(10.0, equipped, &parameters).hp, [0, 117]);
    }

    #[test]
    fn controlled_impact_modifies_its_owner_in_both_directions() {
        let mut pair = [vehicle(30_000.0, 0.0); 2];
        pair[0].modifiers.damage_dealt_factor = 1.2;
        pair[0].modifiers.damage_received_factor = 0.75;
        assert_eq!(
            resolve(10.0, pair, &BattleParameters::default()).hp,
            [113, 180]
        );
    }

    #[test]
    fn only_closing_vehicles_with_valid_mass_can_take_damage() {
        let pair = [vehicle(30_000.0, 0.0); 2];
        let parameters = BattleParameters::default();
        for speed in [-1.0, 0.0, f32::NAN, f32::INFINITY] {
            let impact = resolve(speed, pair, &parameters);
            assert_eq!((impact.hp, impact.energy_kilojoules), ([0; 2], 0.0));
        }
        for mass in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(
                resolve(10.0, [vehicle(mass, 0.0), pair[1]], &parameters).hp,
                [0; 2]
            );
        }
    }

    #[test]
    fn tuning_zero_disables_hp_and_extremes_stay_representable() {
        let pair = [vehicle(f32::MAX, 0.0); 2];
        let mut parameters = BattleParameters {
            ramming_damage_per_kilojoule: 0.0,
            ..BattleParameters::default()
        };
        assert_eq!(resolve(f32::MAX, pair, &parameters).hp, [0; 2]);
        parameters.ramming_damage_per_kilojoule = f32::MAX;
        let impact = resolve(f32::MAX, pair, &parameters);
        assert_eq!(impact.hp, [u16::MAX; 2]);
        assert_eq!(impact.energy_kilojoules, f32::MAX);
    }
}
