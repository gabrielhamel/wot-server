use super::{GarageCatalog, items::IntCompactDescr};
use crate::{AccountSnapshot, StoreCategory, StoreOffer};

mod catalog;
pub(super) use catalog::{listing, load};

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreAvailability {
    Available,
    InsufficientFunds,
    ResearchRequired,
    InGarage,
    GarageFull,
    OwnershipLimit,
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

    pub fn store_availability(
        &self,
        account: &AccountSnapshot,
        tiers: &std::collections::BTreeMap<u8, i64>,
        offer: &StoreOffer,
    ) -> StoreAvailability {
        if offer.category.is_vehicle()
            && let Some(vehicle) = self.offers.get(&offer.item)
        {
            if account
                .vehicles
                .iter()
                .any(|owned| owned.catalog_key == vehicle.key)
            {
                return StoreAvailability::InGarage;
            }
            if offer.category == StoreCategory::CollectorsVehicles
                && !Self::collector_unlocked(tiers, offer.item, offer.tier)
            {
                return StoreAvailability::ResearchRequired;
            }
            if account.vehicle_slots_full() {
                return StoreAvailability::GarageFull;
            }
        }
        if offer.category.is_style() {
            let (id, limit) = self.store_style_rules(offer.item);
            if limit.is_some_and(|limit| account.progression.cosmetics.style_owned(id) >= limit) {
                return StoreAvailability::OwnershipLimit;
            }
        }
        if offer.category == StoreCategory::CrewSkins {
            let id = IntCompactDescr::from_int(i64::from(offer.item)).id;
            if self
                .crew_skins
                .get(&id)
                .and_then(|skin| skin.max_owned)
                .is_some_and(|limit| {
                    self.crew_skin_counts(account)
                        .get(&id)
                        .copied()
                        .unwrap_or_default()
                        >= limit
                })
            {
                return StoreAvailability::OwnershipLimit;
            }
        }
        if offer.price.available(account) < offer.price.amount() {
            return StoreAvailability::InsufficientFunds;
        }
        StoreAvailability::Available
    }

    pub(crate) fn store_style_rules(&self, item: i32) -> (u16, Option<u32>) {
        let id = IntCompactDescr::from_int(i64::from(item)).id;
        (id, self.cosmetics.store_style_limit(id))
    }

    pub(crate) fn store_vehicle_researched_tier(
        &self,
        account: &AccountSnapshot,
        item: i32,
    ) -> Option<i64> {
        let nation = IntCompactDescr::from_int(i64::from(item)).nation;
        self.max_researched_tiers(account).get(&nation).copied()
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
                availability: self.store_availability(snapshot, &tiers, offer),
                offer: offer.clone(),
            })
            .collect()
    }
}
