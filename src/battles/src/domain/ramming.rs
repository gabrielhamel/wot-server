use super::devices::{DeviceStrike, impact_strikes};
use super::parameters::BattleParameters;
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
    pub suspension_hp: [u16; 2],
    pub energy_kilojoules: f32,
}

pub(crate) fn pressure(
    impulse_kns: f32,
    modifiers: [RammingModifiers; 2],
    parameters: &BattleParameters,
) -> RammingDamage {
    let damage = f64::from(impulse_kns) * f64::from(parameters.pressure_damage_per_kns);
    RammingDamage {
        hp: [damage.round() as u16; 2],
        suspension_hp: modifiers.map(|vehicle| {
            (damage * f64::from(vehicle.suspension_damage_received_factor)).round() as u16
        }),
        energy_kilojoules: 0.0,
    }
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
    let incoming = |receiver: RammingVehicle, other: RammingVehicle| {
        let kinetic_hp = kinetic_kj_per_kg
            * f64::from(other.mass_kg)
            * f64::from(parameters.ramming_damage_per_kilojoule);
        let absorbed_hp = f64::from(receiver.armor_mm)
            * f64::from(parameters.ramming_armor_absorption_per_mm)
            * f64::from(receiver.modifiers.armor_protection_factor);
        let damage =
            (kinetic_hp - absorbed_hp).max(0.0) * f64::from(other.modifiers.damage_dealt_factor);
        [
            receiver.modifiers.damage_received_factor,
            receiver.modifiers.suspension_damage_received_factor,
        ]
        .map(|factor| (damage * f64::from(factor)).round() as u16)
    };
    let [first_hp, first_suspension] = incoming(first, second);
    let [second_hp, second_suspension] = incoming(second, first);
    RammingDamage {
        hp: [first_hp, second_hp],
        suspension_hp: [first_suspension, second_suspension],
        energy_kilojoules: (combined_mass * kinetic_kj_per_kg).min(f64::from(f32::MAX)) as f32,
    }
}

