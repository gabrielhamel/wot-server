use super::{GarageCatalog, items};
use crate::{
    AccountSnapshot, ProgressionChange, ProgressionCommand, ProgressionError,
    application::{
        garage::{DepotStockItem, GarageDelta, GarageProgressionStats},
        progression::{NativeDepotKind, NativeDepotOffer, NativeVehicleOffer},
    },
};
use std::collections::{BTreeMap, BTreeSet};
use wot_platform::client_formats::pickle::Value;

impl GarageCatalog {
    pub(crate) fn native_depot_offer(&self, item: i32) -> Option<NativeDepotOffer> {
        let descriptor = items::IntCompactDescr::from_int(i64::from(item));
        if descriptor.to_int() != i64::from(item) {
            return None;
        }
        let kind = match descriptor.item_type {
            items::item_type::CREW_BOOK => NativeDepotKind::CrewBook,
            items::item_type::CREW_SKIN => NativeDepotKind::CrewSkin,
            items::item_type::CHASSIS..=items::item_type::RADIO => NativeDepotKind::Module,
            _ => return None,
        };
        let credits_each = self
            .prices
            .prices
            .iter()
            .find(|(id, _)| *id == descriptor)
            .filter(|(id, price)| {
                price.currency == "credits"
                    && price.amount >= 0
                    && !self.prices.not_in_shop.contains(id)
            })
            .map(|(_, price)| price.amount);
        Some(NativeDepotOffer { kind, credits_each })
    }

    pub(crate) fn native_equipment_item(&self, item: i32) -> bool {
        items::IntCompactDescr::from_int(i64::from(item)).item_type
            == items::item_type::OPTIONAL_DEVICE
    }

