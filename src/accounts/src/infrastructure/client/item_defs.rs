use super::items::{IntCompactDescr, VehicleDescr, item_type};
use std::io;
pub use wot_resources::NATIONS;
use wot_resources::ResourceBundle;
#[derive(Debug, Clone)]
pub struct VehicleDef {
    pub descr: VehicleDescr,
    pub crew_roles: Vec<Vec<u8>>,
    pub shells: Vec<(IntCompactDescr, f32)>,
    pub max_ammo: u32,
    pub equipment: crate::EquipmentVehicle,
    pub supply_slots: super::supply_slots::VehicleSupplySlots,
    pub post_progression_tree: Option<String>,
    pub customization_nation: String,
    pub default_emblem: Option<u16>,
}
impl VehicleDef {
    pub(super) fn load(
        fs: &ResourceBundle,
        nation: &str,
        name: &str,
        offer: &super::vehicle_defs::VehicleOffer,
        slots: &super::supply_slots::SupplySlots,
    ) -> io::Result<Self> {
        let stock = fs.stock_vehicle(nation, name)?;
        let supply_slots = slots.vehicle(&stock.supply_slots);
        let equipment = super::equipment::vehicle(nation, offer, supply_slots.optional_devices)
            .map_err(|error| invalid(error.to_string()))?;
        let descr = VehicleDescr {
            nation: stock.nation,
            type_id: stock.type_id,
            chassis: stock.chassis,
            engine: stock.engine,
            fuel_tank: stock.fuel_tank,
            radio: stock.radio,
            turret: stock.turret,
            gun: stock.gun,
            optional_devices: Vec::new(),
            extra_flags: 0,
            extra: Vec::new(),
        };
        let shells = stock
            .shells
            .into_iter()
            .map(|(id, portion)| {
                (
                    IntCompactDescr {
                        item_type: item_type::SHELL,
                        nation: stock.nation,
                        id,
                    },
                    portion,
                )
            })
            .collect();
        Ok(Self {
            descr,
            shells,
            supply_slots,
            equipment,
            crew_roles: stock.crew_roles,
            max_ammo: stock.max_ammo,
            post_progression_tree: stock.post_progression_tree,
            customization_nation: stock.customization_nation,
            default_emblem: stock.default_emblem,
        })
    }

    pub fn default_ammo(&self) -> Vec<(IntCompactDescr, u32)> {
        let mut ammo: Vec<_> = self
            .shells
            .iter()
            .map(|&(cd, portion)| (cd, (portion * self.max_ammo as f32).round() as u32))
            .collect();
        let total: u64 = ammo.iter().map(|&(_, count)| u64::from(count)).sum();
        if let Some((_, first)) = ammo.first_mut() {
            *first =
                u32::try_from((u64::from(*first) + u64::from(self.max_ammo)).saturating_sub(total))
                    .unwrap_or(0);
        }
        ammo
    }
}

pub(super) use wot_resources::catalog::xml_flag;

pub(crate) fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
