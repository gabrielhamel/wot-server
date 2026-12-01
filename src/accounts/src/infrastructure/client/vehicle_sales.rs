use super::{
    CatalogVehicle, GarageCatalog, crew_skins,
    items::{IntCompactDescr, item_type},
};
use crate::{
    AccountSnapshot, DepotStock, EquipmentPrice, ProgressionError,
    domain::vehicle_sales::{VehicleForSale, VehicleSaleCatalog},
};
use std::sync::Arc;

pub(crate) struct VehicleSaleResources<'a> {
    catalog: &'a GarageCatalog,
    vehicle: Arc<CatalogVehicle>,
}

impl GarageCatalog {
    pub(crate) fn vehicle_for_sale(
        &self,
        snapshot: &AccountSnapshot,
        id: i64,
    ) -> Result<(VehicleForSale, VehicleSaleResources<'_>), ProgressionError> {
        let owned = snapshot
            .vehicles
            .iter()
            .find(|vehicle| vehicle.inventory_id == id)
            .ok_or(ProgressionError::InvalidVehicleSale)?;
        let vehicle = self
            .vehicle(&owned.catalog_key)
            .map_err(Self::catalog_failure)?;
        let rules = &vehicle.modules.rules;
        let loadout = rules.loadout(snapshot, id);
        let mut replaced_modules = Vec::new();
        for (&kind, &stock) in &rules.stock {
            let installed = loadout
                .get(&kind)
                .copied()
                .ok_or(ProgressionError::InvalidRequest)?;
            if installed != stock {
                replaced_modules.push((stock, installed));
            }
        }
        let fittings = vehicle
            .project(owned, snapshot)
            .map_err(Self::catalog_failure)?;
        let facts = VehicleForSale {
            vehicle_type: rules.vehicle,
            sellable: !vehicle.equipment.tags.contains("cannot_be_sold"),
            replaced_modules,
            shells: fittings.shells,
            fittings: fittings
                .consumables
                .into_iter()
                .chain(fittings.directive)
                .chain(fittings.equipment)
                .filter(|&item| item != 0)
                .collect(),
        };
        Ok((
            facts,
            VehicleSaleResources {
                catalog: self,
                vehicle,
            },
        ))
    }
}

impl VehicleSaleCatalog for VehicleSaleResources<'_> {
    fn unit_credits(&self, item: i32) -> Result<i64, ProgressionError> {
        self.catalog
            .sale_unit_credits(IntCompactDescr::from_int(i64::from(item)))
    }

    fn compatible_depot_stock(&self, item: i32) -> Result<DepotStock, ProgressionError> {
        let cd = IntCompactDescr::from_int(i64::from(item));
        if cd.to_int() != i64::from(item) {
            return Err(ProgressionError::InvalidRequest);
        }
        match cd.item_type {
            item_type::SHELL
                if self
                    .vehicle
                    .modules
                    .ammunition
                    .values()
                    .any(|ammo| ammo.prices.contains_key(&item)) =>
            {
                Ok(DepotStock::Shells)
            }
            item_type::CHASSIS..=item_type::RADIO
                if self.vehicle.modules.rules.modules.contains_key(&item) =>
            {
                Ok(DepotStock::Fittings)
            }
            _ => Err(ProgressionError::InvalidRequest),
        }
    }

    fn demount_cost(&self, item: i32) -> Option<EquipmentPrice> {
        self.catalog
            .equipment
            .items
            .get(&item)
            .filter(|device| !device.removable)
            .map(|device| device.demount_cost)
    }

    fn crew_skin_item(&self, skin: u16) -> i32 {
        crew_skins::descriptor(skin).to_int() as i32
    }
}
