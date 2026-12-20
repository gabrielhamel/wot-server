use super::resource_key;
use crate::{ResourceBundle, pxml::Element};
use std::{collections::BTreeSet, io};

pub struct VehicleCatalog<'a> {
    bundle: &'a ResourceBundle,
    directory: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VehicleSection {
    Vehicles,
    Chassis,
    Engines,
    FuelTanks,
    Radios,
    Turrets,
    Guns,
    Shells,
}

impl VehicleCatalog<'_> {
    pub fn section(&self, section: VehicleSection) -> io::Result<Box<Element>> {
        let file = match section {
            VehicleSection::Vehicles => "list.xml",
            VehicleSection::Chassis => "components/chassis.xml",
            VehicleSection::Engines => "components/engines.xml",
            VehicleSection::FuelTanks => "components/fuelTanks.xml",
            VehicleSection::Radios => "components/radios.xml",
            VehicleSection::Turrets => "components/turrets.xml",
            VehicleSection::Guns => "components/guns.xml",
            VehicleSection::Shells => "components/shells.xml",
        };
        self.bundle.read_xml(&format!("{}/{file}", self.directory))
    }

    pub fn vehicle(&self, name: &str) -> io::Result<Box<Element>> {
        let name = resource_key(name)?;
        self.bundle
            .read_xml(&format!("{}/{name}.xml", self.directory))
    }
}

impl ResourceBundle {
    pub fn base_vehicle_catalog(&self, nation: &str) -> io::Result<VehicleCatalog<'_>> {
        let nation = resource_key(nation)?;
        Ok(VehicleCatalog {
            bundle: self,
            directory: format!("scripts/item_defs/vehicles/{nation}"),
        })
    }

    pub fn vehicle_catalogs(&self, nation: &str) -> Vec<VehicleCatalog<'_>> {
        let Ok(base) = self.base_vehicle_catalog(nation) else {
            return Vec::new();
        };
        let enabled = self.catalog_extensions().into_iter().filter(|extension| {
            self.read_xml(&format!("{extension}/extension.xml"))
                .is_ok_and(|definition| definition.get_child_boolean("IsEnabled") == Some(true))
        });
        let base_directory = base.directory.clone();
        let extensions = enabled
            .map(|extension| VehicleCatalog {
                bundle: self,
                directory: format!("{extension}/{base_directory}"),
            })
            .filter(|catalog| self.has_file(&format!("{}/list.xml", catalog.directory)));
        std::iter::once(base).chain(extensions).collect()
    }

    pub fn vehicle_catalog_by_id(
        &self,
        nation: &str,
        id: u16,
    ) -> Option<(VehicleCatalog<'_>, String)> {
        self.vehicle_catalogs(nation)
            .into_iter()
            .find_map(|catalog| {
                let list = catalog.section(VehicleSection::Vehicles).ok()?;
                let (name, _) = list
                    .iter_child_elements()
                    .find(|(_, entry)| entry.get_child_integer("id") == Some(i64::from(id)))?;
                Some((catalog, name.to_owned()))
            })
    }

    pub fn vehicle_catalog_by_name(&self, nation: &str, name: &str) -> Option<VehicleCatalog<'_>> {
        self.vehicle_catalogs(nation).into_iter().find(|catalog| {
            catalog
                .section(VehicleSection::Vehicles)
                .is_ok_and(|list| list.get_child(name).is_some())
        })
    }

    pub fn vehicle_catalog_with_id(
        &self,
        nation: &str,
        name: &str,
    ) -> Option<(VehicleCatalog<'_>, i64)> {
        self.vehicle_catalogs(nation)
            .into_iter()
            .find_map(|catalog| {
                let id = catalog
                    .section(VehicleSection::Vehicles)
                    .ok()?
                    .get_child_element(name)?
                    .get_child_integer("id")?;
                Some((catalog, id))
            })
    }

    pub fn forbidden_vehicles(&self) -> io::Result<BTreeSet<String>> {
        let config = self.read_xml(
            "scripts/item_defs/vehicles/common/forbidden_vehicles_to_battle_config.xml",
        )?;
        Ok(config
            .get_child_element("forbiddenVehicles")
            .into_iter()
            .flat_map(Element::iter_children_all)
            .filter_map(|(_, value)| {
                value
                    .as_string()
                    .or_else(|| value.as_element()?.value.as_string())
            })
            .map(|name| name.trim().to_owned())
            .collect())
    }

    pub fn tech_tree_vehicles(&self, nation: &str) -> io::Result<Vec<String>> {
        let nation = resource_key(nation)?;
        let path = format!("gui/flash/techtree/{nation}-tree.xml");
        let tree = self.read_xml(&path)?;
        let nodes = tree.get_child_element("nodes").ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Missing nodes in {path}"),
            )
        })?;
        Ok(nodes
            .iter_child_elements()
            .map(|(name, _)| name.to_owned())
            .collect())
    }
}