    pub(crate) fn native_vehicle_offer(&self, vehicle: i32) -> Option<NativeVehicleOffer<'_>> {
        let offer = self.offers.get(&vehicle)?;
        Some(NativeVehicleOffer {
            key: &offer.key,
            collector: offer.tags.contains("collectorVehicle"),
            tier: offer.level,
            requires_research: offer.requires_research,
            for_sale: offer.price.is_some(),
        })
    }

    pub(crate) fn equipment_rules(&self) -> &crate::EquipmentRules {
        &self.equipment
    }

    pub(crate) fn directive_rules(&self) -> &crate::DirectiveRules {
        &self.directives
    }

    pub(crate) fn consumable_rules(&self) -> &crate::ConsumableRules {
        &self.consumables
    }

    pub(crate) fn attachment_fits(
        &self,
        slots: &crate::VehicleCosmeticSlots,
        slot: u16,
        attachment: &crate::Attachment,
    ) -> bool {
        self.cosmetics.attachment_fits(slots, slot, attachment)
    }

    pub(super) fn elite_vehicles(
        &self,
        snapshot: &AccountSnapshot,
        defaults: &BTreeSet<i32>,
    ) -> anyhow::Result<BTreeSet<i32>> {
        let mut elite = BTreeSet::new();
        for owned in &snapshot.vehicles {
            let template = self.vehicle(&owned.catalog_key)?;
            if template.is_elite(defaults, &snapshot.progression.unlocks) {
                elite.insert(template.modules.rules.vehicle);
            }
        }
        Ok(elite)
    }

    pub(crate) fn default_unlocks(
        &self,
        snapshot: &AccountSnapshot,
    ) -> anyhow::Result<BTreeSet<i32>> {
        let mut keys: BTreeSet<_> = snapshot
            .vehicles
            .iter()
            .map(|v| v.catalog_key.as_str())
            .collect();
        for id in &snapshot.progression.unlocks {
            if let Some(offer) = self.offers.get(id) {
                keys.insert(&offer.key);
            }
        }
        let mut unlocks = BTreeSet::new();
        for key in keys {
            let template = self.vehicle(key)?;
            unlocks.insert(template.modules.rules.vehicle);
            unlocks.extend(template.modules.rules.stock.values());
        }
        Ok(unlocks)
    }

    pub(crate) fn owned_vehicle_template(
        &self,
        snapshot: &AccountSnapshot,
        inventory_id: i64,
    ) -> Result<std::sync::Arc<super::CatalogVehicle>, ProgressionError> {
        let owned = snapshot
            .vehicles
            .iter()
            .find(|owned| owned.inventory_id == inventory_id)
            .ok_or(ProgressionError::VehicleNotFound)?;
        self.vehicle(&owned.catalog_key)
            .map_err(Self::catalog_failure)
    }

    pub(crate) fn depot_grant_delta(
        &self,
        stock: &crate::GrantedDepotStock,
        snapshot: &AccountSnapshot,
    ) -> anyhow::Result<GarageDelta> {
        let descriptor = items::IntCompactDescr::from_int(i64::from(stock.item));
        let item = match descriptor.item_type {
            items::item_type::CREW_BOOK => DepotStockItem::CrewBook(stock.item),
            items::item_type::OPTIONAL_DEVICE => DepotStockItem::Equipment(stock.item),
            items::item_type::CREW_SKIN => DepotStockItem::CrewSkin(descriptor.id),
            _ => anyhow::bail!("Unsupported depot grant item {}", stock.item),
        };
        let stats = self.progression_stats(
            snapshot,
            snapshot.crew.remaining_member_capacity(),
            self.default_unlocks(snapshot)?,
        );
        Ok(GarageDelta::DepotStock {
            item,
            total: stock.total,
            stats: Box::new(stats),
        })
    }

    fn progression_stats(
        &self,
        snapshot: &AccountSnapshot,
        remaining_crew_capacity: i64,
        mut unlocks: BTreeSet<i32>,
    ) -> GarageProgressionStats {
        unlocks.extend(&snapshot.progression.unlocks);
        GarageProgressionStats {
            balances: snapshot.balances.clone(),
            remaining_crew_capacity,
            unlocks,
            max_researched_tiers: self.max_researched_tiers(snapshot),
            vehicle_xp: snapshot.progression.vehicle_xp.clone(),
        }
    }

    #[tracing::instrument(name = "accounts.progression.progression_diff", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = change.snapshot.id, input.previous_revision = change.previous_revision), err)]
    pub fn progression_diff(
        &self,
        previous: &AccountSnapshot,
        change: &ProgressionChange,
    ) -> anyhow::Result<Value> {
        let next = &change.snapshot;
        let mut inventory = BTreeMap::new();
        for kind in (items::item_type::CHASSIS..=items::item_type::EQUIPMENT)
            .chain([items::item_type::CREW_BOOK])
        {
            if kind == items::item_type::TANKMAN {
                continue;
            }
            let (old, new) = if kind == items::item_type::SHELL {
                (&previous.depot_shells, &next.depot_shells)
            } else {
                (&previous.progression.depot, &next.progression.depot)
            };
            let mut diff = BTreeMap::new();
            for id in old.keys().chain(new.keys()) {
                if items::IntCompactDescr::from_int(i64::from(*id)).item_type != kind {
                    continue;
                }
                if old.get(id) != new.get(id) {
                    diff.insert(
                        Value::from(*id),
                        new.get(id).map_or(Value::None, |&count| Value::from(count)),
                    );
                }
            }
            if !diff.is_empty() {
                inventory.insert(Value::from(i32::from(kind)), Value::Dict(diff));
            }
        }
        let mut descriptors = BTreeMap::new();
        let mut shells = BTreeMap::new();
        let mut layouts = BTreeMap::new();
        let mut equipment_layouts = BTreeMap::new();
        let mut consumables = BTreeMap::new();
        let mut consumable_layouts = BTreeMap::new();
        let mut boosters = BTreeMap::new();
        let mut booster_layouts = BTreeMap::new();
        let mut settings = BTreeMap::new();
        let crew = &next.crew;
        let previous_vehicles: BTreeMap<_, _> = previous
            .vehicles
            .iter()
            .map(|vehicle| (vehicle.inventory_id, vehicle))
            .collect();
        for owned in &next.vehicles {
            if change.acquired_vehicle() == Some(owned.inventory_id) {
                continue;
            }
            let modules_changed = previous.progression.installed.get(&owned.inventory_id)
                != next.progression.installed.get(&owned.inventory_id);
            let equipment_changed = previous.progression.equipment_layout(owned.inventory_id)
                != next.progression.equipment_layout(owned.inventory_id);
            let old_directive = previous.progression.directive_slot(owned.inventory_id);
            let new_directive = next.progression.directive_slot(owned.inventory_id);
            let directive_changed = old_directive.installed != new_directive.installed;
            let old_consumables = previous.progression.vehicle_consumables(owned.inventory_id);
            let new_consumables = next.progression.vehicle_consumables(owned.inventory_id);
            let consumables_changed = old_consumables.layout != new_consumables.layout;
            let ammunition_changed = modules_changed
                || previous_vehicles
                    .get(&owned.inventory_id)
                    .is_some_and(|vehicle| vehicle.ammunition != owned.ammunition);
            if old_directive.auto_resupply != new_directive.auto_resupply
                || old_consumables.auto_resupply != new_consumables.auto_resupply
            {
                settings.insert(
                    Value::from(owned.inventory_id),
                    Value::from(super::account::vehicle_settings(
                        crew,
                        &next.progression,
                        owned.inventory_id,
                    )),
                );
            }
            if !ammunition_changed
                && !equipment_changed
                && !directive_changed
                && !consumables_changed
            {
                continue;
            }
            let vehicle = self.vehicle(&owned.catalog_key)?.project(owned, next)?;
            let id = Value::from(owned.inventory_id);
            if modules_changed || equipment_changed {
                descriptors.insert(id.clone(), Value::Bytes(vehicle.descr.encode()));
            }
            let replacement = Value::Tuple(vec![id.clone(), Value::from("_r")]);
            if ammunition_changed {
                shells.insert(id.clone(), vehicle.shells_value());
                layouts.insert(replacement.clone(), vehicle.shells_layout_value());
            }
            if equipment_changed {
                equipment_layouts.insert(replacement.clone(), vehicle.equipment_layout_value());
            }
            if consumables_changed {
                consumables.insert(id.clone(), vehicle.consumables_value());
                consumable_layouts.insert(replacement.clone(), vehicle.consumables_layout_value());
            }
            if directive_changed {
                boosters.insert(id, vehicle.directives_value());
                booster_layouts.insert(replacement, vehicle.directives_layout_value());
            }
        }
        let vehicle_tables: BTreeMap<_, _> = [
            ("compDescr", descriptors),
            ("shells", shells),
            ("shellsLayout", layouts),
            ("devicesLayout", equipment_layouts),
            ("eqs", consumables),
            ("eqsLayout", consumable_layouts),
            ("boosters", boosters),
            ("boostersLayout", booster_layouts),
            ("settings", settings),
        ]
        .into_iter()
        .filter(|(_, rows)| !rows.is_empty())
        .map(|(name, rows)| (Value::from(name), Value::Dict(rows)))
        .collect();
        if !vehicle_tables.is_empty() {
            inventory.insert(Value::from(1), Value::Dict(vehicle_tables));
        }
        let mut recycle_bin = Value::Dict(BTreeMap::new());
        if change.acquired_vehicle().is_some()
            || change.sold_vehicle().is_some()
            || previous.crew != next.crew
        {
            inventory.extend(self.crew_inventory_diff(previous, next)?);
        }
        if previous.crew != next.crew {
            let previous = super::crew::recycle_rows(&previous.crew);
            let next = super::crew::recycle_rows(&next.crew);
            if previous != next {
                recycle_bin = wot_platform::pickle!({"tankmen": {"buffer": (Value::Dict(changed_rows(&previous, &next)))}});
            }
        }
        if previous.crew != next.crew || previous.progression.depot != next.progression.depot {
            let old = super::crew_skins::inventory(&previous.crew, &previous.progression.depot);
            let new = super::crew_skins::inventory(&next.crew, &next.progression.depot);
            let tables = changed_tables(Some(&old), &new);
            if !tables.is_empty() {
                inventory.insert(
                    Value::from(i32::from(items::item_type::CREW_SKIN)),
                    Value::Dict(tables),
                );
            }
        }
        if previous.progression.cosmetics != next.progression.cosmetics
            || change.acquired_vehicle().is_some()
            || change.sold_vehicle().is_some()
        {
            let project = |snapshot: &AccountSnapshot| {
                let vehicle_types = snapshot
                    .vehicles
                    .iter()
                    .filter_map(|vehicle| {
                        Some((vehicle.inventory_id, *self.keys.get(&vehicle.catalog_key)?))
                    })
                    .collect();
                super::cosmetic_inventory::CosmeticInventory::project(
                    &snapshot.progression.cosmetics,
                    &vehicle_types,
                    snapshot.vehicles.iter().filter_map(|vehicle| {
                        Some((
                            *vehicle_types.get(&vehicle.inventory_id)?,
                            self.locked_style(&vehicle.catalog_key)?,
                        ))
                    }),
                )
            };
            let changes = project(next).diff(&project(previous));
            if !changes.is_empty() {
                inventory.insert(
                    Value::from(i32::from(items::item_type::CUSTOMIZATION)),
                    Value::Dict(changes),
                );
            }
        }
        let remaining_crew_capacity = crew.remaining_member_capacity();
        let unlocks = self.default_unlocks(next)?;
        let (elite_key, elite) = if change.sold_vehicle().is_some() {
            (
                Value::Tuple(vec![Value::from("eliteVehicles"), Value::from("_r")]),
                self.elite_vehicles(next, &unlocks)?
                    .into_iter()
                    .map(Value::from)
                    .collect(),
            )
        } else if change.acquired_vehicle().is_some()
            || previous.progression.unlocks != next.progression.unlocks
        {
            let previous_elite = self.elite_vehicles(previous, &self.default_unlocks(previous)?)?;
            let added = self
                .elite_vehicles(next, &unlocks)?
                .difference(&previous_elite)
                .copied()
                .map(Value::from)
                .collect();
            (Value::from("eliteVehicles"), added)
        } else {
            (Value::from("eliteVehicles"), BTreeSet::new())
        };
        let mut stats = self
            .progression_stats(next, remaining_crew_capacity, unlocks)
            .encode_with_elite_vehicles(elite_key, elite);
        if previous
            .progression
            .multiplied_vehicles()
            .ne(next.progression.multiplied_vehicles())
            && let Value::Dict(values) = &mut stats
        {
            values.insert(
                Value::Tuple(vec![Value::from("multipliedXPVehs"), Value::from("_r")]),
                Value::Set(
                    next.progression
                        .multiplied_vehicles()
                        .map(Value::from)
                        .collect(),
                ),
            );
        }
        let mut diff = wot_platform::pickle!({
            "prevRev": (change.previous_revision), "rev": (next.revision),
            "inventory": (Value::Dict(inventory)), "recycleBin": (recycle_bin), "stats": stats
        });
        if previous.progression.premium_expires_at != next.progression.premium_expires_at
            && let Value::Dict(diff) = &mut diff
        {
            diff.insert(
                Value::from("premium"),
                super::account::premium_info(next.active_premium_until()),
            );
        }
        Ok(diff)
    }
    fn crew_inventory_diff(
        &self,
        previous: &AccountSnapshot,
        next: &AccountSnapshot,
    ) -> anyhow::Result<BTreeMap<Value, Value>> {
        let Value::Dict(old) = self.project_account(previous)?.inventory() else {
            anyhow::bail!("Invalid previous inventory");
        };
        let Value::Dict(new) = self.project_account(next)?.inventory() else {
            anyhow::bail!("Invalid next inventory");
        };
        let mut result = BTreeMap::new();
        for kind in [1, 8] {
            let key = Value::from(kind);
            if let Some(tables) = new.get(&key) {
                let changes = changed_tables(old.get(&key), tables);
                if !changes.is_empty() {
                    result.insert(key, Value::Dict(changes));
                }
            }
        }
        Ok(result)
    }

    pub fn progression_response(
        &self,
        previous: &AccountSnapshot,
        change: &ProgressionChange,
        command: &ProgressionCommand,
    ) -> Value {
        if let Some(id) = change.hired_crew_member
            && let Some(member) = change.snapshot.crew.members.get(&id)
        {
            return wot_platform::pickle!({
                "tmanInvID": (id),
                "tmanCompDescr": (Value::Bytes(super::crew::crew_descriptor(member))),
            });
        }
        match command {
            ProgressionCommand::FillConsumables { .. } => {
                let purchases = change
                    .consumable_purchases
                    .iter()
                    .map(|purchase| {
                        wot_platform::pickle!((
                            (purchase.item),
                            ((purchase.cost.credits), (purchase.cost.gold)),
                            1
                        ))
                    })
                    .collect();
                wot_platform::pickle!({
                    "eqs": (Value::List(purchases)),
                    "shells": (super::account::shell_purchases_value(&change.shell_purchases)),
                })
            }
            ProgressionCommand::Crew(crate::CrewCommand::Train { free_xp, .. }) => {
                wot_platform::pickle!([("freeXP", (*free_xp))])
            }
            ProgressionCommand::Crew(crate::CrewCommand::UseBook { book, count, .. }) => {
                wot_platform::pickle!([((*book), (*count))])
            }
            ProgressionCommand::Crew(crate::CrewCommand::ConvertUndertrained) => {
                let old = previous.crew.members.len();
                let new = change.snapshot.crew.members.len();
                wot_platform::pickle!({"count": (old.saturating_sub(new) as i64)})
            }
            _ => wot_platform::pickle!({}),
        }
    }
}

