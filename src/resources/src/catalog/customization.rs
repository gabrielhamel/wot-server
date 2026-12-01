use super::PriceDefinition;
use crate::{ResourceBundle, pxml::Element};
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

pub struct CustomizationCatalog<'a> {
    bundle: &'a ResourceBundle,
    extension: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CustomizationTable {
    StatTrackers,
    Attachments,
    Paints,
    Camouflages,
    Decals,
    PersonalNumbers,
    ProhibitedNumbers,
    ProjectionDecals,
    ProjectionDecalProgression,
    Modifications,
    Styles,
    PriceGroups,
}

impl CustomizationCatalog<'_> {
    fn path(&self, table: CustomizationTable) -> String {
        let file = match table {
            CustomizationTable::StatTrackers => "stat_trackers/list.xml",
            CustomizationTable::Attachments => "attachments/list.xml",
            CustomizationTable::Paints => "paints/list.xml",
            CustomizationTable::Camouflages => "camouflages/list.xml",
            CustomizationTable::Decals => "decals/list.xml",
            CustomizationTable::PersonalNumbers => "personal_numbers/list.xml",
            CustomizationTable::ProhibitedNumbers => "personal_numbers/prohibitedNumbers.xml",
            CustomizationTable::ProjectionDecals => "projection_decals/list.xml",
            CustomizationTable::ProjectionDecalProgression => "projection_decals/progression.xml",
            CustomizationTable::Modifications => "modifications/list.xml",
            CustomizationTable::Styles => "styles/list.xml",
            CustomizationTable::PriceGroups => "priceGroups/list.xml",
        };
        let base = format!("scripts/item_defs/customization/{file}");
        match &self.extension {
            Some(extension) => format!("{extension}/{base}"),
            None => base,
        }
    }

    pub fn extension(&self) -> Option<&str> {
        self.extension.as_deref()
    }

    pub fn contains(&self, table: CustomizationTable) -> bool {
        self.bundle.has_file(&self.path(table))
    }

    pub fn items(&self, table: CustomizationTable) -> io::Result<CustomizationItems> {
        let item_name = match table {
            CustomizationTable::StatTrackers => "stat_tracker",
            CustomizationTable::Attachments => "attachment",
            CustomizationTable::Paints => "paint",
            CustomizationTable::Camouflages => "camouflage",
            CustomizationTable::Decals => "decal",
            CustomizationTable::PersonalNumbers => "personal_number",
            CustomizationTable::ProjectionDecals => "projection_decal",
            CustomizationTable::Modifications => "modification",
            CustomizationTable::Styles => "style",
            CustomizationTable::ProhibitedNumbers
            | CustomizationTable::ProjectionDecalProgression
            | CustomizationTable::PriceGroups => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Expected a customization item table",
                ));
            }
        };
        Ok(CustomizationItems {
            list: self.definitions(table)?,
            item_name,
        })
    }

    pub fn price_groups(&self) -> io::Result<BTreeMap<String, PriceDefinition>> {
        let groups = self.definitions(CustomizationTable::PriceGroups)?;
        Ok(groups
            .iter_child_elements()
            .filter(|(tag, _)| *tag == "priceGroup")
            .filter_map(|(_, group)| {
                Some((
                    group.get_child_string("name")?.to_owned(),
                    PriceDefinition::from_definition(group),
                ))
            })
            .collect())
    }

    pub fn progressive_decals(&self) -> io::Result<BTreeSet<u16>> {
        let decals = self.definitions(CustomizationTable::ProjectionDecalProgression)?;
        Ok(decals
            .iter_child_elements()
            .filter(|(name, _)| *name == "progress")
            .filter_map(|(_, item)| u16::try_from(item.get_child_integer("id")?).ok())
            .collect())
    }

    pub fn prohibited_numbers(&self) -> io::Result<BTreeSet<String>> {
        let definitions = self.definitions(CustomizationTable::ProhibitedNumbers)?;
        Ok(definitions
            .get_child_string("ProhibitedNumbers")
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_owned)
            .collect())
    }

    fn definitions(&self, table: CustomizationTable) -> io::Result<Box<Element>> {
        self.bundle.read_xml(&self.path(table))
    }
}

impl ResourceBundle {
    pub fn customization(&self) -> CustomizationCatalog<'_> {
        CustomizationCatalog {
            bundle: self,
            extension: None,
        }
    }

    pub fn customization_extensions(&self) -> impl Iterator<Item = CustomizationCatalog<'_>> {
        self.catalog_extensions()
            .into_iter()
            .map(|name| CustomizationCatalog {
                bundle: self,
                extension: Some(name),
            })
    }
}

pub struct CustomizationItems {
    list: Box<Element>,
    item_name: &'static str,
}

impl CustomizationItems {
    pub fn entries(&self) -> impl Iterator<Item = (Result<u16>, &Element, &Element)> {
        self.list
            .iter_child_elements()
            .filter(|(name, _)| *name == "itemGroup")
            .flat_map(move |(_, group)| {
                group
                    .iter_child_elements()
                    .filter(move |(name, _)| *name == self.item_name)
                    .map(move |(_, item)| {
                        let id = item
                            .get_child_integer("id")
                            .context("Missing cosmetic id")
                            .and_then(|id| u16::try_from(id).context("Invalid cosmetic id"));
                        (id, item, group)
                    })
            })
    }
}
