use anyhow::Result;
use std::collections::BTreeSet;
use wot_resources::ResourceBundle;

pub(super) struct SupplySlots(wot_resources::catalog::SupplySlotDefinitions);

#[derive(Debug, Clone, Default)]
pub(super) struct VehicleSupplySlots {
    pub optional_devices: usize,
    pub optional_device_categories: Vec<BTreeSet<String>>,
    pub consumables: usize,
    pub directives: usize,
}

impl SupplySlots {
    pub fn load(fs: &ResourceBundle) -> Result<Self> {
        Ok(Self(fs.supply_slot_types()?))
    }

    pub fn vehicle(&self, ids: &[i64]) -> VehicleSupplySlots {
        let mut slots = VehicleSupplySlots::default();
        for id in ids {
            if let Some(categories) = self.0.optional_devices.get(id) {
                slots.optional_devices += 1;
                slots.optional_device_categories.push(categories.clone());
            }
            slots.consumables += usize::from(self.0.consumables.contains(id));
            slots.directives += usize::from(self.0.directives.contains(id));
        }
        slots
    }
}