impl GarageProgressionStats {
    /// Native depot grants carry the current statistics and an empty set of newly elite vehicles.
    pub fn into_native_depot_stats(self) -> Value {
        self.encode_with_elite_vehicles(Value::from("eliteVehicles"), BTreeSet::new())
    }

    fn encode_with_elite_vehicles(self, elite_key: Value, elite: BTreeSet<Value>) -> Value {
        let vehicle_xp = self
            .vehicle_xp
            .into_iter()
            .map(|(id, xp)| (Value::from(id), Value::from(xp)))
            .collect();
        wot_platform::pickle!({
            "berths": (self.balances.berths), "slots": (self.balances.slots),
            "freeTMenLeft": (self.remaining_crew_capacity),
            "gold": (self.balances.gold), "crystal": (self.balances.bonds),
            "credits": (self.balances.credits), "freeXP": (self.balances.free_xp),
            "equipCoin": (self.balances.equipment_components),
            "unlocks": (Value::Set(self.unlocks.into_iter().map(Value::from).collect())),
            "maxResearchedLevelByNation": (super::account::researched_tiers_value(&self.max_researched_tiers)),
            (elite_key): (Value::Set(elite)), "vehTypeXP": (Value::Dict(vehicle_xp))
        })
    }
}

fn changed_tables(old: Option<&Value>, new: &Value) -> BTreeMap<Value, Value> {
    let Value::Dict(tables) = new else {
        return BTreeMap::new();
    };
    let empty = BTreeMap::new();
    tables
        .iter()
        .filter_map(|(table, rows)| {
            let Value::Dict(rows) = rows else { return None };
            let previous = match old {
                Some(Value::Dict(tables)) => match tables.get(table) {
                    Some(Value::Dict(rows)) => rows,
                    _ => &empty,
                },
                _ => &empty,
            };
            let changes = changed_rows(previous, rows);
            (!changes.is_empty()).then(|| (table.clone(), Value::Dict(changes)))
        })
        .collect()
}