pub struct ListedVehicle {
    pub id: u16,
    pub key: String,
    pub display_name_key: Option<String>,
    pub level: Option<i64>,
    pub tags: BTreeSet<String>,
    pub price: super::ItemPrice,
}

impl VehicleCatalog<'_> {
    pub fn listed_vehicles(&self) -> anyhow::Result<Vec<ListedVehicle>> {
        let vehicles = self.section(VehicleSection::Vehicles)?;
        vehicles
            .iter_child_elements()
            .filter_map(|(key, item)| {
                let id = item.get_child_integer("id")?;
                Some(
                    u16::try_from(id)
                        .map(|id| ListedVehicle {
                            id,
                            key: key.to_owned(),
                            display_name_key: item
                                .get_child_string("userString")
                                .and_then(|label| label.split_once(':'))
                                .map(|(_, key)| key.to_owned()),
                            level: item.get_child_integer("level"),
                            tags: item
                                .get_child_string("tags")
                                .unwrap_or_default()
                                .split_whitespace()
                                .map(str::to_owned)
                                .collect(),
                            price: super::ItemPrice::from_definition(item),
                        })
                        .map_err(anyhow::Error::from),
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pxml::{self, Value};
    use std::{fs, path::Path};
    use wot_screenplay::Actor;

    fn document(root: &Path, path: &str, values: &[(&str, Value)]) -> io::Result<()> {
        let path = root.join("res").join(path);
        fs::create_dir_all(path.parent().unwrap())?;
        let mut document = Element::new();
        for (name, value) in values {
            document.add_children(*name, value.clone());
        }
        pxml::to_writer(fs::File::create(path)?, &document)
    }

    #[test]
    fn vehicle_catalogs_use_base_then_sorted_enabled_extensions_while_customization_indexes_all_extensions()
    -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        ResourceBundle::write_manifest(root, Default::default(), "fixture".into())?;
        for (extension, enabled, id) in [
            ("", true, 1),
            ("z", true, 4),
            ("a", true, 2),
            ("hidden", false, 3),
        ] {
            let prefix = if extension.is_empty() {
                String::new()
            } else {
                document(
                    root,
                    &format!("{extension}/extension.xml"),
                    &[("IsEnabled", Value::Boolean(enabled))],
                )?;
                format!("{extension}/")
            };
            let mut vehicle = Element::new();
            vehicle.add_children("id", Value::Integer(id));
            document(
                root,
                &format!("{prefix}scripts/item_defs/vehicles/usa/list.xml"),
                &[("tank", Value::Element(Box::new(vehicle)))],
            )?;
        }
        let mechanic = Actor::named("Mechanic").who_can(ResourceBundle::open(root)?);
        let ids = mechanic
            .asks(|resources| resources.vehicle_catalogs("usa"))
            .into_iter()
            .map(|catalog| Ok(catalog.listed_vehicles()?.remove(0).id))
            .collect::<anyhow::Result<Vec<_>>>()?;
        assert_eq!(ids, [1, 2, 4]);
        assert_eq!(
            mechanic
                .asks(|resources| resources.vehicle_catalog_with_id("usa", "tank"))
                .unwrap()
                .1,
            1
        );
        let extensions: Vec<_> = mechanic
            .asks(|resources| resources.customization_extensions())
            .filter_map(|catalog| catalog.extension().map(str::to_owned))
            .collect();
        assert_eq!(extensions, ["a", "hidden", "z"]);
        fs::remove_file(root.join("res/scripts/item_defs/vehicles/usa/list.xml"))?;
        let catalogs = mechanic.asks(|resources| resources.vehicle_catalogs("usa"));
        assert!(catalogs.first().unwrap().listed_vehicles().is_err());
        Ok(())
    }
}
