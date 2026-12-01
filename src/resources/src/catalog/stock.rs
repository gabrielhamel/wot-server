//! Stock vehicle resource loader adapted from wg-toolkit-wot; see THIRD_PARTY_NOTICES.md.

use super::VehicleSection;
use crate::{
    NATIONS, ResourceBundle,
    pxml::{self, Element},
};
use std::io;
pub const CREW_ROLES: &[(&str, u8)] = &[
    ("commander", 1),
    ("radioman", 2),
    ("driver", 3),
    ("gunner", 4),
    ("loader", 5),
];

pub struct StockVehicle {
    pub nation: u8,
    pub type_id: u16,
    pub chassis: u16,
    pub engine: u16,
    pub fuel_tank: u16,
    pub radio: u16,
    pub turret: u16,
    pub gun: u16,
    pub crew_roles: Vec<Vec<u8>>,
    pub shells: Vec<(u16, f32)>,
    pub max_ammo: u32,
    pub supply_slots: Vec<i64>,
    pub post_progression_tree: Option<String>,
    pub customization_nation: String,
    pub default_emblem: Option<u16>,
}

impl ResourceBundle {
    pub fn stock_vehicle(&self, nation: &str, name: &str) -> io::Result<StockVehicle> {
        let nation_id = NATIONS
            .iter()
            .position(|n| *n == nation)
            .ok_or_else(|| invalid(format!("unknown nation {nation}")))?
            as u8;

        let (source, type_id) = self
            .vehicle_catalog_with_id(nation, name)
            .ok_or_else(|| invalid(format!("no vehicle {name} in {nation}")))?;
        let vehicle = source.vehicle(name)?;
        let supply_slots = vehicle
            .get_child_string("supplySlots")
            .unwrap_or_default()
            .split_whitespace()
            .map(str::parse::<i64>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| invalid(error.to_string()))?;
        // The first module of a section, and its id from the components' ids.
        let first = |section: &Element, what: &str| -> io::Result<String> {
            section
                .iter_children_all()
                .next()
                .map(|(module, _)| module.clone())
                .ok_or_else(|| invalid(format!("{name} has no {what}")))
        };
        let module_id = |components: &Element, module: &str| -> io::Result<u16> {
            components
                .get_child_element("ids")
                .and_then(|ids| ids.get_child_integer(module))
                .map(|id| id as u16)
                .ok_or_else(|| invalid(format!("no id for {module}")))
        };
        let default_module = |section: &str, kind: VehicleSection| -> io::Result<u16> {
            let section = vehicle
                .get_child_element(section)
                .ok_or_else(|| invalid(format!("{name} has no {section}")))?;
            module_id(&*source.section(kind)?, &first(section, "module")?)
        };

        let turrets = vehicle
            .get_child_element("turrets0")
            .ok_or_else(|| invalid(format!("{name} has no turret")))?;
        let turret_name = first(turrets, "turret")?;
        let turret_local = turrets.get_child_element(&turret_name);
        let turret_components = source.section(VehicleSection::Turrets)?;
        let turret_shared = super::modules::shared_module(&turret_components, &turret_name);
        let guns = turret_local
            .and_then(|turret| turret.get_child_element("guns"))
            .or_else(|| turret_shared.and_then(|turret| turret.get_child_element("guns")))
            .ok_or_else(|| invalid(format!("{name} has no guns")))?;
        let gun_name = first(guns, "gun")?;

        let guns_components = source.section(VehicleSection::Guns)?;
        let gun_local = guns.get_child_element(&gun_name);
        let gun_def = super::modules::shared_module(&guns_components, &gun_name)
            .or(gun_local)
            .ok_or_else(|| invalid(format!("no definition for gun {gun_name}")))?;
        // The vehicle may set its own capacity for a shared gun.
        let max_ammo = guns
            .get_child_element(&gun_name)
            .and_then(|gun| gun.get_child_integer("maxAmmo"))
            .or_else(|| gun_def.get_child_integer("maxAmmo"))
            .ok_or_else(|| invalid(format!("no ammunition capacity for {gun_name}")))?
            as u32;

        let shells_components = source.section(VehicleSection::Shells)?;
        let mut shells = Vec::new();
        for (shell_name, shot) in gun_local
            .and_then(|gun| gun.get_child_element("shots"))
            .or_else(|| gun_def.get_child_element("shots"))
            .into_iter()
            .flat_map(Element::iter_children_all)
        {
            let id = shells_components
                .get_child_element(shell_name)
                .and_then(|shell| shell.get_child_integer("id"))
                .ok_or_else(|| invalid(format!("no shell id for {shell_name}")))?;
            let portion = shot
                .as_element()
                .and_then(|shot| shot.get_child_float("defaultPortion"))
                .unwrap_or(0.0);
            shells.push((id as u16, portion));
        }
        let crew_roles = vehicle
            .get_child_element("crew")
            .into_iter()
            .flat_map(|crew| crew.iter_children_all())
            .filter_map(|(role, value)| {
                let role_id = |role: &str| {
                    CREW_ROLES
                        .iter()
                        .find(|&&(name, _)| name == role)
                        .map(|&(_, id)| id)
                };
                let primary = role_id(role)?;
                let secondary = value
                    .as_element()
                    .and_then(|element| element.value.as_string())
                    .or_else(|| value.as_string())
                    .unwrap_or_default();
                Some(
                    std::iter::once(primary)
                        .chain(secondary.split_whitespace().filter_map(role_id))
                        .collect(),
                )
            })
            .collect();

        Ok(StockVehicle {
            nation: nation_id,
            type_id: type_id as u16,
            chassis: default_module("chassis", VehicleSection::Chassis)?,
            engine: default_module("engines", VehicleSection::Engines)?,
            fuel_tank: default_module("fuelTanks", VehicleSection::FuelTanks)?,
            radio: default_module("radios", VehicleSection::Radios)?,
            turret: module_id(&*source.section(VehicleSection::Turrets)?, &turret_name)?,
            gun: module_id(&guns_components, &gun_name)?,
            crew_roles,
            shells,
            max_ammo,
            supply_slots,
            customization_nation: vehicle
                .get_child_string("customizationNation")
                .filter(|name| !name.is_empty())
                .unwrap_or(nation)
                .to_owned(),
            default_emblem: vehicle
                .get_child_value_at(&["emblems", "default"])
                .and_then(pxml::Value::as_integer)
                .and_then(|id| u16::try_from(id).ok()),
            post_progression_tree: vehicle
                .get_child_string("postProgressionTree")
                .map(str::to_owned),
        })
    }
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
