use super::{
    GarageCatalog,
    item_defs::NATIONS,
    item_prices::{NO_NATION, Price},
    items::{IntCompactDescr, item_type},
    localization::humanize_item_name,
    vehicle_defs::{MAX_PLACEHOLDER_VEHICLE_PRICE, VehicleOffer},
};
use crate::{BondVehicleOffer, DirectivePrice, EquipmentPrice, PREMIUM_PACKAGES, VehicleCost};
use crate::{StoreCategory as Category, StoreOffer, StorePrice};
use anyhow::Result;
use std::collections::BTreeMap;
use wot_resources::catalog::ArtefactFamily;
use wot_resources::catalog::TranslationCatalog;

pub(super) fn load(
    catalog: &GarageCatalog,
    terms: crate::contract::StoreCatalogTerms,
) -> Result<Vec<StoreOffer>> {
    let fs = &catalog.filesystem;
    let prices = &catalog.prices;
    let mut offers = PREMIUM_PACKAGES
        .into_iter()
        .map(|(days, price)| {
            let name = if days == 1 {
                "1 day".to_owned()
            } else {
                format!("{days} days")
            };
            listing(
                -days,
                name,
                Category::PremiumAccount,
                StorePrice::Gold(price),
            )
        })
        .collect::<Vec<_>>();
    let artefacts = fs
        .translations(TranslationCatalog::Artefacts)
        .unwrap_or_default();
    for (family, kind) in [
        (ArtefactFamily::OptionalDevices, item_type::OPTIONAL_DEVICE),
        (ArtefactFamily::Equipment, item_type::EQUIPMENT),
    ] {
        let definitions = fs.artefacts(family)?;
        for (key, def) in definitions.iter_child_elements() {
            let Some(id) = def.get_child_integer("id") else {
                continue;
            };
            let cd = IntCompactDescr {
                item_type: kind,
                nation: NO_NATION,
                id: u16::try_from(id)?,
            };
            let item = i32::try_from(cd.to_int())?;
            if prices.not_in_shop.contains(&cd) {
                continue;
            }
            let offer = if let Some(equipment) = catalog.equipment.items.get(&item) {
                if prices.not_for_sale.contains(&cd) {
                    continue;
                }
                match equipment.price {
                    Some(EquipmentPrice::Credits(amount)) => {
                        Some((Category::Equipment, StorePrice::Credits(amount)))
                    }
                    Some(EquipmentPrice::Bonds(amount)) if equipment.tags.contains("deluxe") => {
                        Some((Category::ImprovedEquipment, StorePrice::Bonds(amount)))
                    }
                    _ => None,
                }
            } else if let Some(consumable) = catalog.consumables.items.get(&item) {
                match consumable.price {
                    Some(VehicleCost { credits, gold: 0 }) => {
                        Some((Category::Consumables, StorePrice::Credits(credits)))
                    }
                    _ => None,
                }
            } else {
                match catalog.directives.items.get(&item).copied().flatten() {
                    Some(DirectivePrice::Credits(amount)) if matches!(id, 109..=113 | 115..=116 | 205..=206) => {
                        Some((Category::CrewDirectives, StorePrice::Credits(amount)))
                    }
                    Some(DirectivePrice::Bonds(amount)) if (103..=108).contains(&id) => {
                        Some((Category::EquipmentDirectives, StorePrice::Bonds(amount)))
                    }
                    _ => None,
                }
            };
            if let Some((category, price)) = offer
                && price.amount() > 0
            {
                let name = def
                    .get_child_string("userString")
                    .and_then(|name| name.strip_prefix("#artefacts:"))
                    .and_then(|key| artefacts.get(key))
                    .map(|name| name.replace('\u{a0}', " "))
                    .unwrap_or_else(|| {
                        let base = humanize(key);
                        match (category, key.rsplit_once("_tier")) {
                            (Category::Equipment, Some((_, tier @ ("1" | "2" | "3")))) => {
                                format!("{base} Class {tier}")
                            }
                            _ => base,
                        }
                    });
                offers.push(listing(item, name, category, price));
            }
        }
    }
    offers.extend(vehicle_listings(&catalog.offers, terms.bond_vehicles));
    offers.extend(super::crew_skins::store_offers(
        &catalog.crew_skins,
        prices,
        terms.crew_skin_gold_price,
    ));
    offers.sort_by(|a, b| {
        a.category
            .cmp(&b.category)
            .then_with(|| b.tier.cmp(&a.tier))
            .then_with(|| {
                if a.category == Category::PremiumAccount {
                    a.price.amount().cmp(&b.price.amount())
                } else {
                    a.name.cmp(&b.name)
                }
            })
    });
    Ok(offers)
}

