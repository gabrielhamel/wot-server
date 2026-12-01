use std::{collections::HashSet, io};
use wot_resources::{
    ResourceBundle,
    catalog::{PriceDefinition, PricedItemKind},
};

use super::items::{IntCompactDescr, item_type};
pub(super) use wot_resources::catalog::ItemPrice as Price;

/// The prices of every item, and the items not in the shop.
#[derive(Debug, Default)]
pub struct ItemPrices {
    pub prices: Vec<(IntCompactDescr, Price)>,
    pub catalog_only: Vec<IntCompactDescr>,
    pub not_in_shop: Vec<IntCompactDescr>,
    pub not_for_sale: HashSet<IntCompactDescr>,
}

pub(super) const NO_NATION: u8 = 15;

impl ItemPrices {
    pub fn load(fs: &ResourceBundle) -> io::Result<Self> {
        let mut prices = Self::default();
        fs.visit_item_prices(|item| {
            let item_type = match item.kind {
                PricedItemKind::Vehicle => item_type::VEHICLE,
                PricedItemKind::Chassis => item_type::CHASSIS,
                PricedItemKind::Engine => item_type::ENGINE,
                PricedItemKind::FuelTank => item_type::FUEL_TANK,
                PricedItemKind::Radio => item_type::RADIO,
                PricedItemKind::Turret => item_type::TURRET,
                PricedItemKind::Gun => item_type::GUN,
                PricedItemKind::Shell => item_type::SHELL,
                PricedItemKind::OptionalDevice => item_type::OPTIONAL_DEVICE,
                PricedItemKind::Equipment => item_type::EQUIPMENT,
            };
            prices.add(
                IntCompactDescr {
                    item_type,
                    nation: item.nation.unwrap_or(NO_NATION),
                    id: item.id,
                },
                item.definition,
            );
        })?;
        Ok(prices)
    }

    pub(super) fn add(&mut self, cd: IntCompactDescr, definition: PriceDefinition) {
        let price = definition.price;
        self.prices.push((cd, price));
        let improved = cd.item_type == item_type::OPTIONAL_DEVICE
            && price.currency == "crystal"
            && price.amount > 0
            && definition.deluxe;
        if definition.not_in_shop && !improved {
            self.not_in_shop.push(cd);
        }
        if matches!(
            cd.item_type,
            item_type::OPTIONAL_DEVICE | item_type::EQUIPMENT
        ) && definition.not_for_sale
        {
            self.not_for_sale.insert(cd);
        }
    }
}
