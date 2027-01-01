use super::{
    AccountSnapshot, BattleParticipation, BattlePayout, BattleSettlement, ProgressionError,
};
use crate::domain::{ConsumableRules, DirectiveRules, ShellCurrency, ShellPrice};
use std::collections::BTreeMap;

pub(crate) struct ServicePrices<'a> {
    pub shells: &'a BTreeMap<i32, ShellPrice>,
    pub consumables: &'a ConsumableRules,
    pub directives: &'a DirectiveRules,
}

fn take_stock(stock: &mut BTreeMap<i32, u32>, item: i32, requested: u32) -> u32 {
    let Some(available) = stock.get_mut(&item) else {
        return 0;
    };
    let taken = requested.min(*available);
    *available -= taken;
    if *available == 0 {
        stock.remove(&item);
    }
    taken
}

impl ServicePrices<'_> {
    pub(super) fn service(
        &self,
        account: &mut AccountSnapshot,
        battle: &BattleSettlement,
        seat: &BattleParticipation,
        payout: &mut BattlePayout,
    ) -> Result<(), ProgressionError> {
        let hull = battle.health_lost as f32 * seat.economics.repair_per_hp;
        let modules = battle
            .module_hp_lost
            .iter()
            .filter_map(|(device, hp)| {
                Some(f32::from(*hp) * seat.economics.module_repair_per_hp.get(device)?)
            })
            .sum::<f32>();
        let repair = (hull + modules).ceil() as u32;
        let credits = &mut account.balances.credits;
        payout.repair_cost = repair.min(u32::try_from(*credits).unwrap_or(u32::MAX));
        *credits -= i64::from(payout.repair_cost);

        let before = *credits;
        self.ammunition(account, seat.inventory_id, &battle.shells_fired)?;
        payout.ammo_cost = expense(before, account.balances.credits)?;

        let before = account.balances.credits;
        self.kits(account, seat, &battle.consumables_used);
        payout.consumables_cost = expense(before, account.balances.credits)?;

        if let Some(item) = seat.directive {
            let (credits, bonds) = (account.balances.credits, account.balances.bonds);
            self.directive(account, seat.inventory_id, item);
            payout.directive_credits = expense(credits, account.balances.credits)?;
            payout.directive_bonds = expense(bonds, account.balances.bonds)?;
        }
        Ok(())
    }

    fn ammunition(
        &self,
        account: &mut AccountSnapshot,
        id: i64,
        fired: &[(i32, u16)],
    ) -> Result<(), ProgressionError> {
        let mut vehicle = account
            .vehicles
            .iter_mut()
            .find(|owned| owned.inventory_id == id);
        let credits = &mut account.balances.credits;
        for &(item, fired) in fired {
            let spent = u32::from(fired);
            let shortfall = spent - take_stock(&mut account.depot_shells, item, spent);
            let unit_cost = self
                .shells
                .get(&item)
                .and_then(|price| match price.currency {
                    ShellCurrency::Credits => Some(price.amount),
                    ShellCurrency::Gold => {
                        price.amount.checked_mul(self.consumables.gold_to_credits)
                    }
                });
            let mut missing = shortfall;
            if let Some(price) = unit_cost.filter(|cost| *cost >= 0) {
                let affordable = credits
                    .checked_div(price)
                    .and_then(|count| u32::try_from(count).ok())
                    .unwrap_or(u32::MAX);
                let bought = shortfall.min(affordable);
                *credits -= price
                    .checked_mul(i64::from(bought))
                    .ok_or(ProgressionError::InvalidRequest)?;
                missing -= bought;
            }
            if let Some((_, loaded)) = vehicle.as_mut().and_then(|vehicle| {
                vehicle
                    .ammunition
                    .loaded
                    .iter_mut()
                    .find(|(shell, _)| *shell == item)
            }) {
                *loaded = loaded.saturating_sub(missing);
            }
        }
        Ok(())
    }

    fn kits(&self, account: &mut AccountSnapshot, seat: &BattleParticipation, used: &[i32]) {
        let id = seat.inventory_id;
        let mut supplies = account.progression.vehicle_consumables(id);
        for item in seat.consumables.into_iter().filter(|item| *item != 0) {
            let passive = self.consumables.items.get(&item).is_some_and(|definition| {
                definition.tags.contains("stimulator") || definition.tags.contains("fuel")
            });
            if !(passive || used.contains(&item)) {
                continue;
            }
            let slot = supplies.layout.iter_mut().find(|slot| **slot == item);
            if (slot.is_none() || supplies.auto_resupply)
                && (take_stock(&mut account.progression.depot, item, 1) == 1
                    || self
                        .consumables
                        .price(item, true)
                        .is_ok_and(|price| price.charge(account).is_ok()))
            {
                continue;
            }
            if let Some(slot) = slot {
                *slot = 0;
            }
        }
        account.progression.set_vehicle_consumables(id, supplies);
    }

    fn directive(&self, account: &mut AccountSnapshot, id: i64, item: i32) {
        let mut slot = account.progression.directive_slot(id);
        let still_installed = slot.installed == Some(item);
        if (!still_installed || slot.auto_resupply)
            && (take_stock(&mut account.progression.depot, item, 1) == 1
                || self
                    .directives
                    .items
                    .get(&item)
                    .copied()
                    .flatten()
                    .is_some_and(|price| price.charge(&mut account.balances, 1).is_ok()))
        {
            return;
        }
        if still_installed {
            slot.installed = None;
            account.progression.set_directive_slot(id, slot);
        }
    }
}

fn expense(start: i64, end: i64) -> Result<u32, ProgressionError> {
    start
        .checked_sub(end)
        .and_then(|amount| u32::try_from(amount).ok())
        .ok_or(ProgressionError::InvalidRequest)
}