pub(crate) fn critical_strikes(
    (hp, suspension_hp): (u16, u16),
    maximum_hp: i16,
    point: Vec3,
    normal: Vec3,
    turret: bool,
    nearest_crew: impl FnOnce() -> Option<Device>,
    parameters: &BattleParameters,
) -> [Option<DeviceStrike>; 2] {
    let module = if turret {
        Device::Gun
    } else if normal.z < 0.0 && normal.z.abs() > normal.x.abs().max(normal.y.abs()) {
        Device::Engine
    } else if point.x < 0.0 {
        Device::TrackLeft
    } else {
        Device::TrackRight
    };
    let module_hp = if matches!(module, Device::TrackLeft | Device::TrackRight) {
        suspension_hp
    } else {
        hp
    };
    impact_strikes(
        (hp, module_hp),
        maximum_hp,
        module,
        if turret { 2 } else { 0 },
        parameters.ramming_module_damage_multiplier,
        parameters.ramming_crew_injury_threshold_percent,
        nearest_crew,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    fn vehicle(mass_kg: f32, armor_mm: f32) -> RammingVehicle {
        RammingVehicle {
            mass_kg,
            armor_mm,
            modifiers: RammingModifiers::default(),
        }
    }

    fn driver_with(settings: BattleParameters) -> Actor<BattleParameters> {
        Actor::named("Driver").who_can(settings)
    }

    fn collision_at(
        speed: f32,
        vehicles: [RammingVehicle; 2],
    ) -> impl FnOnce(&BattleParameters) -> RammingDamage {
        move |settings| resolve(speed, vehicles, settings)
    }

    #[test]
    fn supported_weight_costs_equal_hull_hp_and_uses_each_suspension_factor() {
        let driver = Actor::named("Driver").who_can([
            RammingModifiers::default(),
            RammingModifiers {
                damage_received_factor: 0.75,
                suspension_damage_received_factor: 0.5,
                ..Default::default()
            },
        ]);
        let parameters = BattleParameters::default();
        let damage = driver.asks(|modifiers| pressure(40.0, *modifiers, &parameters));
        assert_eq!(damage.hp, [20, 20]);
        assert_eq!(damage.suspension_hp, [20, 10]);
        let disabled = BattleParameters {
            pressure_damage_per_kns: 0.0,
            ..parameters
        };
        assert_eq!(
            driver
                .asks(|modifiers| pressure(40.0, *modifiers, &disabled))
                .hp,
            [0; 2]
        );
        assert_eq!(
            driver
                .asks(|modifiers| pressure(f32::MAX, *modifiers, &parameters))
                .hp,
            [u16::MAX; 2]
        );
    }

    #[test]
    fn opposite_mass_share_and_squared_approach_speed() {
        let pair = [vehicle(75_000.0, 0.0), vehicle(25_000.0, 0.0)];
        let driver = driver_with(BattleParameters::default());
        let impact = driver.asks(collision_at(10.0, pair));
        assert_eq!(impact.energy_kilojoules, 5000.0);
        assert_eq!(impact.hp, [125, 375]);
        assert_eq!(driver.asks(collision_at(20.0, pair)).hp, [500, 1500]);
        assert_eq!(
            driver.asks(collision_at(10.0, [pair[1], pair[0]])).hp,
            [375, 125]
        );
    }

    #[test]
    fn local_armor_and_liner_can_absorb_all_incoming_hp() {
        let pair = [vehicle(30_000.0, 100.0), vehicle(30_000.0, 30.0)];
        let driver = driver_with(BattleParameters::default());
        assert_eq!(driver.asks(collision_at(10.0, pair)).hp, [40, 117]);
        let mut equipped = pair;
        equipped[0].modifiers.armor_protection_factor = 1.5;
        assert_eq!(driver.asks(collision_at(10.0, equipped)).hp, [0, 117]);
    }

    #[test]
    fn controlled_impact_modifies_its_owner_in_both_directions() {
        let driver = driver_with(BattleParameters::default());
        let mut pair = [vehicle(30_000.0, 0.0); 2];
        pair[0].modifiers.damage_dealt_factor = 1.2;
        pair[0].modifiers.damage_received_factor = 0.75;
        pair[0].modifiers.suspension_damage_received_factor = 0.5;
        assert_eq!(
            driver.asks(collision_at(10.0, pair)).suspension_hp,
            [75, 180]
        );
        assert_eq!(driver.asks(collision_at(10.0, pair)).hp, [113, 180]);
    }

    #[test]
    fn only_closing_vehicles_with_valid_mass_can_take_damage() {
        let pair = [vehicle(30_000.0, 0.0); 2];
        let driver = driver_with(BattleParameters::default());
        for speed in [-1.0, 0.0, f32::NAN, f32::INFINITY] {
            let impact = driver.asks(collision_at(speed, pair));
            assert_eq!((impact.hp, impact.energy_kilojoules), ([0; 2], 0.0));
        }
        for mass in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(
                driver
                    .asks(collision_at(10.0, [vehicle(mass, 0.0), pair[1]]))
                    .hp,
                [0; 2]
            );
        }
    }

    #[test]
    fn tuning_zero_disables_hp_and_extremes_stay_representable() {
        let pair = [vehicle(f32::MAX, 0.0); 2];
        let mut driver = Actor::named("Driver").who_can(BattleParameters {
            ramming_damage_per_kilojoule: 0.0,
            ..BattleParameters::default()
        });
        assert_eq!(driver.asks(collision_at(f32::MAX, pair)).hp, [0; 2]);
        driver.attempts_to(|settings| settings.ramming_damage_per_kilojoule = f32::MAX);
        let impact = driver.asks(collision_at(f32::MAX, pair));
        assert_eq!(impact.hp, [u16::MAX; 2]);
        assert_eq!(impact.energy_kilojoules, f32::MAX);
    }
}
