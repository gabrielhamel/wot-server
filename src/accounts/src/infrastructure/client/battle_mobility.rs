mod spotting;
use super::{CatalogVehicle, account::Vehicle, equipment::words, items::IntCompactDescr};
use crate::{CrewMember, CrewRoster, MAX_EFFICIENCY_XP, ModuleLoadout, perk_role};
use anyhow::Result;
pub(super) use spotting::level_values;
use std::collections::{BTreeMap, BTreeSet};
use wot_resources::ResourceBundle;
use wot_resources::catalog::ArtefactFamily;
use wot_resources::pxml::Element;
use wot_shared_kernel::{Device, VehiclePerformance};

const DRIVER: u8 = 3;
const GUNNER: u8 = 4;
const REPAIRS: u8 = 6;
const FULL_CREW_REPAIRS_BONUS: f32 = 0.8;
const BROTHERS_IN_ARMS: u8 = 9;
const CLUTCH_BRAKING: u8 = 28;
const SMOOTH_RIDE: u8 = 29;
const OFF_ROAD_DRIVING: u8 = 30;
const CONTROLLED_IMPACT: u8 = 31;
const ENGINEER: u8 = 33;
const SNAP_SHOT: u8 = 39;

pub(super) struct BattleCrew<'a> {
    pub roster: &'a CrewRoster,
    pub trained: BTreeSet<i64>,
}

pub(super) struct BattleMobility {
    devices: BTreeMap<u16, Item>,
    supplies: BTreeMap<u16, Item>,
    mobility_categories: BTreeSet<String>,
    crew_skills: CrewSkillMultipliers,
    vision_skills: wot_shared_kernel::SpottingPerks,
}

struct CrewSkillMultipliers {
    ramming_dealt: f32,
    ramming_received: f32,
    ramming_suspension_received: f32,
    smooth_ride: f32,
    snap_shot: f32,
}

impl CrewSkillMultipliers {
    fn load(fs: &ResourceBundle) -> Result<Self> {
        let [
            ramming_dealt,
            ramming_received,
            ramming_suspension_received,
            smooth_ride,
            snap_shot,
        ] = fs
            .crew_skill_multipliers([
                ("driver_rammingMaster", "damageEnemiesByRamming"),
                ("driver_rammingMaster", "vehicleRamDamageResistance"),
                ("driver_rammingMaster", "vehicleRamChassisDamageResistance"),
                (
                    "driver_smoothDriving",
                    "vehicleGunShotDispersionChassisMovement",
                ),
                (
                    "gunner_smoothTurret",
                    "vehicleGunShotDispersionTurretRotation",
                ),
            ])?
            .unwrap_or([1.2, 0.75, 0.5, 1.0, 1.0]);
        Ok(Self {
            ramming_dealt,
            ramming_received,
            ramming_suspension_received,
            smooth_ride,
            snap_shot,
        })
    }
}

struct Item {
    name: String,
    vision: spotting::VisionEquipment,
    categories: BTreeSet<String>,
    weight: f32,
    base: Modifiers,
    matching_slot: Modifiers,
}

#[derive(Clone, Copy)]
struct Modifiers {
    power: f32,
    forward_kmh: f32,
    reverse_kmh: f32,
    traverse: f32,
    turret_traverse: f32,
    aiming_time: f32,
    dispersion: f32,
    additive_dispersion: f32,
    turning_resistance: f32,
    rolling_friction: f32,
    crew_bonus: f32,
    health: f32,
    repair_speed: f32,
    chassis_repair_speed: f32,
    armor_protection: f32,
    crew_hit_chance_factor: f32,
}

impl Default for Modifiers {
    fn default() -> Self {
        Self {
            power: 1.0,
            forward_kmh: 0.0,
            reverse_kmh: 0.0,
            traverse: 1.0,
            turret_traverse: 1.0,
            aiming_time: 1.0,
            dispersion: 1.0,
            additive_dispersion: 1.0,
            turning_resistance: 1.0,
            rolling_friction: 1.0,
            crew_bonus: 0.0,
            health: 1.0,
            repair_speed: 1.0,
            chassis_repair_speed: 1.0,
            armor_protection: 1.0,
            crew_hit_chance_factor: 1.0,
        }
    }
}

impl Modifiers {
    fn combine(&mut self, other: Self) {
        self.power *= other.power;
        self.forward_kmh += other.forward_kmh;
        self.reverse_kmh += other.reverse_kmh;
        self.traverse *= other.traverse;
        self.turret_traverse *= other.turret_traverse;
        self.aiming_time *= other.aiming_time;
        self.dispersion *= other.dispersion;
        self.additive_dispersion *= other.additive_dispersion;
        self.turning_resistance *= other.turning_resistance;
        self.rolling_friction *= other.rolling_friction;
        self.crew_bonus += other.crew_bonus;
        self.health *= other.health;
        self.repair_speed *= other.repair_speed;
        self.chassis_repair_speed *= other.chassis_repair_speed;
        self.armor_protection *= other.armor_protection;
        self.crew_hit_chance_factor *= other.crew_hit_chance_factor;
    }
}

impl BattleMobility {
    pub(super) fn load(fs: &ResourceBundle) -> Result<Self> {
        let devices = fs.artefacts(ArtefactFamily::OptionalDevices)?;
        let supplies = fs.artefacts(ArtefactFamily::Equipment)?;
        let devices = read_items(&devices);
        let mobility_categories = devices
            .values()
            .filter(|item| item.name.starts_with("grousers_"))
            .flat_map(|item| item.categories.iter().cloned())
            .collect();
        Ok(Self {
            devices,
            supplies: read_items(&supplies),
            mobility_categories,
            crew_skills: CrewSkillMultipliers::load(fs)?,
            vision_skills: spotting::load_perks(fs)?,
        })
    }