pub(super) fn changed_rows(
    old: &BTreeMap<Value, Value>,
    new: &BTreeMap<Value, Value>,
) -> BTreeMap<Value, Value> {
    new.iter()
        .filter(|(id, value)| old.get(*id) != Some(*value))
        .map(|(id, value)| (id.clone(), value.clone()))
        .chain(
            old.keys()
                .filter(|id| !new.contains_key(*id))
                .map(|id| (id.clone(), Value::None)),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BattleSettlement,
        application::{GarageMutation, OwnedVehicleChange},
        contract::AccountView,
        domain::fixtures::gunner,
    };
    use wot_shared_kernel::Device;

    fn field(value: &Value, key: Value) -> &Value {
        let Value::Dict(fields) = value else {
            panic!("Expected dictionary")
        };
        &fields[&key]
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with an extracted client bundle"]
    fn results_use_mounted_repair_costs_and_refresh_daily_victory_in_both_garage_projections() {
        let mechanic = super::super::mechanic();
        let catalog = mechanic.ability();
        let mut driver = gunner();
        driver.attempts_to(|account| {
            account.vehicles.clear();
            catalog
                .add_stock_vehicle(account, 1, "ussr:R158_LT_432")
                .unwrap();
            account.progression.premium_expires_at = u32::MAX;
        });
        let previous = driver.asks(Clone::clone);
        let vehicle = mechanic
            .asks(|catalog| catalog.battle_vehicle(&previous, 1))
            .unwrap()
            .unwrap();
        let seat = AccountView(previous.clone()).battle_participation(1, &vehicle);
        assert_eq!(vehicle.tier, 8);
        let battle = BattleSettlement {
            arena_id: 1,
            started_at: u32::try_from(crate::unix_now()).unwrap(),
            base_xp: 1943,
            achievement_xp: 0,
            base_credits: 111687,
            victory: true,
            health_lost: 908,
            module_hp_lost: vec![(Device::TrackLeft, 50), (Device::TrackRight, 50)],
            shells_fired: Vec::new(),
            consumables_used: Vec::new(),
            participation: Some(seat.clone()),
        };
        let payout = driver
            .attempts_to(|account| account.apply_battle(&battle, &seat, catalog.service_prices()))
            .unwrap();
        assert_eq!(payout.repair_cost, 8922);
        assert_eq!(payout.premium_vehicle_xp, 292);
        assert_eq!(payout.xp_by_tmen.len(), vehicle.crew_size);
        assert!(payout.xp_by_tmen.iter().all(|(_, xp)| *xp == 9183));

        let mut snapshot = driver.asks(Clone::clone);
        snapshot.revision += 1;
        let change = ProgressionChange {
            previous_revision: previous.revision,
            snapshot,
            mutation: GarageMutation::Progression(OwnedVehicleChange::None),
            consumable_purchases: Vec::new(),
            shell_purchases: Vec::new(),
            hired_crew_member: None,
        };
        let diff = catalog.progression_diff(&previous, &change).unwrap();
        let full = catalog
            .project_account(&change.snapshot)
            .unwrap()
            .data(change.snapshot.revision, Value::None);
        let expected = Value::Set(BTreeSet::from([Value::from(vehicle.vehicle_type_id)]));
        let key = Value::from("multipliedXPVehs");
        let replacement = Value::Tuple(vec![key.clone(), Value::from("_r")]);
        assert_eq!(
            field(field(&diff, Value::from("stats")), replacement),
            &expected
        );
        assert_eq!(field(field(&full, Value::from("stats")), key), &expected);
        let same = catalog.progression_diff(&change.snapshot, &change).unwrap();
        let Value::Dict(stats) = field(&same, Value::from("stats")) else {
            panic!("Expected stats dictionary")
        };
        assert!(!stats.contains_key(&Value::Tuple(vec![
            Value::from("multipliedXPVehs"),
            Value::from("_r")
        ])));
    }
}
