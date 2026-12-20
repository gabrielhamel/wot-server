use super::GarageCatalog;
use crate::AccountSnapshot;
use anyhow::{Context, Result, ensure};

pub(super) fn tech_tree(
    fs: &wot_resources::ResourceBundle,
    ids: &std::collections::HashMap<String, i32>,
    vehicles: &std::collections::BTreeMap<i32, super::vehicle_defs::VehicleOffer>,
) -> Result<std::collections::BTreeSet<i32>> {
    let mut result = std::collections::BTreeSet::new();
    for nation in super::item_defs::NATIONS {
        for name in fs.tech_tree_vehicles(nation)? {
            if let Some(&id) = ids.get(&format!("{nation}:{name}"))
                && vehicles.get(&id).is_some_and(|offer| {
                    offer.requires_research
                        && offer.grantable()
                        && !offer.tags.contains("private")
                        && !offer.tags.contains("collectorVehicle")
                })
            {
                result.insert(id);
            }
        }
    }
    Ok(result)
}

impl GarageCatalog {
    pub fn tier_one_keys(&self) -> Result<Vec<String>> {
        let mut keys: Vec<_> = self
            .tech_tree
            .iter()
            .filter_map(|id| self.offers.get(id))
            .filter(|offer| offer.level == Some(1))
            .map(|offer| offer.key.clone())
            .collect();
        keys.sort_unstable();
        ensure!(
            !keys.is_empty(),
            "Resources contain no tech tree tier I vehicles"
        );
        Ok(keys)
    }

    pub(in crate::infrastructure) fn prepare_starter_garage(
        &self,
        snapshot: &mut AccountSnapshot,
        keys: &[String],
    ) -> Result<()> {
        for key in keys {
            let template = self.vehicle(key)?;
            let vehicle_id = template.modules.rules.vehicle;
            snapshot.progression.unlocks.insert(vehicle_id);
            snapshot
                .progression
                .unlocks
                .extend(template.modules.rules.stock.values());
            ensure!(
                snapshot.vehicles.len() < 1024,
                "Garage vehicle limit reached"
            );
            let inventory_id = snapshot.next_vehicle_id()?;
            let loadout = template.modules.rules.stock.clone();
            let ammunition = template
                .ammunition_rules(&loadout)
                .context("Missing gun ammunition")?;
            ensure!(
                ammunition.defaults.iter().any(|&(_, count)| count > 0),
                "Empty default ammunition"
            );
            snapshot.add_vehicle(inventory_id, key, ammunition.defaults.clone());
            snapshot.progression.installed.insert(inventory_id, loadout);
            let mut vehicle = self.owned_crew_vehicle(snapshot, inventory_id)?;
            vehicle.crew_locked = false;
            for (slot, roles) in vehicle.roles.iter().enumerate() {
                let role = *roles.first().context("Missing crew role")?;
                let member = snapshot.crew.insert(self.new_crew_member(
                    &vehicle,
                    role,
                    snapshot.crew.next_passport_index(),
                )?)?;
                snapshot.crew.assign(&vehicle, Some(slot), Some(member))?;
            }
        }
        snapshot.balances.slots = snapshot
            .balances
            .slots
            .max(i64::try_from(snapshot.vehicles.len())?);
        snapshot.settings = serde_json::from_str(include_str!("starter_settings.json"))?;
        self.prepare(snapshot.clone())?;
        Ok(())
    }
}
