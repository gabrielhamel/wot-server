use super::{GarageCatalog, items::IntCompactDescr};
use crate::{
    AccountSnapshot, ProgressionError, StoreCategory, StoreOffer, StoreRestriction,
    application::store::{StoreFulfillment, StorePurchaseCatalog},
    domain::store::StoreItemFacts,
};

mod catalog;
pub(super) use catalog::{listing, load};

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreAvailability {
    Available,
    #[serde(untagged)]
    Restricted(StoreRestriction),
}

impl GarageCatalog {
    pub fn store_offers(&self) -> &[StoreOffer] {
        &self.store_offers
    }

    #[tracing::instrument(name = "accounts.tech_tree.economics", skip_all, fields(ddd.bounded_context.name = "accounts", output.unlocked_vehicle_count = tracing::field::Empty))]
    pub(super) fn tech_tree_economics(&self) -> wot_platform::client_formats::pickle::Value {
        use wot_platform::client_formats::pickle::Value;
        let unlocks: std::collections::BTreeSet<_> = self
            .offers
            .iter()
            .filter(|(_, vehicle)| {
                vehicle.grantable() && vehicle.price.is_some_and(|price| price.gold > 0)
            })
            .map(|(&item, _)| Value::from(item))
            .collect();
        tracing::Span::current().record("output.unlocked_vehicle_count", unlocks.len());
        wot_platform::pickle!({"unlocks": (Value::Set(unlocks))})
    }

    pub(crate) fn store_depot_count(&self, account: &AccountSnapshot, offer: &StoreOffer) -> u32 {
        if offer.category.is_style() {
            account
                .progression
                .cosmetics
                .style_in_depot(IntCompactDescr::from_int(i64::from(offer.item)).id)
        } else {
            account
                .progression
                .depot
                .get(&offer.item)
                .copied()
                .unwrap_or_default()
        }
    }

    pub(crate) fn store_item_facts<'a>(
        &'a self,
        account: &AccountSnapshot,
        tiers: &std::collections::BTreeMap<u8, i64>,
        offer: &StoreOffer,
    ) -> StoreItemFacts<'a> {
        let descriptor = IntCompactDescr::from_int(i64::from(offer.item));
        if offer.category.is_vehicle()
            && let Some(vehicle) = self.offers.get(&offer.item)
        {
            return StoreItemFacts::Vehicle {
                key: &vehicle.key,
                researched_tier: tiers.get(&descriptor.nation).copied(),
            };
        }
        if offer.category.is_style()
            && let (id, Some(limit)) = self.store_style_rules(offer.item)
        {
            return StoreItemFacts::LimitedStock {
                owned: account.progression.cosmetics.style_owned(id),
                limit,
            };
        }
        if offer.category == StoreCategory::CrewSkins
            && let Some(limit) = self
                .crew_skins
                .get(&descriptor.id)
                .and_then(|skin| skin.max_owned)
        {
            let owned = self
                .crew_skin_counts(account)
                .get(&descriptor.id)
                .copied()
                .unwrap_or_default();
            return StoreItemFacts::LimitedStock { owned, limit };
        }
        StoreItemFacts::Unrestricted
    }

    pub(crate) fn store_style_rules(&self, item: i32) -> (u16, Option<u32>) {
        let id = IntCompactDescr::from_int(i64::from(item)).id;
        (id, self.cosmetics.store_style_limit(id))
    }

    pub(crate) fn researched_tier_for_vehicle(
        &self,
        account: &AccountSnapshot,
        item: i32,
    ) -> Option<i64> {
        let nation = IntCompactDescr::from_int(i64::from(item)).nation;
        self.max_researched_tiers(account).get(&nation).copied()
    }
}

impl StorePurchaseCatalog for GarageCatalog {
    fn eligibility_facts(
        &self,
        account: &AccountSnapshot,
        offer: &StoreOffer,
    ) -> StoreItemFacts<'_> {
        let tiers = if offer.category == StoreCategory::CollectorsVehicles {
            self.max_researched_tiers(account)
        } else {
            Default::default()
        };
        self.store_item_facts(account, &tiers, offer)
    }

    fn fulfillment(
        &self,
        account: &AccountSnapshot,
        offer: &StoreOffer,
    ) -> Result<StoreFulfillment<'_>, ProgressionError> {
        Ok(match offer.category {
            StoreCategory::PremiumAccount => StoreFulfillment::Premium {
                days: offer
                    .item
                    .checked_neg()
                    .ok_or(ProgressionError::InvalidRequest)?,
            },
            StoreCategory::PremiumVehicles
            | StoreCategory::CollectorsVehicles
            | StoreCategory::BondVehicles => StoreFulfillment::Vehicle {
                rules: self
                    .purchase_rules(offer.item)
                    .map_err(Self::catalog_failure)?,
                roster: self.crew_roster(account).map_err(Self::catalog_failure)?,
            },
            StoreCategory::Styles2d | StoreCategory::Styles3d => {
                let (id, limit) = self.store_style_rules(offer.item);
                StoreFulfillment::Style { id, limit }
            }
            StoreCategory::CrewSkins => StoreFulfillment::CrewSkin(self),
            StoreCategory::Equipment | StoreCategory::ImprovedEquipment => {
                StoreFulfillment::Equipment(&self.equipment)
            }
            StoreCategory::Consumables => StoreFulfillment::Consumable(&self.consumables),
            StoreCategory::CrewDirectives | StoreCategory::EquipmentDirectives => {
                StoreFulfillment::Directive(&self.directives)
            }
        })
    }
}

#[derive(serde::Serialize)]
pub struct StoreListing {
    #[serde(flatten)]
    pub offer: StoreOffer,
    pub in_depot: u32,
    pub availability: StoreAvailability,
}

impl GarageCatalog {
    #[tracing::instrument(name = "accounts.store.catalog", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = snapshot.id, input.revision = snapshot.revision, output.offers.count = self.store_offers().len()))]
    pub fn store_listings(&self, snapshot: &AccountSnapshot) -> Vec<StoreListing> {
        let tiers = self.max_researched_tiers(snapshot);
        self.store_offers()
            .iter()
            .map(|offer| StoreListing {
                in_depot: self.store_depot_count(snapshot, offer),
                availability: match offer
                    .check_eligibility(snapshot, self.store_item_facts(snapshot, &tiers, offer))
                {
                    Ok(()) => StoreAvailability::Available,
                    Err(reason) => StoreAvailability::Restricted(reason),
                },
                offer: offer.clone(),
            })
            .collect()
    }
}