    fn equipment_modifiers(&self, item: &Item, categories: &BTreeSet<String>) -> Modifiers {
        if categories.iter().any(|category| {
            item.categories.contains(category)
                || (item.categories.contains("mobility")
                    && self.mobility_categories.contains(category))
        }) {
            item.matching_slot
        } else {
            item.base
        }
    }

    pub(super) fn equipment_health_factors(&self, id: i32, catalog: &CatalogVehicle) -> Vec<f32> {
        let item = self.devices.get(&raw_id(id));
        catalog
            .supply_slots
            .optional_device_categories
            .iter()
            .map(|categories| {
                item.map_or(1.0, |item| {
                    self.equipment_modifiers(item, categories).health
                })
            })
            .collect()
    }

    pub(super) fn consumable_health_factor(&self, id: i32) -> f32 {
        self.supplies
            .get(&raw_id(id))
            .map_or(1.0, |item| item.base.health)
    }

    #[tracing::instrument(name = "accounts.battle_mobility", skip_all, fields(
        ddd.bounded_context.name = "accounts", input.inventory_id = inventory_id,
        input.mobility.equipment_count = vehicle.equipment.iter().filter(|&&id| id != 0).count(),
        input.mobility.consumable_count = vehicle.consumables.iter().filter(|&&id| id != 0).count(),
        input.mobility.directive_id = vehicle.directive,
        output.vehicle.health_factor = tracing::field::Empty,
        output.tracks.repair_speed_factor = tracing::field::Empty,
        output.ramming.damage_dealt_factor = tracing::field::Empty,
        output.ramming.damage_received_factor = tracing::field::Empty,
        output.ramming.suspension_damage_received_factor = tracing::field::Empty,
        output.ramming.armor_protection_factor = tracing::field::Empty,
        output.crew.hit_chance_factor = tracing::field::Empty,
        output.mobility.collision_bounds_available = performance.mobility.collision_bounds.is_some(),
        output.mobility.turret_bounds_available = performance.turret_bounds.is_some(),
        output.mobility.equipment_mass_kg = tracing::field::Empty,
        output.mobility.power_watts_per_kg = tracing::field::Empty,
        output.mobility.forward_speed_mps = tracing::field::Empty,
        output.mobility.reverse_speed_mps = tracing::field::Empty,
        output.mobility.hull_traverse_rad_per_second = tracing::field::Empty,
        output.gun.aiming_time_seconds = tracing::field::Empty,
        output.gun.dispersion_movement = tracing::field::Empty,
        output.gun.dispersion_hull_rotation = tracing::field::Empty,
        output.gun.dispersion_turret_rotation = tracing::field::Empty,
        output.gun.dispersion_multiplier = tracing::field::Empty,
        output.gun.dispersion_additive_multiplier = tracing::field::Empty,
    ))]
    pub(super) fn apply(
        &self,
        performance: &mut VehiclePerformance,
        vehicle: &Vehicle,
        catalog: &CatalogVehicle,
        crew: Option<&BattleCrew<'_>>,
        inventory_id: i64,
        loadout: &ModuleLoadout,
    ) -> f32 {
        let mut modifiers = Modifiers::default();
        let mut equipment_mass = 0.0;
        let mut turbocharger = false;
        let mut ventilation = false;
        for (&id, categories) in vehicle
            .equipment
            .iter()
            .zip(&catalog.supply_slots.optional_device_categories)
        {
            if id == 0 {
                continue;
            }
            let Some(item) = self.devices.get(&raw_id(id)) else {
                continue;
            };
            equipment_mass += item.weight;
            turbocharger |= item.name.to_ascii_lowercase().contains("turbocharger");
            ventilation |= item.name.to_ascii_lowercase().contains("ventilation");
            modifiers.combine(self.equipment_modifiers(item, categories));
        }
        for &id in vehicle.consumables.iter().filter(|&&id| id != 0) {
            if let Some(item) = self.supplies.get(&raw_id(id)) {
                modifiers.combine(item.base);
            }
        }
        if let Some(item) = vehicle
            .directive
            .and_then(|id| self.supplies.get(&raw_id(id)))
        {
            match item.name.as_str() {
                "turbochargerBattleBooster" if turbocharger => modifiers.power *= item.base.power,
                "improvedVentilationBattleBooster" if ventilation => {
                    modifiers.crew_bonus += item.base.crew_bonus
                }
                _ => {}
            }
        }
        if let Some(spotting) = &mut performance.spotting {
            performance.spotting_crew = self.apply_vision(
                spotting,
                vehicle,
                catalog,
                crew,
                inventory_id,
                modifiers.crew_bonus,
            );
        }
        let mass_factor = catalog
            .modules
            .rules
            .loadout_weight(loadout)
            .map_or(1.0, |mass| {
                if mass.is_finite() && mass > 0.0 {
                    mass / (mass + equipment_mass)
                } else {
                    1.0
                }
            });
        let mobility = &mut performance.mobility;
        mobility.mass_kg += equipment_mass;
        let power_factor = modifiers.power * mass_factor;
        mobility.power_per_kg *= power_factor;
        performance.hull_traverse *= power_factor * modifiers.traverse;
        mobility.turning_resistance *= modifiers.turning_resistance;
        mobility.rolling_friction = mobility
            .rolling_friction
            .map(|v| v * modifiers.rolling_friction);
        performance.forward_speed += modifiers.forward_kmh / 3.6;
        performance.reverse_speed += modifiers.reverse_kmh / 3.6;
        performance.gun.turret_traverse *= modifiers.turret_traverse;
        performance.gun.aiming_time *= modifiers.aiming_time;
        performance.gun.dispersion_multiplier *= modifiers.dispersion;
        performance.gun.dispersion_additive_multiplier *= modifiers.additive_dispersion;

        let mut repair_speed = modifiers.repair_speed * modifiers.chassis_repair_speed;
        performance.ramming.armor_protection_factor = modifiers.armor_protection;
        performance.crew_hit_chance_factor = modifiers.crew_hit_chance_factor;
        if let Some(roster) = crew.map(|crew| crew.roster) {
            let seats = roster.seats(inventory_id, catalog.crew_roles.len());
            let members = seats.iter().map(|id| {
                id.and_then(|id| roster.members.get(&id))
                    .filter(|member| member.dismissed_at.is_none())
            });
            let brothers = members
                .clone()
                .flatten()
                .map(|member| perk(member, BROTHERS_IN_ARMS, 1))
                .sum::<f32>()
                / catalog.crew_roles.len().max(1) as f32;
            let crew_bonus = (modifiers.crew_bonus + 5.0 * brothers) / 100.0;
            let repairs = members
                .clone()
                .flatten()
                .map(|member| perk(member, REPAIRS, member.role))
                .sum::<f32>()
                / seats.len().max(1) as f32;
            repair_speed *= 1.0 + FULL_CREW_REPAIRS_BONUS * repairs * (1.0 + crew_bonus);
            let gunners = catalog
                .crew_roles
                .iter()
                .zip(members.clone())
                .filter(|(roles, _)| roles.contains(&GUNNER));
            let gunner_count = gunners.clone().count().max(1);
            let snap_shot = gunners
                .filter_map(|(roles, member)| Some(perk(member?, SNAP_SHOT, *roles.first()?)))
                .sum::<f32>()
                / gunner_count as f32;
            performance.gun.dispersion_turret_rotation *=
                1.0 + (self.crew_skills.snap_shot - 1.0) * snap_shot;
            if let Some((role, driver)) =
                catalog
                    .crew_roles
                    .iter()
                    .zip(members)
                    .find_map(|(roles, member)| {
                        let primary = *roles.first()?;
                        roles.contains(&DRIVER).then_some((primary, member?))
                    })
            {
                mobility.terrain_resistance = mobility
                    .terrain_resistance
                    .map(|value| value / (1.0 + 0.43 * crew_bonus));
                performance.hull_traverse *= 1.0 + 0.05 * perk(driver, CLUTCH_BRAKING, role);
                let training = perk(driver, CONTROLLED_IMPACT, role);
                performance.ramming.damage_dealt_factor =
                    1.0 + (self.crew_skills.ramming_dealt - 1.0) * training;
                performance.ramming.damage_received_factor =
                    1.0 + (self.crew_skills.ramming_received - 1.0) * training;
                performance.ramming.suspension_damage_received_factor =
                    1.0 + (self.crew_skills.ramming_suspension_received - 1.0) * training;
                mobility.dispersion_movement *=
                    1.0 + (self.crew_skills.smooth_ride - 1.0) * perk(driver, SMOOTH_RIDE, role);
                let engineer_kmh = perk(driver, ENGINEER, role);
                performance.forward_speed += engineer_kmh / 3.6;
                performance.reverse_speed += engineer_kmh / 3.6;
                let off_road = perk(driver, OFF_ROAD_DRIVING, role);
                let [hard, medium, soft] = &mut mobility.terrain_resistance;
                *medium -= (*medium - *hard).max(0.0) * (0.05 * off_road);
                *soft -= (*soft - *medium).max(0.0) * off_road;
            }
        }
        for track in [Device::TrackLeft, Device::TrackRight] {
            if let Some(health) = performance.device_health.get_mut(&track) {
                health.repair_seconds = (health.repair_seconds / repair_speed).clamp(0.1, 120.0);
            }
        }
        let span = tracing::Span::current();
        span.record(
            "output.gun.aiming_time_seconds",
            performance.gun.aiming_time,
        );
        span.record(
            "output.gun.dispersion_movement",
            mobility.dispersion_movement,
        );
        span.record(
            "output.gun.dispersion_hull_rotation",
            mobility.dispersion_rotation,
        );
        span.record(
            "output.gun.dispersion_turret_rotation",
            performance.gun.dispersion_turret_rotation,
        );
        span.record(
            "output.gun.dispersion_multiplier",
            performance.gun.dispersion_multiplier,
        );
        span.record(
            "output.gun.dispersion_additive_multiplier",
            performance.gun.dispersion_additive_multiplier,
        );
        span.record("output.tracks.repair_speed_factor", repair_speed);
        span.record(
            "output.ramming.damage_dealt_factor",
            performance.ramming.damage_dealt_factor,
        );
        span.record(
            "output.ramming.damage_received_factor",
            performance.ramming.damage_received_factor,
        );
        span.record(
            "output.ramming.suspension_damage_received_factor",
            performance.ramming.suspension_damage_received_factor,
        );
        span.record(
            "output.ramming.armor_protection_factor",
            performance.ramming.armor_protection_factor,
        );
        span.record(
            "output.crew.hit_chance_factor",
            performance.crew_hit_chance_factor,
        );
        span.record("output.mobility.equipment_mass_kg", equipment_mass);
        span.record("output.mobility.power_watts_per_kg", mobility.power_per_kg);
        span.record(
            "output.mobility.forward_speed_mps",
            performance.forward_speed,
        );
        span.record(
            "output.mobility.reverse_speed_mps",
            performance.reverse_speed,
        );
        span.record(
            "output.mobility.hull_traverse_rad_per_second",
            performance.hull_traverse,
        );
        span.record("output.vehicle.health_factor", modifiers.health);
        modifiers.health
    }
}

