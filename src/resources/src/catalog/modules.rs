use std::collections::HashMap;

use super::{VehicleCatalog, VehicleSection};
use crate::pxml::Element;
use anyhow::{Context, Result};

impl VehicleSection {
    pub const MOUNTED: [Self; 5] = [
        Self::Chassis,
        Self::Engines,
        Self::FuelTanks,
        Self::Radios,
        Self::Turrets,
    ];

    pub(super) fn vehicle_field(self) -> Option<&'static str> {
        match self {
            Self::Chassis => Some("chassis"),
            Self::Engines => Some("engines"),
            Self::FuelTanks => Some("fuelTanks"),
            Self::Radios => Some("radios"),
            Self::Turrets => Some("turrets0"),
            Self::Vehicles | Self::Guns | Self::Shells => None,
        }
    }
}

struct ComponentTable {
    document: Box<Element>,
    ids: HashMap<String, u16>,
}

pub struct VehicleModuleIndex {
    components: HashMap<VehicleSection, ComponentTable>,
    shells: Box<Element>,
}

pub struct VehicleModule<'a> {
    pub name: &'a str,
    pub section: VehicleSection,
    pub id: u16,
    pub local: Option<&'a Element>,
    pub shared: Option<&'a Element>,
    pub base: &'a Element,
}

pub struct ResearchUnlock {
    pub section: VehicleSection,
    pub id: u16,
    pub cost: i64,
}

pub(super) fn component_identifiers(
    section: VehicleSection,
    table: &Element,
) -> impl Iterator<Item = (&str, i64)> {
    let list = section == VehicleSection::Vehicles;
    let entries = if list {
        Some(table)
    } else {
        table.get_child_element("ids")
    };
    entries
        .into_iter()
        .flat_map(Element::iter_children_all)
        .filter_map(move |(name, value)| {
            let id = if list {
                value.as_element()?.get_child_integer("id")?
            } else {
                value.as_integer()?
            };
            Some((name.as_str(), id))
        })
}

pub(super) fn shared_module<'a>(table: &'a Element, name: &str) -> Option<&'a Element> {
    table.get_child_element("shared")?.get_child_element(name)
}

impl VehicleCatalog<'_> {
    pub fn module_index(&self) -> Result<VehicleModuleIndex> {
        let mut components = HashMap::new();
        for section in [
            VehicleSection::Vehicles,
            VehicleSection::Chassis,
            VehicleSection::Turrets,
            VehicleSection::Guns,
            VehicleSection::Engines,
            VehicleSection::FuelTanks,
            VehicleSection::Radios,
        ] {
            let document = self.section(section)?;
            let ids = component_identifiers(section, &document)
                .map(|(name, id)| {
                    Ok((
                        name.to_owned(),
                        u16::try_from(id).context("Invalid module identifier")?,
                    ))
                })
                .collect::<Result<_>>()?;
            components.insert(section, ComponentTable { document, ids });
        }
        Ok(VehicleModuleIndex {
            components,
            shells: self.section(VehicleSection::Shells)?,
        })
    }
}

impl VehicleModuleIndex {
    pub fn vehicle_tags(&self, name: &str) -> &str {
        self.components
            .get(&VehicleSection::Vehicles)
            .and_then(|table| table.document.get_child_element(name))
            .and_then(|item| item.get_child_string("tags"))
            .unwrap_or_default()
    }

    pub fn mounted_modules<'a>(
        &'a self,
        section: VehicleSection,
        vehicle: &'a Element,
    ) -> impl Iterator<Item = Result<VehicleModule<'a>>> + 'a {
        section
            .vehicle_field()
            .and_then(|tag| vehicle.get_child_element(tag))
            .into_iter()
            .flat_map(Element::iter_children_all)
            .map(move |(name, local)| self.resolve(section, name, local.as_element()))
    }

    pub fn turret_guns<'a>(
        &'a self,
        turret: &VehicleModule<'a>,
    ) -> Result<impl Iterator<Item = Result<VehicleModule<'a>>> + 'a> {
        let guns = turret
            .local
            .and_then(|local| local.get_child_element("guns"))
            .or_else(|| turret.base.get_child_element("guns"))
            .context("Missing turret guns")?;
        Ok(guns
            .iter_children_all()
            .map(move |(name, local)| self.resolve(VehicleSection::Guns, name, local.as_element())))
    }

    fn resolve<'a>(
        &'a self,
        section: VehicleSection,
        name: &'a str,
        local: Option<&'a Element>,
    ) -> Result<VehicleModule<'a>> {
        let table = self
            .components
            .get(&section)
            .context("Missing component table")?;
        let id = *table
            .ids
            .get(name)
            .with_context(|| format!("Missing {section:?} identifier for {name}"))?;
        let shared = shared_module(&table.document, name);
        let base = shared
            .or(local)
            .with_context(|| format!("Missing {section:?} definition for {name}"))?;
        Ok(VehicleModule {
            section,
            id,
            name,
            local,
            shared,
            base,
        })
    }

    pub fn shell(&self, name: &str) -> Result<(u16, &Element)> {
        let shell = self
            .shells
            .get_child_element(name)
            .context("Missing shell definition")?;
        let id = u16::try_from(shell.get_child_integer("id").context("Missing shell ID")?)?;
        Ok((id, shell))
    }

    pub fn research_unlocks(&self, parent: &Element) -> Result<Vec<ResearchUnlock>> {
        parent
            .get_child_element("unlocks")
            .into_iter()
            .flat_map(Element::iter_children_all)
            .map(|(kind, value)| {
                let section = match kind.as_str() {
                    "vehicle" => VehicleSection::Vehicles,
                    "chassis" => VehicleSection::Chassis,
                    "turret" => VehicleSection::Turrets,
                    "gun" => VehicleSection::Guns,
                    "engine" => VehicleSection::Engines,
                    "fuelTank" => VehicleSection::FuelTanks,
                    "radio" => VehicleSection::Radios,
                    _ => anyhow::bail!("Unknown research type"),
                };
                let definition = value.as_element().context("Invalid research entry")?;
                let name = definition
                    .value
                    .as_string()
                    .context("Missing research item")?
                    .trim();
                let id = self
                    .components
                    .get(&section)
                    .and_then(|table| table.ids.get(name))
                    .copied()
                    .context("Unknown research item")?;
                Ok(ResearchUnlock {
                    section,
                    id,
                    cost: definition.get_child_integer("cost").unwrap_or(0),
                })
            })
            .collect()
    }
}
