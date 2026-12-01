use super::{ArtefactFamily, VehicleSection};
use crate::{
    NATIONS, ResourceBundle,
    pxml::{Element, Value},
};
use std::{collections::HashMap, io};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemPrice {
    pub currency: &'static str,
    pub amount: i64,
}

impl ItemPrice {
    pub fn from_definition(def: &Element) -> Self {
        const CURRENCIES: &[&str] = &["gold", "crystal", "xp", "freeXP", "equipCoin"];
        let (amount, currency) = match def.get_child("price") {
            Some(Value::Element(price)) => (
                price.value.as_integer(),
                CURRENCIES
                    .iter()
                    .copied()
                    .find(|&currency| price.get_child(currency).is_some()),
            ),
            Some(price) => (price.as_integer(), None),
            None => (None, None),
        };
        Self {
            currency: currency.unwrap_or("credits"),
            amount: amount.unwrap_or(0),
        }
    }
}

#[derive(Clone, Copy)]
pub struct PriceDefinition {
    pub price: ItemPrice,
    pub deluxe: bool,
    pub not_in_shop: bool,
    pub not_for_sale: bool,
}

impl PriceDefinition {
    pub fn from_definition(def: &Element) -> Self {
        let tags = def.get_child_string("tags").unwrap_or_default();
        Self {
            price: ItemPrice::from_definition(def),
            deluxe: tags.split_whitespace().any(|tag| tag == "deluxe"),
            not_for_sale: tags.split_whitespace().any(|tag| tag == "notForSale"),
            not_in_shop: super::xml_flag(def, "notInShop"),
        }
    }
}

#[derive(Clone, Copy)]
pub enum PricedItemKind {
    Vehicle,
    Chassis,
    Engine,
    FuelTank,
    Radio,
    Turret,
    Gun,
    Shell,
    OptionalDevice,
    Equipment,
}

pub struct PricedItem {
    pub kind: PricedItemKind,
    pub nation: Option<u8>,
    pub id: u16,
    pub definition: PriceDefinition,
}

impl From<VehicleSection> for PricedItemKind {
    fn from(section: VehicleSection) -> Self {
        match section {
            VehicleSection::Vehicles => Self::Vehicle,
            VehicleSection::Chassis => Self::Chassis,
            VehicleSection::Engines => Self::Engine,
            VehicleSection::FuelTanks => Self::FuelTank,
            VehicleSection::Radios => Self::Radio,
            VehicleSection::Turrets => Self::Turret,
            VehicleSection::Guns => Self::Gun,
            VehicleSection::Shells => Self::Shell,
        }
    }
}

impl ResourceBundle {
    pub fn visit_item_prices(&self, mut visit: impl FnMut(PricedItem)) -> io::Result<()> {
        for (nation_id, nation) in NATIONS.iter().enumerate() {
            let source = self.base_vehicle_catalog(nation)?;
            let mut emit = |kind, id, def: &Element| {
                visit(PricedItem {
                    kind,
                    nation: Some(nation_id as u8),
                    id,
                    definition: PriceDefinition::from_definition(def),
                })
            };
            let mut identifiers = HashMap::new();
            for section in VehicleSection::MOUNTED
                .into_iter()
                .chain([VehicleSection::Guns])
            {
                let components = source.section(section)?;
                let ids = super::modules::component_identifiers(section, &components)
                    .map(|(name, id)| (name.to_owned(), id as u16))
                    .collect::<HashMap<_, _>>();
                for (name, module) in elements(components.get_child_element("shared")) {
                    if let Some(&id) = ids.get(name) {
                        emit(section.into(), id, module);
                    }
                }
                identifiers.insert(section, ids);
            }

            let module_id = |section: VehicleSection, name: &str| {
                identifiers
                    .get(&section)
                    .and_then(|ids| ids.get(name))
                    .copied()
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("no id for {section:?} {name} in {nation}"),
                        )
                    })
            };
            let list = source.section(VehicleSection::Vehicles)?;
            for (name, listed) in list.iter_child_elements() {
                let id = listed.get_child_integer("id").ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("no id for vehicle {name} in {nation}"),
                    )
                })?;
                emit(PricedItemKind::Vehicle, id as u16, listed);
                let vehicle = source.vehicle(name)?;
                for section in VehicleSection::MOUNTED {
                    let mounted = section
                        .vehicle_field()
                        .and_then(|tag| vehicle.get_child_element(tag));
                    for (name, def) in local_modules(mounted) {
                        emit(section.into(), module_id(section, name)?, def);
                    }
                }
                for (_, turret) in elements(vehicle.get_child_element("turrets0")) {
                    for (name, gun) in local_modules(turret.get_child_element("guns")) {
                        emit(
                            PricedItemKind::Gun,
                            module_id(VehicleSection::Guns, name)?,
                            gun,
                        );
                    }
                }
            }

            let shells = source.section(VehicleSection::Shells)?;
            for (_, shell) in shells.iter_child_elements() {
                if let Some(id) = shell.get_child_integer("id") {
                    emit(PricedItemKind::Shell, id as u16, shell);
                }
            }
        }
        for (family, kind) in [
            (
                ArtefactFamily::OptionalDevices,
                PricedItemKind::OptionalDevice,
            ),
            (ArtefactFamily::Equipment, PricedItemKind::Equipment),
        ] {
            let artefacts = self.artefacts(family)?;
            for (_, item) in artefacts.iter_child_elements() {
                if let Some(id) = item.get_child_integer("id") {
                    visit(PricedItem {
                        kind,
                        nation: None,
                        id: id as u16,
                        definition: PriceDefinition::from_definition(item),
                    });
                }
            }
        }
        Ok(())
    }
}

fn elements(section: Option<&Element>) -> impl Iterator<Item = (&str, &Element)> {
    section.into_iter().flat_map(Element::iter_child_elements)
}

fn local_modules(section: Option<&Element>) -> impl Iterator<Item = (&str, &Element)> {
    elements(section)
        .filter(|(_, module)| module.value.as_string().map(str::trim) != Some("shared"))
}