fn perk(member: &CrewMember, perk: u8, seat_role: u8) -> f32 {
    let training = &member.training;
    let level = if perk_role(perk).is_some_and(|role| role.is_none_or(|role| role == seat_role)) {
        training
            .perks
            .iter()
            .position(|&id| id == perk)
            .map_or(0.0, |index| {
                if index + 1 == training.perks.len() {
                    f32::from(training.last_perk_level.min(100)) / 100.0
                } else {
                    1.0
                }
            })
    } else if let Some(index) = training.bonus_perks.iter().position(|&id| id == perk) {
        // Bonus perks acquire one percent of training per two percent of major perk training.
        let major_progress = training.perks.len().saturating_sub(1) as f32
            + f32::from(training.last_perk_level.min(100)) / 100.0;
        (major_progress * 0.5 - index as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    level * training.efficiency_xp.min(MAX_EFFICIENCY_XP) as f32 / MAX_EFFICIENCY_XP as f32
}

fn raw_id(id: i32) -> u16 {
    IntCompactDescr::from_int(i64::from(id)).id
}

fn read_items(definitions: &Element) -> BTreeMap<u16, Item> {
    definitions
        .iter_child_elements()
        .filter_map(|(name, item)| {
            if words(item, "tags").contains("trigger") {
                return None;
            }
            let id = u16::try_from(item.get_child_integer("id")?).ok()?;
            let script = item.get_child_element("script");
            let weight = script
                .and_then(|s| s.get_child_float("weight"))
                .filter(|v| (0.0..=10_000.0).contains(v))
                .unwrap_or(0.0);
            Some((
                id,
                Item {
                    name: name.to_owned(),
                    vision: spotting::VisionEquipment::read(item),
                    categories: words(item, "categories"),
                    weight,
                    base: read_modifiers(item, false),
                    matching_slot: read_modifiers(item, true),
                },
            ))
        })
        .collect()
}

fn read_modifiers(item: &Element, specialized: bool) -> Modifiers {
    let mut modifiers = Modifiers::default();
    if let Some(kpi) = item.get_child_element("kpi") {
        for (operation, stat) in kpi.iter_child_elements() {
            let Some(name) = stat.get_child_string("name") else {
                continue;
            };
            let value = specialized
                .then(|| stat.get_child_float("specValue"))
                .flatten()
                .or_else(|| stat.get_child_float("value"));
            let Some(value) = value.filter(|v| (0.01..=30.0).contains(v)) else {
                continue;
            };
            match (operation, name) {
                ("mul", "vehicleEnginePower") => modifiers.power *= value,
                ("add", "vehicleForwardMaxSpeed") => modifiers.forward_kmh += value,
                ("add", "vehicleBackwardMaxSpeed") => modifiers.reverse_kmh += value,
                ("mul", "vehicleAllGroundRotationSpeed") => modifiers.traverse *= value,
                ("mul", "vehicleTurretRotationSpeed" | "vehicleTurretOrCuttingRotationSpeed") => {
                    modifiers.turret_traverse *= value
                }
                ("mul", "crewLevel") => modifiers.crew_bonus += (value - 1.0) * 100.0,
                ("mul", "vehicleRepairSpeed") => modifiers.repair_speed *= value,
                ("mul", "vehicleChassisRepairSpeed") => modifiers.chassis_repair_speed *= value,
                _ => {}
            }
        }
    }
    if let Some(script) = item.get_child_element("script") {
        let factor = |field| {
            let values = script.get_child_value(field)?;
            let level = usize::from(specialized);
            let value = values
                .as_vec2()
                .map(|pair| pair.to_array()[level])
                .or_else(|| values.as_float())?;
            (0.01..=3.0).contains(&value).then_some(value)
        };
        // Rotation equipment uses the script's chassis modifier even where the KPI is UI-only.
        modifiers.traverse = factor("trackRotateSpeedFactor").unwrap_or(modifiers.traverse);
        modifiers.turning_resistance = factor("rotationFactor").unwrap_or(1.0);
        modifiers.rolling_friction = factor("rollingFrictionFactor").unwrap_or(1.0);
        let attribute_multiplier = |attribute| {
            script
                .get_child_element("factors")
                .and_then(|factors| {
                    factors.iter_child_elements().find_map(|(_, factor)| {
                        if factor.get_child_string("attribute")?.trim() != attribute
                            || factor.get_child_string("type")?.trim() != "mul"
                        {
                            return None;
                        }
                        let value = factor.get_child("valueByLevel")?;
                        let value = value
                            .as_vec2()
                            .map(|pair| pair.to_array()[usize::from(specialized)])
                            .or_else(|| value.as_float())?;
                        (0.01..=3.0).contains(&value).then_some(value)
                    })
                })
                .unwrap_or(1.0)
        };
        modifiers.health = attribute_multiplier("miscAttrs/healthFactor");
        modifiers.aiming_time = attribute_multiplier("miscAttrs/gunAimingTimeFactor");
        modifiers.dispersion = attribute_multiplier("miscAttrs/multShotDispersionFactor");
        modifiers.additive_dispersion =
            attribute_multiplier("miscAttrs/additiveShotDispersionFactor");
        modifiers.armor_protection =
            attribute_multiplier("miscAttrs/antifragmentationLiningFactor");
        modifiers.crew_hit_chance_factor = attribute_multiplier("miscAttrs/crewChanceToHitFactor");
    }
    modifiers
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AccountSnapshot, Balances, CrewPassport, CrewSeat, CrewTraining, OwnedVehicle};
    use std::path::Path;

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn spotting_uses_the_mounted_su_152_gun_and_client_geometry() {
        let root = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(Path::new(&root)).unwrap();
        let catalog = super::super::GarageCatalog::load(resources, &[]).unwrap();
        let vehicle = catalog.vehicle("ussr:R18_SU-152").unwrap();
        let spotting = vehicle
            .modules
            .battle_performance(&vehicle.modules.rules.stock)
            .unwrap()
            .spotting
            .unwrap();
        assert!(spotting.view_range > 0.0 && spotting.radio_range > 0.0);
        assert!(spotting.hull_bounds[0].cmplt(spotting.hull_bounds[1]).all());
        let mut multipliers = Vec::new();
        for (&id, module) in &vehicle.modules.rules.modules {
            if module.kind == crate::ModuleKind::Gun {
                let mut loadout = vehicle.modules.rules.stock.clone();
                loadout.insert(crate::ModuleKind::Gun, id);
                let equipped = vehicle
                    .modules
                    .battle_performance(&loadout)
                    .unwrap()
                    .spotting
                    .unwrap();
                multipliers.push(equipped.firing_multiplier);
            }
        }
        multipliers.sort_by(f32::total_cmp);
        assert_eq!(multipliers, [0.143, 0.19, 0.2]);
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with an extracted client bundle"]
    fn launch_applies_optics_binoculars_net_crew_and_seasonal_hull_camouflage() {
        let root = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let catalog =
            super::super::GarageCatalog::load(ResourceBundle::open(Path::new(&root)).unwrap(), &[])
                .unwrap();
        let key = "germany:G103_RU_251";
        let vehicle = catalog.vehicle(key).unwrap();
        let mut snapshot = AccountSnapshot {
            id: 2,
            display_name: "Scout".into(),
            revision: 1,
            balances: Default::default(),
            crew: None,
            vehicles: vec![OwnedVehicle {
                inventory_id: 1,
                catalog_key: key.to_owned(),
                ammunition: None,
                has_crew: true,
            }],
            depot_shells: Default::default(),
            progression: Default::default(),
            settings: Default::default(),
        };
        let project = |snapshot: &AccountSnapshot| {
            catalog
                .battle_vehicle(snapshot, 1)
                .unwrap()
                .unwrap()
                .performance
                .spotting
                .unwrap()
        };
        let stock = project(&snapshot);
        let definition = vehicle
            .modules
            .battle_performance(&vehicle.modules.rules.stock)
            .unwrap()
            .spotting
            .unwrap();
        assert!((stock.still_concealment - 0.57 * definition.still_concealment).abs() < 1e-5);
        let descriptor = |name| {
            let (&id, _) = catalog
                .battle_mobility
                .devices
                .iter()
                .find(|(_, d)| d.name == name)
                .unwrap();
            IntCompactDescr {
                id,
                item_type: super::super::items::item_type::OPTIONAL_DEVICE,
                nation: 15,
            }
            .to_int() as i32
        };
        let mut layout = [0; crate::MAX_EQUIPMENT_SLOTS];
        layout[..3].copy_from_slice(
            &[
                "coatedOptics_tier1",
                "stereoscope_tier1",
                "camouflageNet_tier2",
            ]
            .map(descriptor),
        );
        snapshot.progression.equipment.insert(1, layout);
        let optics = project(&snapshot);
        assert!(optics.view_range >= stock.view_range * 1.099);
        assert!((optics.modifiers.stationary_view_range - stock.view_range * 1.25).abs() < 1e-3);
        assert!((optics.modifiers.camouflage_net_bonus - 0.1).abs() < 1e-5);
        assert_eq!(
            (
                optics.modifiers.binocular_delay_seconds,
                optics.modifiers.net_delay_seconds
            ),
            (3.0, 3.0)
        );
        layout.swap(1, 2);
        snapshot.progression.equipment.insert(1, layout);
        let reordered = project(&snapshot);
        assert_eq!(
            reordered.modifiers.camouflage_net_bonus,
            optics.modifiers.camouflage_net_bonus
        );
        layout[..3].copy_from_slice(
            &[
                "commandersView",
                "improvedRadioCommunication",
                "additionalInvisibilityDevice_tier1",
            ]
            .map(descriptor),
        );
        snapshot.progression.equipment.insert(1, layout);
        let mut crew = catalog.crew_roster(&snapshot).unwrap();
        for member in crew.members.values_mut() {
            member.training.perks = vec![8];
            if member.role == 1 {
                member.training.perks.extend([17, 9]);
                member.training.bonus_perks = vec![62];
            }
            if member.role == 2 {
                member.training.perks.extend([54, 57, 58]);
            }
            member.training.last_perk_level = 100;
        }
        snapshot.crew = Some(crew);
        let camo = crate::Camouflage {
            id: 518,
            pattern_size: 1,
            palette: 0,
        };
        let seasons = snapshot.progression.cosmetics.outfits.entry(1).or_default();
        seasons
            .entry(crate::OutfitSeason::Summer)
            .or_default()
            .camouflage
            .insert(crate::VehicleSurface::Hull, camo);
        seasons
            .entry(crate::OutfitSeason::Winter)
            .or_default()
            .camouflage
            .insert(crate::VehicleSurface::Turret, camo);
        let fitted = project(&snapshot);
        assert!(fitted.view_range > stock.view_range);
        assert!(fitted.still_concealment > stock.still_concealment);
        assert!(
            fitted.modifiers.moving_target_factor < 1.0 && fitted.modifiers.foliage_factor < 1.0
        );
        assert!(
            fitted.modifiers.enemy_spotted_seconds >= 1.5
                && fitted.modifiers.own_spotted_seconds <= -1.5
        );
        assert!(fitted.modifiers.static_concealment_bonus > 0.0);
        assert!(fitted.modifiers.threat_search_view_bonus > 0.0);
        let prepared = catalog
            .battle_vehicle(&snapshot, 1)
            .unwrap()
            .unwrap()
            .performance;
        let crew = prepared.spotting_crew.as_ref().unwrap();
        let commander = fitted.modifiers.commander_material.unwrap();
        let injured = crew.effective_profile(|id| id == commander, false);
        assert!(injured.view_range < fitted.view_range && injured.radio_range < fitted.radio_range);
        assert!(injured.still_concealment < fitted.still_concealment);
        assert_eq!(injured.modifiers.threat_search_view_bonus, 0.0);
        assert_eq!(
            fitted.modifiers.seasonal_camouflage,
            [0.0, vehicle.modules.camouflage_bonus, 0.0]
        );
        let mut dual_radio = (**crew).clone();
        let second_radio = dual_radio
            .seats
            .iter_mut()
            .find(|seat| !seat.commander)
            .unwrap();
        second_radio.radio_operator = true;
        let second_material = second_radio.material.unwrap();
        let shared_role = dual_radio.effective_profile(|_| false, false);
        assert_eq!(
            shared_role.modifiers.threat_search_view_bonus,
            fitted.modifiers.threat_search_view_bonus / 2.0
        );
        let without_mentor = dual_radio.effective_profile(|id| id == second_material, false);
        dual_radio
            .seats
            .iter_mut()
            .find(|seat| seat.commander)
            .unwrap()
            .training
            .mentor = 1.0;
        let with_mentor = dual_radio.effective_profile(|id| id == second_material, false);
        assert!(with_mentor.radio_range > without_mentor.radio_range);
        assert!(with_mentor.radio_range < shared_role.radio_range);
        let transferred = snapshot
            .crew
            .as_mut()
            .unwrap()
            .members
            .values_mut()
            .find(|member| member.role == 1)
            .unwrap();
        transferred.specialization = catalog
            .vehicle("germany:G54_E-50")
            .unwrap()
            .template
            .descr
            .type_id;
        assert_eq!(project(&snapshot).modifiers.threat_search_view_bonus, 0.0);
        snapshot.progression.cosmetics.outfits.clear();
        snapshot
            .progression
            .cosmetics
            .outfits
            .entry(1)
            .or_default()
            .entry(crate::OutfitSeason::Common)
            .or_default()
            .style = Some(111);
        assert_eq!(
            project(&snapshot).modifiers.seasonal_camouflage,
            [vehicle.modules.camouflage_bonus; 3]
        );
        let directive = |name| {
            let (&id, _) = catalog
                .battle_mobility
                .supplies
                .iter()
                .find(|(_, item)| item.name == name)
                .unwrap();
            crate::DirectiveSlot {
                installed: Some(
                    IntCompactDescr {
                        id,
                        item_type: super::super::items::item_type::EQUIPMENT,
                        nation: 15,
                    }
                    .to_int() as i32,
                ),
                auto_resupply: false,
            }
        };
        for member in snapshot.crew.as_mut().unwrap().members.values_mut() {
            member.specialization = vehicle.template.descr.type_id;
            member.training.perks = (0..64)
                .filter(|&p| {
                    p != 8
                        && p != 40
                        && perk_role(p)
                            .is_some_and(|role| role.is_none_or(|role| role == member.role))
                })
                .take(crate::MAX_MAJOR_PERKS)
                .collect();
            member.training.bonus_perks.clear();
        }
        let full = project(&snapshot);
        snapshot
            .progression
            .set_directive_slot(1, directive("camouflageBattleBooster"));
        assert_eq!(project(&snapshot).still_concealment, full.still_concealment);
        snapshot
            .progression
            .set_directive_slot(1, directive("rancorousBattleBooster"));
        assert_eq!(project(&snapshot).modifiers.designated_target_seconds, 0.0);
        let gunner = snapshot
            .crew
            .as_mut()
            .unwrap()
            .members
            .values_mut()
            .find(|member| member.role == GUNNER)
            .unwrap();
        gunner.training.perks.pop();
        assert!(project(&snapshot).modifiers.designated_target_seconds > 0.0);
        snapshot
            .progression
            .set_directive_slot(1, directive("camouflageBattleBooster"));
        assert!(project(&snapshot).still_concealment > full.still_concealment);
        let gunner = snapshot
            .crew
            .as_mut()
            .unwrap()
            .members
            .values_mut()
            .find(|member| member.role == GUNNER)
            .unwrap();
        gunner.training.perks.push(40);
        let learned = project(&snapshot).modifiers.designated_target_seconds;
        snapshot
            .progression
            .set_directive_slot(1, directive("rancorousBattleBooster"));
        assert!(project(&snapshot).modifiers.designated_target_seconds > learned);
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with an extracted client bundle"]
    fn archive_reconnaissance_loadout_uses_current_eu_factors() {
        let root = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let catalog =
            super::super::GarageCatalog::load(ResourceBundle::open(Path::new(&root)).unwrap(), &[])
                .unwrap();
        let key = "germany:G125_Spz_57_Rh";
        let mut snapshot = AccountSnapshot {
            id: 2,
            display_name: "Scout".into(),
            revision: 1,
            balances: Default::default(),
            crew: None,
            vehicles: vec![OwnedVehicle {
                inventory_id: 1,
                catalog_key: key.into(),
                ammunition: None,
                has_crew: true,
            }],
            depot_shells: Default::default(),
            progression: Default::default(),
            settings: Default::default(),
        };
        let mobility = &catalog.battle_mobility;
        let item = |items: &BTreeMap<u16, Item>, name: &str, item_type| {
            let (&id, _) = items.iter().find(|(_, item)| item.name == name).unwrap();
            IntCompactDescr {
                id,
                item_type,
                nation: 15,
            }
            .to_int() as i32
        };
        use super::super::items::item_type::{EQUIPMENT, OPTIONAL_DEVICE};
        let mut layout = [0; crate::MAX_EQUIPMENT_SLOTS];
        layout[..3].copy_from_slice(
            &[
                "stereoscope_tier1",
                "deluxImprovedVentilation",
                "deluxCoatedOptics",
            ]
            .map(|name| item(&mobility.devices, name, OPTIONAL_DEVICE)),
        );
        snapshot.progression.equipment.insert(1, layout);
        let mut consumables = crate::VehicleConsumables::default();
        consumables.layout[0] = item(&mobility.supplies, "chocolate", EQUIPMENT);
        snapshot.progression.set_vehicle_consumables(1, consumables);
        snapshot.progression.set_directive_slot(
            1,
            crate::DirectiveSlot {
                installed: Some(item(
                    &mobility.supplies,
                    "coatedOpticsBattleBooster",
                    EQUIPMENT,
                )),
                auto_resupply: false,
            },
        );
        let mut crew = catalog.crew_roster(&snapshot).unwrap();
        let vehicle = catalog.vehicle(key).unwrap();
        for (index, id) in crew
            .seats(1, vehicle.crew_roles.len())
            .into_iter()
            .enumerate()
        {
            let m = crew.members.get_mut(&id.unwrap()).unwrap();
            m.training.perks = vec![9];
            if m.role == 1 {
                m.training.perks.push(17);
            }
            if vehicle.crew_roles[index].contains(&2) {
                if m.role == 2 {
                    m.training.perks.push(54);
                } else {
                    m.training.bonus_perks = vec![54];
                }
            }
            m.training.last_perk_level = 100;
        }
        snapshot.crew = Some(crew);
        let spotting = catalog
            .battle_vehicle(&snapshot, 1)
            .unwrap()
            .unwrap()
            .performance
            .spotting
            .unwrap();
        let qualification = 1.0 + 0.43 * (0.05 + 0.085 + 0.10);
        let crew_vision = 1.0 + (0.02 + 0.03) * 1.24;
        let view = 420.0 * qualification * crew_vision * 1.023;
        assert!((spotting.view_range - view * 1.135).abs() < 0.01);
        assert!((spotting.modifiers.stationary_view_range - view * 1.275).abs() < 0.01);
        assert!((spotting.radio_range - 750.0 * qualification).abs() < 0.01);
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with extracted AMX 30 B contact bounds"]
    fn amx_30_b_contact_footprint_includes_the_rear_overhang() {
        let root = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(Path::new(&root)).unwrap();
        let catalog = super::super::GarageCatalog::load(resources, &[]).unwrap();
        let vehicle = catalog.vehicle("france:F72_AMX_30").unwrap();
        let mobility = vehicle
            .modules
            .battle_performance(&vehicle.modules.rules.stock)
            .unwrap()
            .mobility;
        let [rear, front] = mobility.collision_bounds.unwrap();
        assert!(rear.z < -3.3 && front.z > 3.1);
        assert!(rear.z < -mobility.track_half_length - 1.0);
        assert!(rear.y < 0.05 && (1.5..2.0).contains(&front.y));
    }
    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn training_loadout_applies_mobility_equipment_fuel_and_driver_perks() {
        let root = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(Path::new(&root)).unwrap();
        let catalog = super::super::GarageCatalog::load(resources, &[]).unwrap();
        let (key, inventory_id) = ("germany:G54_E-50", 1);
        let vehicle = catalog.vehicle(key).unwrap();
        let mut snapshot = AccountSnapshot {
            id: 1,
            display_name: "mobility test".to_owned(),
            revision: 0,
            balances: Balances::default(),
            crew: None,
            vehicles: vec![OwnedVehicle {
                inventory_id,
                catalog_key: key.to_owned(),
                ammunition: None,
                has_crew: false,
            }],
            depot_shells: Default::default(),
            progression: Default::default(),
            settings: Default::default(),
        };
        let base = catalog
            .battle_vehicle(&snapshot, inventory_id)
            .unwrap()
            .unwrap()
            .performance;
        assert_eq!(base.ramming, wot_shared_kernel::RammingModifiers::default());
        let liner = catalog
            .battle_mobility
            .devices
            .values()
            .find(|item| item.name == "antifragmentationLining_tier2")
            .unwrap();
        let standard = catalog
            .battle_mobility
            .equipment_modifiers(liner, &BTreeSet::new());
        let specialized = catalog
            .battle_mobility
            .equipment_modifiers(liner, &liner.categories);
        assert_eq!(
            (standard.armor_protection, standard.crew_hit_chance_factor),
            (1.5, 0.5)
        );
        assert_eq!(
            (
                specialized.armor_protection,
                specialized.crew_hit_chance_factor
            ),
            (1.6, 0.4)
        );
        let turbo = catalog
            .battle_mobility
            .devices
            .iter()
            .find(|(_, item)| item.name == "turbocharger_tier1")
            .unwrap();
        let fuel = catalog
            .battle_mobility
            .supplies
            .iter()
            .find(|(_, item)| item.name == "qualityFuel")
            .unwrap();
        let compact = |id, item_type| {
            IntCompactDescr {
                id,
                item_type,
                nation: 15,
            }
            .to_int() as i32
        };
        let mut layout = [0; crate::MAX_EQUIPMENT_SLOTS];
        let mut accuracy_loadout = layout;
        for (slot, (name, factor)) in [
            ("aimingStabilizer_tier1", 0.8),
            ("improvedSights_tier1", 0.95),
            ("enhancedAimDrives_tier1", 0.909),
        ]
        .into_iter()
        .enumerate()
        {
            let (&id, item) = catalog
                .battle_mobility
                .devices
                .iter()
                .find(|(_, item)| item.name == name)
                .unwrap();
            let mods = catalog
                .battle_mobility
                .equipment_modifiers(item, &BTreeSet::new());
            assert!(
                (mods.additive_dispersion * mods.dispersion * mods.aiming_time - factor).abs()
                    < 1e-5
            );
            accuracy_loadout[slot] = compact(id, super::super::items::item_type::OPTIONAL_DEVICE);
        }
        snapshot
            .progression
            .equipment
            .insert(inventory_id, accuracy_loadout);
        let equipped_gun = catalog
            .battle_vehicle(&snapshot, inventory_id)
            .unwrap()
            .unwrap()
            .performance
            .gun;
        assert!(equipped_gun.dispersion_additive_multiplier <= 0.8);
        assert!(equipped_gun.dispersion_multiplier <= 0.95);
        assert!(equipped_gun.aiming_time <= base.gun.aiming_time * 0.909);
        assert_eq!(
            equipped_gun.base_dispersion_angle,
            base.gun.base_dispersion_angle
        );
        let slot = vehicle
            .supply_slots
            .optional_device_categories
            .iter()
            .position(|categories| !categories.is_disjoint(&turbo.1.categories))
            .expect("E 50 mobility slot");
        layout[slot] = compact(*turbo.0, super::super::items::item_type::OPTIONAL_DEVICE);
        snapshot.progression.equipment.insert(inventory_id, layout);
        let mut consumables = crate::VehicleConsumables::default();
        consumables.layout[0] = compact(*fuel.0, super::super::items::item_type::EQUIPMENT);
        snapshot
            .progression
            .set_vehicle_consumables(inventory_id, consumables);
        let equipped = catalog
            .battle_vehicle(&snapshot, inventory_id)
            .unwrap()
            .unwrap()
            .performance;
        assert!((equipped.forward_speed - base.forward_speed - 5.0 / 3.6).abs() < 1e-4);
        assert!((equipped.reverse_speed - base.reverse_speed - 3.0 / 3.6).abs() < 1e-4);
        assert!(equipped.mobility.power_per_kg > base.mobility.power_per_kg * 1.12);
        assert!(equipped.gun.turret_traverse > base.gun.turret_traverse);

        let (driver_slot, roles) = vehicle
            .crew_roles
            .iter()
            .enumerate()
            .find(|(_, roles)| roles.first() == Some(&DRIVER))
            .unwrap();
        let mut roster = CrewRoster::default();
        roster.members.insert(
            1,
            CrewMember {
                nation: 0,
                specialization: 0,
                role: roles[0],
                passport: CrewPassport {
                    first_name: 0,
                    last_name: 0,
                    portrait: 0,
                },
                seat: Some(CrewSeat {
                    vehicle: inventory_id,
                    slot: driver_slot,
                }),
                training: CrewTraining {
                    perks: vec![
                        REPAIRS,
                        CLUTCH_BRAKING,
                        OFF_ROAD_DRIVING,
                        CONTROLLED_IMPACT,
                        SMOOTH_RIDE,
                        ENGINEER,
                    ],
                    last_perk_level: 50,
                    ..Default::default()
                },
                dismissed_at: None,
                role_change_target: None,
                skin: None,
                special_recruit: None,
                female: false,
            },
        );
        let gunner_slot = vehicle
            .crew_roles
            .iter()
            .position(|roles| roles.first() == Some(&GUNNER))
            .unwrap();
        roster.members.insert(
            2,
            CrewMember {
                role: GUNNER,
                seat: Some(CrewSeat {
                    vehicle: inventory_id,
                    slot: gunner_slot,
                }),
                training: CrewTraining {
                    perks: vec![SNAP_SHOT],
                    last_perk_level: 50,
                    ..Default::default()
                },
                ..roster.members[&1].clone()
            },
        );
        snapshot.crew = Some(roster);
        let trained = catalog
            .battle_vehicle(&snapshot, inventory_id)
            .unwrap()
            .unwrap()
            .performance;
        let expected_speedup = 1.0 + 0.8 / vehicle.crew_roles.len() as f32;
        for track in [Device::TrackLeft, Device::TrackRight] {
            let original = equipped.device_health[&track].repair_seconds;
            let trained = trained.device_health[&track].repair_seconds;
            assert!((original / trained - expected_speedup).abs() < 1e-4);
        }

        assert!((trained.forward_speed - equipped.forward_speed - 0.5 / 3.6).abs() < 1e-4);
        assert_eq!(trained.ramming.damage_dealt_factor, 1.2);
        assert_eq!(trained.ramming.damage_received_factor, 0.75);
        assert_eq!(trained.ramming.suspension_damage_received_factor, 0.5);
        assert_eq!(
            trained.mobility.dispersion_movement,
            equipped.mobility.dispersion_movement * 0.96
        );
        assert_eq!(
            trained.mobility.dispersion_rotation,
            equipped.mobility.dispersion_rotation
        );
        assert!(
            (trained.gun.dispersion_turret_rotation / equipped.gun.dispersion_turret_rotation
                - 0.9625)
                .abs()
                < 1e-5
        );
        assert!(trained.hull_traverse > equipped.hull_traverse);
        assert!(trained.mobility.terrain_resistance[2] <= trained.mobility.terrain_resistance[1]);

        let m3_key = "usa:A04_M3_Grant";
        let m3 = catalog.vehicle(m3_key).unwrap();
        let gunner_seats: Vec<_> = m3
            .crew_roles
            .iter()
            .enumerate()
            .filter(|(_, roles)| roles.first() == Some(&GUNNER))
            .map(|(slot, _)| slot)
            .collect();
        assert_eq!(gunner_seats.len(), 2);
        let untrained = m3
            .modules
            .battle_performance(&m3.modules.rules.stock)
            .unwrap();
        snapshot.vehicles[0].catalog_key = m3_key.to_owned();
        snapshot.progression = Default::default();
        let roster = snapshot.crew.as_mut().unwrap();
        let mut gunner = roster.members[&2].clone();
        roster.members.clear();
        for (index, slot) in gunner_seats.into_iter().enumerate() {
            gunner.seat = Some(CrewSeat {
                vehicle: inventory_id,
                slot,
            });
            gunner.training = if index == 0 {
                CrewTraining {
                    perks: vec![SNAP_SHOT],
                    last_perk_level: 100,
                    ..Default::default()
                }
            } else {
                CrewTraining::default()
            };
            roster.members.insert(index as i64, gunner.clone());
        }
        let partly_trained = catalog
            .battle_vehicle(&snapshot, inventory_id)
            .unwrap()
            .unwrap()
            .performance;
        assert!(
            (partly_trained.gun.dispersion_turret_rotation
                / untrained.gun.dispersion_turret_rotation
                - 0.9625)
                .abs()
                < 1e-5
        );
    }
}
