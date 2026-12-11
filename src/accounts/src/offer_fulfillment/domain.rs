use crate::{AccountSnapshot, EquipmentPrice, ProgressionError};

/// Store assortment and prices supplied when the garage catalog is built.
pub struct StoreCatalogTerms {
    pub bond_vehicles: &'static [BondVehicleOffer],
    pub crew_skin_gold_price: fn(u16) -> Option<u32>,
    /// Classify a resource-priced directive for the Store assortment.
    pub directive_category: fn(u16, StorePrice) -> Option<StoreCategory>,
}

/// Store-supplied terms for a vehicle identified by its resource catalog key.
pub struct BondVehicleOffer {
    pub(crate) vehicle_key: &'static str,
    pub(crate) name: &'static str,
    pub(crate) bonds: u32,
}

impl BondVehicleOffer {
    pub const fn new(vehicle_key: &'static str, name: &'static str, bonds: u32) -> Self {
        Self {
            vehicle_key,
            name,
            bonds,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(
    tag = "currency",
    content = "amount",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum StorePrice {
    Credits(i64),
    Gold(i64),
    Bonds(i64),
}

impl StorePrice {
    pub fn currency(self) -> &'static str {
        match self {
            Self::Credits(_) => "credits",
            Self::Gold(_) => "gold",
            Self::Bonds(_) => "bonds",
        }
    }

    pub fn amount(self) -> i64 {
        match self {
            Self::Credits(amount) | Self::Gold(amount) | Self::Bonds(amount) => amount,
        }
    }

    pub(crate) fn available(self, account: &AccountSnapshot) -> i64 {
        match self {
            Self::Credits(_) => account.balances.credits,
            Self::Gold(_) => account.balances.gold,
            Self::Bonds(_) => account.balances.bonds,
        }
    }

    pub(crate) fn charge(self, account: &mut AccountSnapshot) -> Result<(), ProgressionError> {
        match self {
            Self::Credits(amount) => EquipmentPrice::Credits(amount),
            Self::Gold(amount) => EquipmentPrice::Gold(amount),
            Self::Bonds(amount) => EquipmentPrice::Bonds(amount),
        }
        .charge(&mut account.balances, 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreCategory {
    PremiumAccount,
    PremiumVehicles,
    CollectorsVehicles,
    CrewSkins,
    Styles2d,
    Styles3d,
    Equipment,
    Consumables,
    CrewDirectives,
    BondVehicles,
    ImprovedEquipment,
    EquipmentDirectives,
}

impl StoreCategory {
    pub(crate) fn is_style(self) -> bool {
        matches!(self, Self::Styles2d | Self::Styles3d)
    }

    pub(crate) fn is_vehicle(self) -> bool {
        matches!(
            self,
            Self::PremiumVehicles | Self::CollectorsVehicles | Self::BondVehicles
        )
    }
}

#[derive(Clone, serde::Serialize)]
pub struct StoreOffer {
    pub item: i32,
    pub name: String,
    pub category: StoreCategory,
    pub price: StorePrice,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nation: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<i64>,
}

/// Facts about the target inventory item used for both catalog and checkout.
pub(crate) enum StoreItemFacts<'a> {
    Vehicle {
        key: &'a str,
        researched_tier: Option<i64>,
    },
    LimitedStock {
        owned: u32,
        limit: u32,
    },
    Unrestricted,
}

impl StoreOffer {
    pub(super) fn check_eligibility(
        &self,
        account: &AccountSnapshot,
        facts: StoreItemFacts<'_>,
    ) -> Result<(), StoreRestriction> {
        match facts {
            StoreItemFacts::Vehicle {
                key,
                researched_tier,
            } => {
                if account
                    .vehicles
                    .iter()
                    .any(|owned| owned.catalog_key == key)
                {
                    return Err(StoreRestriction::InGarage);
                }
                if self.category == StoreCategory::CollectorsVehicles
                    && !collector_tier_unlocked(researched_tier, self.tier)
                {
                    return Err(StoreRestriction::ResearchRequired);
                }
                if account.vehicle_slots_full() {
                    return Err(StoreRestriction::GarageFull);
                }
            }
            StoreItemFacts::LimitedStock { owned, limit } if owned >= limit => {
                return Err(StoreRestriction::OwnershipLimit);
            }
            _ => {}
        }
        if self.price.available(account) < self.price.amount() {
            return Err(StoreRestriction::InsufficientFunds);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreRestriction {
    InsufficientFunds,
    ResearchRequired,
    InGarage,
    GarageFull,
    OwnershipLimit,
}

impl std::fmt::Display for StoreRestriction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}
impl std::error::Error for StoreRestriction {}

impl StoreRestriction {
    pub fn message(self) -> &'static str {
        match self {
            Self::InsufficientFunds => "You need more funds for this offer.",
            Self::ResearchRequired => {
                "Research a Tech Tree vehicle of this tier or higher in the same nation."
            }
            Self::InGarage => "This vehicle is already in your garage.",
            Self::GarageFull => "You need a free garage slot for this vehicle.",
            Self::OwnershipLimit => "You already own the maximum number of copies of this item.",
        }
    }

    pub fn outcome(self) -> &'static str {
        match self {
            Self::InsufficientFunds => "insufficient_funds",
            Self::ResearchRequired => "research_required",
            Self::InGarage => "in_garage",
            Self::GarageFull => "garage_full",
            Self::OwnershipLimit => "ownership_limit",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StoreOrderError {
    #[error("The offer or account changed. Review the current price and try again.")]
    Stale,
    #[error("This offer is unavailable.")]
    Unavailable,
    #[error(transparent)]
    Restricted(#[from] StoreRestriction),
    #[error(transparent)]
    Purchase(#[from] ProgressionError),
}

pub(crate) fn collector_tier_unlocked(
    researched_tier: Option<i64>,
    offer_tier: Option<i64>,
) -> bool {
    offer_tier.is_some_and(|tier| researched_tier.unwrap_or(1) >= tier)
}
