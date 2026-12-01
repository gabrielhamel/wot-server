use super::{
    AccountSnapshot, CrewRoster, DepotProceeds, DepotSale, DepotStock, EquipmentPrice,
    ProgressionError, ShellLayout,
};
use std::collections::BTreeSet;

pub const MAX_DEPOT_SALE_LINES: usize = 80;

#[derive(Debug, Clone)]
pub struct VehicleSaleRequest {
    pub inventory_id: i64,
    pub dismiss_crew: bool,
    pub mounted_items: Vec<i32>,
    pub depot_items: Vec<i32>,
}

pub(crate) struct VehicleForSale {
    pub vehicle_type: i32,
    pub sellable: bool,
    pub replaced_modules: Vec<(i32, i32)>,
    pub shells: ShellLayout,
    pub fittings: Vec<i32>,
}

pub(crate) trait VehicleSaleCatalog {
    fn unit_credits(&self, item: i32) -> Result<i64, ProgressionError>;
    fn compatible_depot_stock(&self, item: i32) -> Result<DepotStock, ProgressionError>;
    fn demount_cost(&self, item: i32) -> Option<EquipmentPrice>;
    fn crew_skin_item(&self, skin: u16) -> i32;
}

impl VehicleSaleRequest {
    #[tracing::instrument(name = "accounts.vehicles.settle_sale", skip_all, fields(
        ddd.bounded_context.name = "accounts", user.id = snapshot.id, input.inventory_id = self.inventory_id,
        input.mounted_items.count = self.mounted_items.len(), input.depot_items.count = self.depot_items.len(),
        input.dismiss_crew = self.dismiss_crew, output.outcome = tracing::field::Empty
    ), err)]
    pub(crate) fn settle(
        &self,
        mut snapshot: AccountSnapshot,
        vehicle: VehicleForSale,
        catalog: &impl VehicleSaleCatalog,
        mut roster: CrewRoster,
        at: u64,
    ) -> Result<AccountSnapshot, ProgressionError> {
        tracing::Span::current().record("output.outcome", "rejected");
        let id = self.inventory_id;
        if !vehicle.sellable {
            return Err(ProgressionError::VehicleCannotBeSold);
        }
        let mut selected = unique_items(&self.mounted_items)?;
        let depot_items = unique_items(&self.depot_items)?;
        let depot_sales = depot_items
            .into_iter()
            .map(|item| {
                let stock = catalog.compatible_depot_stock(item)?;
                let count = match stock {
                    DepotStock::Shells => snapshot.depot_shells.get(&item),
                    DepotStock::Fittings => snapshot.progression.depot.get(&item),
                }
                .copied()
                .filter(|&count| count > 0)
                .ok_or(ProgressionError::InsufficientDepotStock)?;
                Ok(DepotSale {
                    stock,
                    item,
                    count,
                    proceeds: DepotProceeds::Credits(catalog.unit_credits(item)?),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut credits = catalog.unit_credits(vehicle.vehicle_type)?;
        for (stock, installed) in vehicle.replaced_modules {
            let installed_value = catalog.unit_credits(installed)?;
            credits = credits
                .checked_sub(catalog.unit_credits(stock)?)
                .and_then(|amount| amount.checked_add(installed_value))
                .ok_or(ProgressionError::InvalidRequest)?;
        }
        // Depot sales use the stock before any fittings from this vehicle are returned.
        snapshot.sell_depot_stock(depot_sales)?;
        for (item, count) in vehicle.shells {
            if selected.remove(&item) {
                credits = add_proceeds(credits, catalog.unit_credits(item)?, count)?;
            } else {
                return_to_depot(&mut snapshot.depot_shells, item, count)?;
            }
        }
        for item in vehicle.fittings {
            if selected.remove(&item) {
                credits = add_proceeds(credits, catalog.unit_credits(item)?, 1)?;
            } else {
                if let Some(demount_cost) = catalog.demount_cost(item) {
                    demount_cost
                        .charge(&mut snapshot.balances, 1)
                        .map_err(|error| match (error, demount_cost) {
                            (ProgressionError::NotEnoughMoney, EquipmentPrice::Bonds(_)) => {
                                ProgressionError::NotEnoughSaleBonds
                            }
                            (ProgressionError::NotEnoughMoney, EquipmentPrice::Gold(_)) => {
                                ProgressionError::NotEnoughSaleGold
                            }
                            _ => error,
                        })?;
                }
                return_to_depot(&mut snapshot.progression.depot, item, 1)?;
            }
        }
        if !selected.is_empty() {
            return Err(ProgressionError::InvalidRequest);
        }
        snapshot.balances.credits = snapshot
            .balances
            .credits
            .checked_add(credits)
            .ok_or(ProgressionError::InvalidRequest)?;
        if snapshot.balances.credits < 0 {
            return Err(ProgressionError::NotEnoughSaleCredits);
        }

        let crew: Vec<_> = roster
            .members
            .iter()
            .filter(|(_, member)| member.seat.is_some_and(|seat| seat.vehicle == id))
            .map(|(&id, _)| id)
            .collect();
        if self.dismiss_crew {
            for member in crew {
                roster
                    .return_crew_skin(&mut snapshot, member, |skin| catalog.crew_skin_item(skin))?;
                roster.dismiss(member, at)?;
            }
        } else if !crew.is_empty() {
            for member in crew {
                roster.active_mut(member)?.seat = None;
            }
            roster.validate_berths(snapshot.balances.berths)?;
        }
        roster.previous_crews.remove(&id);
        roster.auto_return.remove(&id);
        roster.accelerated_training.remove(&id);
        snapshot.crew = Some(roster);
        snapshot.progression.unlocks.insert(vehicle.vehicle_type);
        snapshot.remove_sold_vehicle(id);
        tracing::Span::current().record("output.outcome", "sold");
        Ok(snapshot)
    }
}

fn unique_items(items: &[i32]) -> Result<BTreeSet<i32>, ProgressionError> {
    if items.len() > MAX_DEPOT_SALE_LINES {
        return Err(ProgressionError::InvalidRequest);
    }
    let unique: BTreeSet<_> = items.iter().copied().collect();
    if unique.len() != items.len() || unique.first().is_some_and(|&item| item <= 0) {
        return Err(ProgressionError::InvalidRequest);
    }
    Ok(unique)
}

fn add_proceeds(credits: i64, unit: i64, count: u32) -> Result<i64, ProgressionError> {
    unit.checked_mul(i64::from(count))
        .and_then(|proceeds| credits.checked_add(proceeds))
        .ok_or(ProgressionError::InvalidRequest)
}

fn return_to_depot(
    depot: &mut std::collections::BTreeMap<i32, u32>,
    item: i32,
    count: u32,
) -> Result<(), ProgressionError> {
    if count > 0 {
        let stock = depot.entry(item).or_default();
        *stock = stock
            .checked_add(count)
            .ok_or(ProgressionError::InvalidRequest)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Balances, OwnedVehicle};

    struct Prices;
    impl VehicleSaleCatalog for Prices {
        fn unit_credits(&self, item: i32) -> Result<i64, ProgressionError> {
            match item {
                1 => Ok(200),
                2 => Ok(3),
                _ => Err(ProgressionError::NotForSale),
            }
        }
        fn compatible_depot_stock(&self, item: i32) -> Result<DepotStock, ProgressionError> {
            (item == 2)
                .then_some(DepotStock::Shells)
                .ok_or(ProgressionError::InvalidRequest)
        }
        fn demount_cost(&self, item: i32) -> Option<EquipmentPrice> {
            (item == 3).then_some(EquipmentPrice::Gold(10))
        }
        fn crew_skin_item(&self, skin: u16) -> i32 {
            i32::from(skin)
        }
    }

    fn settle(gold: i64) -> Result<AccountSnapshot, ProgressionError> {
        let snapshot = AccountSnapshot {
            id: 1,
            revision: 3,
            display_name: "Player".into(),
            balances: Balances {
                credits: 0,
                gold,
                ..Default::default()
            },
            vehicles: vec![OwnedVehicle {
                inventory_id: 7,
                catalog_key: "test:tank".into(),
                ammunition: None,
                has_crew: false,
            }],
            crew: None,
            depot_shells: [(2, 4)].into(),
            progression: Default::default(),
            settings: Default::default(),
        };
        let request = VehicleSaleRequest {
            inventory_id: 7,
            dismiss_crew: false,
            mounted_items: vec![],
            depot_items: vec![2],
        };
        let vehicle = VehicleForSale {
            vehicle_type: 1,
            sellable: true,
            shells: vec![(2, 9)],
            fittings: vec![3],
            replaced_modules: vec![],
        };
        request.settle(snapshot, vehicle, &Prices, CrewRoster::default(), 0)
    }

    #[test]
    fn sells_previous_depot_stock_before_returning_loaded_shells_and_charges_for_demounting() {
        let settled = settle(10).unwrap();
        assert_eq!(settled.balances.credits, 212);
        assert_eq!(settled.balances.gold, 0);
        assert_eq!(settled.depot_shells.get(&2), Some(&9));
        assert_eq!(settled.progression.depot.get(&3), Some(&1));
        assert!(settled.vehicles.is_empty());
        assert_eq!(settle(9).unwrap_err(), ProgressionError::NotEnoughSaleGold);
    }
}