fn vehicle_listings<'a>(
    vehicles: &'a BTreeMap<i32, VehicleOffer>,
    bond_vehicles: &[BondVehicleOffer],
) -> impl Iterator<Item = StoreOffer> + 'a {
    let bonds: BTreeMap<_, _> = bond_vehicles
        .iter()
        .map(|offer| {
            (
                offer.vehicle_key,
                (offer.name, StorePrice::Bonds(i64::from(offer.bonds))),
            )
        })
        .collect();
    vehicles
        .iter()
        .filter(|(_, vehicle)| vehicle.store_eligible())
        .flat_map(move |(&item, vehicle)| {
            let nation = NATIONS
                .get(usize::from(
                    IntCompactDescr::from_int(i64::from(item)).nation,
                ))
                .copied();
            let listing = |category, name: &str, price| StoreOffer {
                nation,
                tier: vehicle.level,
                ..listing(item, name.to_owned(), category, price)
            };
            let priced = match (vehicle.definition_price, vehicle.price) {
                (
                    Price {
                        currency: "gold",
                        amount: gold,
                    },
                    _,
                ) if gold > MAX_PLACEHOLDER_VEHICLE_PRICE => Some(listing(
                    Category::PremiumVehicles,
                    &vehicle.name,
                    StorePrice::Gold(gold),
                )),
                (_, Some(VehicleCost { credits, gold: 0 }))
                    if credits > MAX_PLACEHOLDER_VEHICLE_PRICE
                        && vehicle.tags.contains("collectorVehicle") =>
                {
                    Some(listing(
                        Category::CollectorsVehicles,
                        &vehicle.name,
                        StorePrice::Credits(credits),
                    ))
                }
                _ => None,
            };
            let bond = bonds
                .get(vehicle.key.as_str())
                .map(|&(name, price)| listing(Category::BondVehicles, name, price));
            priced.into_iter().chain(bond)
        })
}

pub(super) fn listing(
    item: i32,
    name: String,
    category: Category,
    price: StorePrice,
) -> StoreOffer {
    StoreOffer {
        item,
        name,
        category,
        price,
        nation: None,
        tier: None,
    }
}

fn humanize(key: &str) -> String {
    let name = key.split_once("_tier").map_or(key, |(name, _)| name);
    let name = name.strip_suffix("BattleBooster").unwrap_or(name);
    humanize_item_name(name)
}

impl GarageCatalog {
    pub fn store_offers(&self) -> &[StoreOffer] {
        &self.store_offers
    }

    pub(crate) fn offer_vehicle_key(&self, item: i32) -> Option<&str> {
        self.offers.get(&item).map(|vehicle| vehicle.key.as_str())
    }

    pub(crate) fn crew_skin_stock_limit(&self, id: u16) -> Option<u32> {
        self.crew_skins.get(&id).and_then(|skin| skin.max_owned)
    }

    pub(crate) fn store_style_rules(&self, item: i32) -> (u16, Option<u32>) {
        let id = IntCompactDescr::from_int(i64::from(item)).id;
        (id, self.cosmetics.store_style_limit(id))
    }
}
