use super::{GarageMutation, OwnedVehicleChange};
use crate::{
    AccountSnapshot, EquipmentUpgradeSource, FREE_VEHICLE_SLOTS, GarageCatalog, ModuleKind,
    ProgressionChange, ProgressionCommand, ProgressionError, VEHICLE_SLOT_CREDITS,
    VehicleAmmunition, VehicleCost, offer_fulfillment::collector_tier_unlocked,
};

pub(crate) enum NativeDepotKind {
    CrewBook,
    CrewSkin,
    Module,
}

pub(crate) struct NativeDepotOffer {
    pub kind: NativeDepotKind,
    pub credits_each: Option<i64>,
}

pub(crate) struct NativeVehicleOffer<'a> {
    pub key: &'a str,
    pub collector: bool,
    pub tier: Option<i64>,
    pub requires_research: bool,
    pub for_sale: bool,
}

#[tracing::instrument(name = "accounts.progression.plan_progression", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = snapshot.id, input.revision = snapshot.revision, input.operation = command.operation()), err)]
pub(crate) fn plan_progression(
    catalog: &GarageCatalog,
    mut snapshot: AccountSnapshot,
    command: ProgressionCommand,
) -> Result<ProgressionChange, ProgressionError> {
    let previous_revision = snapshot.revision;
    let default_unlocks = |account: &AccountSnapshot| {
        catalog
            .default_unlocks(account)
            .map_err(GarageCatalog::catalog_failure)
    };
    let mut mutation = GarageMutation::Progression(OwnedVehicleChange::None);
    let mut hired_crew_member = None;
    let mut changed = true;
    let mut consumable_purchases = Vec::new();
    let mut shell_purchases = Vec::new();
    match command {
        ProgressionCommand::Crew(command) => {
            let mut roster = catalog
                .crew_roster(&snapshot)
                .map_err(GarageCatalog::catalog_failure)?;
            let before = roster.clone();
            let balances = snapshot.balances.clone();
            hired_crew_member = catalog.apply_crew(&mut snapshot, &mut roster, command)?;
            changed = roster != before || snapshot.balances != balances;
            snapshot.crew = Some(roster);
        }
        ProgressionCommand::Cosmetics {
            inventory_id,
            change,
        } => {
            changed = catalog.change_cosmetics(&mut snapshot, inventory_id, change)?;
        }
        ProgressionCommand::Sell(items) => catalog.sell_depot_items(&mut snapshot, items)?,
        ProgressionCommand::SellVehicle(sale) => {
            let id = sale.inventory_id;
            let (vehicle, sale_catalog) = catalog.vehicle_for_sale(&snapshot, id)?;
            let roster = catalog
                .crew_roster(&snapshot)
                .map_err(GarageCatalog::catalog_failure)?;
            snapshot = sale.settle(snapshot, vehicle, &sale_catalog, roster, crate::unix_now())?;
            mutation = GarageMutation::Progression(OwnedVehicleChange::Sold(id));
        }
        ProgressionCommand::Buy { item, count } if catalog.native_equipment_item(item) => {
            catalog.equipment_rules().buy(&mut snapshot, item, count)?;
        }
        ProgressionCommand::Equipment {
            inventory_id,
            change,
        } => {
            let template = catalog.owned_vehicle_template(&snapshot, inventory_id)?;
            changed = catalog.equipment_rules().apply(
                &mut snapshot,
                inventory_id,
                template.equipment(),
                change,
            )?;
        }
        ProgressionCommand::UpgradeEquipment(source) => match source {
            EquipmentUpgradeSource::Depot { item } => catalog
                .equipment_rules()
                .upgrade_depot(&mut snapshot, item)?,
            EquipmentUpgradeSource::Mounted { inventory_id, slot } => {
                let template = catalog.owned_vehicle_template(&snapshot, inventory_id)?;
                catalog.equipment_rules().upgrade_mounted(
                    &mut snapshot,
                    inventory_id,
                    template.equipment(),
                    slot,
                )?;
            }
        },
        ProgressionCommand::FillConsumables {
            inventory_id,
            slots,
            shells,
        } => {
            let vehicle = catalog.owned_vehicle_template(&snapshot, inventory_id)?;
            let slot_count = vehicle.consumable_slots();
            let (regular, trailing) = slots
                .split_at_checked(slot_count)
                .ok_or(ProgressionError::InvalidConsumables)?;
            let installed = snapshot.progression.directive_slot(inventory_id).installed;
            match trailing {
                // AutoFillVehicleLayoutProcessor sends shells and regular slots only.
                [] if !shells.is_empty() || vehicle.directive_slots() == 0 => {}
                [directive]
                    if shells.is_empty()
                        && vehicle.directive_slots() == 1
                        && !directive.alternate_price
                        && (directive.item != 0).then_some(directive.item) == installed => {}
                _ => return Err(ProgressionError::InvalidConsumables),
            }
            let previous = snapshot.progression.vehicle_consumables(inventory_id);
            consumable_purchases = catalog.consumable_rules().fill(
                &mut snapshot,
                inventory_id,
                vehicle.equipment(),
                slot_count,
                regular,
            )?;
            changed = previous != snapshot.progression.vehicle_consumables(inventory_id);
            if !shells.is_empty() {
                let ammunition = catalog
                    .plan_ammunition(snapshot, inventory_id, &shells)
                    .map_err(ProgressionError::Ammunition)?;
                if ammunition.changed() {
                    changed = true;
                    mutation =
                        GarageMutation::Progression(OwnedVehicleChange::Ammunition(inventory_id));
                }
                shell_purchases = ammunition.purchases;
                snapshot = ammunition.snapshot;
            }
        }
        ProgressionCommand::ConsumableAutoResupply {
            inventory_id,
            enabled,
        } => {
            let vehicle = catalog.owned_vehicle_template(&snapshot, inventory_id)?;
            if vehicle.consumable_slots() == 0 {
                return Err(ProgressionError::InvalidConsumables);
            }
            let mut state = snapshot.progression.vehicle_consumables(inventory_id);
            changed = state.auto_resupply != enabled;
            state.auto_resupply = enabled;
            snapshot
                .progression
                .set_vehicle_consumables(inventory_id, state);
        }
        ProgressionCommand::InstallDirective {
            inventory_id,
            installed_consumables,
            item,
        } => {
            let consumable_slots =
                directive_vehicle_consumable_slots(catalog, &snapshot, inventory_id)?;
            let state = snapshot.progression.vehicle_consumables(inventory_id);
            if state.layout.get(..consumable_slots) != Some(installed_consumables.as_slice()) {
                return Err(ProgressionError::InvalidDirective);
            }
            changed = catalog
                .directive_rules()
                .install(&mut snapshot, inventory_id, item)?;
        }
        ProgressionCommand::DirectiveAutoResupply {
            inventory_id,
            enabled,
        } => {
            directive_vehicle_consumable_slots(catalog, &snapshot, inventory_id)?;
            let mut slot = snapshot.progression.directive_slot(inventory_id);
            changed = slot.auto_resupply != enabled;
            slot.auto_resupply = enabled;
            snapshot.progression.set_directive_slot(inventory_id, slot);
        }
        ProgressionCommand::Buy { item, count }
            if catalog.directive_rules().items.contains_key(&item) =>
        {
            catalog.directive_rules().buy(&mut snapshot, item, count)?;
        }
        ProgressionCommand::Buy { item, count }
            if catalog.consumable_rules().items.contains_key(&item) =>
        {
            catalog.consumable_rules().buy(&mut snapshot, item, count)?;
        }
        ProgressionCommand::Buy { item, count } => {
            let offer = catalog
                .native_depot_offer(item)
                .ok_or(ProgressionError::InvalidRequest)?;
            if !(1..=100).contains(&count)
                || matches!(offer.kind, NativeDepotKind::Module)
                    && !default_unlocks(&snapshot)?.contains(&item)
                    && !snapshot.progression.unlocks.contains(&item)
            {
                return Err(ProgressionError::InvalidRequest);
            }
            if matches!(offer.kind, NativeDepotKind::CrewSkin) {
                super::crew::check_crew_skin_limit(catalog, &snapshot, item, count)?;
            }
            let cost = offer
                .credits_each
                .and_then(|price| price.checked_mul(i64::from(count)))
                .ok_or(ProgressionError::NotForSale)?;
            if snapshot.balances.credits < cost {
                return Err(ProgressionError::NotEnoughMoney);
            }
            let stock = snapshot
                .progression
                .depot
                .get(&item)
                .copied()
                .unwrap_or(0)
                .checked_add(count)
                .ok_or(ProgressionError::InvalidRequest)?;
            snapshot.progression.depot.insert(item, stock);
            snapshot.balances.credits -= cost;
        }

        ProgressionCommand::Research { vehicle, index } => {
            let defaults = default_unlocks(&snapshot)?;
            if !defaults.contains(&vehicle) && !snapshot.progression.unlocks.contains(&vehicle) {
                return Err(ProgressionError::VehicleNotFound);
            }
            let template = catalog
                .vehicle_by_id(vehicle)
                .map_err(GarageCatalog::catalog_failure)?;
            template
                .module_rules()
                .research(&mut snapshot, index, &defaults)?;
        }
        ProgressionCommand::BuyPremium { days } => {
            snapshot.extend_premium(days, crate::unix_now())?;
            mutation = GarageMutation::PremiumAccount;
        }
        ProgressionCommand::BuyVehicleSlot => {
            let credits = if snapshot.balances.slots < FREE_VEHICLE_SLOTS {
                0
            } else {
                VEHICLE_SLOT_CREDITS
            };
            snapshot.buy_vehicle_slot(VehicleCost { credits, gold: 0 })?;
        }
        ProgressionCommand::BuyVehicle {
            vehicle,
            options,
            consumables,
        } => {
            let offer = catalog
                .native_vehicle_offer(vehicle)
                .ok_or(ProgressionError::VehicleNotFound)?;
            let researched = if offer.collector {
                collector_tier_unlocked(
                    catalog.researched_tier_for_vehicle(&snapshot, vehicle),
                    offer.tier,
                )
            } else {
                default_unlocks(&snapshot)?.contains(&vehicle)
                    || snapshot.progression.unlocks.contains(&vehicle)
            };
            if offer.requires_research && !researched {
                return Err(ProgressionError::InvalidRequest);
            }
            if !offer.for_sale {
                return Err(ProgressionError::NotForSale);
            }
            let rules = catalog
                .purchase_rules(vehicle)
                .map_err(GarageCatalog::catalog_failure)?;
            let mut roster = catalog
                .crew_roster(&snapshot)
                .map_err(GarageCatalog::catalog_failure)?;
            let inventory_id = rules.buy(&mut snapshot, options, researched)?;
            mutation = GarageMutation::Progression(OwnedVehicleChange::Acquired(inventory_id));
            if !consumables.is_empty() {
                let template = catalog
                    .vehicle(offer.key)
                    .map_err(GarageCatalog::catalog_failure)?;
                catalog.consumable_rules().buy_for_vehicle(
                    &mut snapshot,
                    inventory_id,
                    template.equipment(),
                    template.consumable_slots(),
                    &consumables,
                )?;
            }
            if options.crew.is_some() {
                let spec = catalog.owned_crew_vehicle(&snapshot, inventory_id)?;
                catalog.add_vehicle_crew(&mut roster, &spec)?;
            }
            snapshot.crew = Some(roster);
            snapshot.progression.unlocks.insert(vehicle);
        }

        ProgressionCommand::Equip {
            inventory_id,
            item,
            gun,
            buy,
        } => {
            let template = catalog.owned_vehicle_template(&snapshot, inventory_id)?;
            let current = template.module_rules().loadout(&snapshot, inventory_id);
            let defaults = default_unlocks(&snapshot)?;
            template.module_rules().equip(
                &mut snapshot,
                inventory_id,
                item,
                gun,
                buy,
                &defaults,
            )?;
            let next = template.module_rules().loadout(&snapshot, inventory_id);
            if current.get(&ModuleKind::Turret) != next.get(&ModuleKind::Turret)
                || current.get(&ModuleKind::Gun) != next.get(&ModuleKind::Gun)
            {
                let old_rules = template
                    .ammunition_rules(&current)
                    .ok_or(ProgressionError::InvalidRequest)?;
                let new_rules = template
                    .ammunition_rules(&next)
                    .ok_or(ProgressionError::InvalidRequest)?;
                let owned = snapshot
                    .vehicles
                    .iter_mut()
                    .find(|v| v.inventory_id == inventory_id)
                    .ok_or(ProgressionError::VehicleNotFound)?;
                let shells = owned
                    .ammunition
                    .as_ref()
                    .map_or(&old_rules.defaults, |ammo| &ammo.loaded);
                for &(id, count) in shells {
                    let stock = snapshot
                        .depot_shells
                        .get(&id)
                        .copied()
                        .unwrap_or(0)
                        .checked_add(count)
                        .ok_or(ProgressionError::InvalidRequest)?;
                    if stock > 0 {
                        snapshot.depot_shells.insert(id, stock);
                    }
                }
                let unloaded = VehicleAmmunition {
                    loaded: new_rules.defaults.iter().map(|&(id, _)| (id, 0)).collect(),
                };
                if owned.ammunition.as_ref() != Some(&unloaded) {
                    owned.ammunition = Some(unloaded);
                    mutation =
                        GarageMutation::Progression(OwnedVehicleChange::Ammunition(inventory_id));
                }
            }
            if let Some(slots) = template.exterior_slots(&next) {
                snapshot.progression.cosmetics.retain_supported_slots(
                    inventory_id,
                    &slots,
                    |id, attachment| catalog.attachment_fits(&slots, id, attachment),
                );
            }
        }
    }
    if changed {
        snapshot.revision = previous_revision
            .checked_add(1)
            .ok_or(ProgressionError::InvalidRequest)?;
    }
    Ok(ProgressionChange {
        mutation,
        consumable_purchases,
        shell_purchases,
        hired_crew_member,
        snapshot,
        previous_revision,
    })
}

fn directive_vehicle_consumable_slots(
    catalog: &GarageCatalog,
    snapshot: &AccountSnapshot,
    inventory_id: i64,
) -> Result<usize, ProgressionError> {
    let vehicle = catalog.owned_vehicle_template(snapshot, inventory_id)?;
    if vehicle.directive_slots() != 1 {
        return Err(ProgressionError::InvalidDirective);
    }
    Ok(vehicle.consumable_slots())
}
