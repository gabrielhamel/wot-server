use super::{AccountSnapshot, EquipmentPrice, ProgressionError};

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

#[derive(Debug, thiserror::Error)]
pub enum StoreOrderError {
    #[error("The offer or account changed. Review the current price and try again.")]
    Stale,
    #[error("This offer is unavailable.")]
    Unavailable,
    #[error("Research a Tech Tree vehicle of this tier or higher in the same nation.")]
    ResearchRequired,
    #[error(transparent)]
    Purchase(#[from] ProgressionError),
}

pub(crate) fn collector_tier_unlocked(
    researched_tier: Option<i64>,
    offer_tier: Option<i64>,
) -> bool {
    offer_tier.is_some_and(|tier| researched_tier.unwrap_or(1) >= tier)
}
