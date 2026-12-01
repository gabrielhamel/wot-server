use super::{GarageCatalog, cosmetic_catalog::StyleDimension};
use crate::{AccountSnapshot, CosmeticKind, DepotGrantKind, PlayerGrant, ProgressionChange};
use std::collections::BTreeMap;
use wot_platform::client_formats::pickle::Value;

pub struct VehicleCatalogEntry<'a> {
    pub id: i32,
    pub key: &'a str,
    pub name: &'a str,
    pub tier: Option<i64>,
}

pub struct CosmeticGrantEntry<'a> {
    pub id: u16,
    pub name: &'a str,
    pub max_owned: Option<u32>,
}

impl GarageCatalog {
    pub fn grantable_vehicles(&self) -> impl Iterator<Item = VehicleCatalogEntry<'_>> {
        self.offers
            .iter()
            .filter(|(_, offer)| offer.grantable())
            .map(|(&id, offer)| VehicleCatalogEntry {
                id,
                key: &offer.key,
                name: &offer.name,
                tier: offer.level,
            })
    }

    pub fn vehicle_catalog_entry(&self, key: &str) -> Option<VehicleCatalogEntry<'_>> {
        let id = *self.keys.get(key)?;
        let offer = self.offers.get(&id)?;
        Some(VehicleCatalogEntry {
            id,
            key: &offer.key,
            name: &offer.name,
            tier: offer.level,
        })
    }

    pub fn grantable_crew_books(&self) -> impl Iterator<Item = (i32, &str)> {
        self.crew_books
            .iter()
            .map(|(&id, book)| (id, book.name.as_str()))
    }

    pub fn grantable_improved_equipment(&self) -> impl Iterator<Item = (i32, &str)> {
        self.equipment_grants
            .improved
            .iter()
            .map(|(&id, name)| (id, name.as_str()))
    }

    pub fn grantable_bounty_equipment(&self) -> impl Iterator<Item = (i32, &str)> {
        self.equipment_grants
            .bounty
            .iter()
            .map(|(&id, name)| (id, name.as_str()))
    }

    pub fn grantable_experimental_equipment(&self) -> impl Iterator<Item = (i32, &str)> {
        self.equipment_grants
            .experimental
            .iter()
            .map(|(&id, name)| (id, name.as_str()))
    }

    pub fn grantable_styles_2d(&self) -> impl Iterator<Item = CosmeticGrantEntry<'_>> {
        self.grantable_styles(StyleDimension::Two)
    }

    pub fn grantable_styles_3d(&self) -> impl Iterator<Item = CosmeticGrantEntry<'_>> {
        self.grantable_styles(StyleDimension::Three)
    }

    fn grantable_styles(
        &self,
        dimension: StyleDimension,
    ) -> impl Iterator<Item = CosmeticGrantEntry<'_>> {
        self.cosmetic_grant_entries(CosmeticKind::Style)
            .filter(move |entry| self.cosmetics.style_dimension(entry.id) == Some(dimension))
    }

    pub(crate) fn style_counts(
        &self,
        snapshot: &AccountSnapshot,
    ) -> (BTreeMap<u16, u32>, BTreeMap<u16, u32>) {
        let mut styles_2d = BTreeMap::new();
        let mut styles_3d = BTreeMap::new();
        if let Some(styles) = snapshot
            .progression
            .cosmetics
            .owned()
            .get(&CosmeticKind::Style)
        {
            for (&id, &count) in styles {
                match self.cosmetics.style_dimension(id) {
                    Some(StyleDimension::Two) => {
                        styles_2d.insert(id, count);
                    }
                    Some(StyleDimension::Three) => {
                        styles_3d.insert(id, count);
                    }
                    None => {}
                }
            }
        }
        (styles_2d, styles_3d)
    }

    pub fn grantable_crew_skins(&self) -> impl Iterator<Item = CosmeticGrantEntry<'_>> {
        self.crew_skins
            .iter()
            .filter(|(_, skin)| skin.eu)
            .map(|(&id, skin)| CosmeticGrantEntry {
                id,
                name: &skin.name,
                max_owned: skin.max_owned,
            })
    }

    pub fn grantable_attachments(&self) -> impl Iterator<Item = CosmeticGrantEntry<'_>> {
        self.cosmetic_grant_entries(CosmeticKind::Attachment)
    }

    pub fn grantable_stat_trackers(&self) -> impl Iterator<Item = CosmeticGrantEntry<'_>> {
        self.cosmetic_grant_entries(CosmeticKind::StatTracker)
    }

    fn cosmetic_grant_entries(
        &self,
        kind: CosmeticKind,
    ) -> impl Iterator<Item = CosmeticGrantEntry<'_>> {
        self.cosmetics
            .grantable_cosmetics(kind)
            .map(|(id, name, max_owned)| CosmeticGrantEntry {
                id,
                name,
                max_owned,
            })
    }

    pub fn stat_tracker_options(
        &self,
        snapshot: &AccountSnapshot,
        inventory_id: i64,
    ) -> Option<(i32, Vec<u16>)> {
        let (vehicle_type, _, rules) = self
            .vehicle_cosmetic_rules(snapshot, inventory_id, Some(CosmeticKind::StatTracker))
            .ok()?;
        Some((vehicle_type, rules.into_keys().map(|(_, id)| id).collect()))
    }

    pub(crate) fn grantable_depot_item(&self, kind: DepotGrantKind, item: i32) -> bool {
        match kind {
            DepotGrantKind::CrewBook => self.crew_books.contains_key(&item),
            DepotGrantKind::ImprovedEquipment => self.equipment_grants.improved.contains_key(&item),
            DepotGrantKind::BountyEquipment => self.equipment_grants.bounty.contains_key(&item),
            DepotGrantKind::ExperimentalEquipment => {
                self.equipment_grants.experimental.contains_key(&item)
            }
        }
    }

    pub(crate) fn style_grant_limit(
        &self,
        id: u16,
        three_dimensional: bool,
    ) -> Option<Option<u32>> {
        let dimension = if three_dimensional {
            StyleDimension::Three
        } else {
            StyleDimension::Two
        };
        self.cosmetics.style_grant_limit(id, dimension)
    }

    pub(crate) fn grantable_crew_skin_item(&self, id: u16) -> Option<i32> {
        self.crew_skins.get(&id).filter(|skin| skin.eu)?;
        i32::try_from(super::crew_skins::descriptor(id).to_int()).ok()
    }

    pub(crate) fn attachment_grant_limit(&self, id: u16) -> Option<Option<u32>> {
        Some(
            self.cosmetics
                .grantable_rule((CosmeticKind::Attachment, id))?
                .max_owned,
        )
    }

    pub(crate) fn stat_tracker_grant_limit(
        &self,
        snapshot: &AccountSnapshot,
        vehicle: i64,
        id: u16,
    ) -> Option<(i32, Option<u32>)> {
        let (vehicle_type, _, rules) = self
            .vehicle_cosmetic_rules(snapshot, vehicle, Some(CosmeticKind::StatTracker))
            .ok()?;
        let limit = rules.get(&(CosmeticKind::StatTracker, id))?.max_owned;
        Some((vehicle_type, limit))
    }

    pub(crate) fn grantable_vehicle_key(&self, vehicle: i32) -> Option<&str> {
        let offer = self
            .offers
            .get(&vehicle)
            .filter(|offer| offer.grantable())?;
        Some(&offer.key)
    }

    pub fn grant_diff(
        &self,
        previous: &AccountSnapshot,
        change: &ProgressionChange,
        grant: PlayerGrant,
    ) -> anyhow::Result<Value> {
        match grant {
            PlayerGrant::Currency { currency, .. } => {
                use crate::GrantCurrency;
                let key = match currency {
                    GrantCurrency::Credits => "credits",
                    GrantCurrency::Gold => "gold",
                    GrantCurrency::Bonds => "crystal",
                    GrantCurrency::FreeXp => "freeXP",
                    GrantCurrency::EquipmentComponents => "equipCoin",
                };
                Ok(wot_platform::pickle!({
                    "prevRev": (change.previous_revision),
                    "rev": (change.snapshot.revision),
                    "stats": {(key): (currency.balance(&change.snapshot.balances))}
                }))
            }
            PlayerGrant::Vehicle { .. }
            | PlayerGrant::Style2d { .. }
            | PlayerGrant::Style3d { .. }
            | PlayerGrant::CrewSkin { .. }
            | PlayerGrant::SpecialRecruit { .. }
            | PlayerGrant::CrewBook { .. }
            | PlayerGrant::ImprovedEquipment { .. }
            | PlayerGrant::BountyEquipment { .. }
            | PlayerGrant::ExperimentalEquipment { .. }
            | PlayerGrant::Attachment { .. }
            | PlayerGrant::StatTracker { .. } => self.progression_diff(previous, change),
        }
    }
}
