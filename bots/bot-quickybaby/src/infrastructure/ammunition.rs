use std::collections::BTreeMap;

use anyhow::{Context, Result};
use wot_resources::{
    NATIONS, ResourceBundle,
    catalog::{CombatModels, VehicleSection, shell_damage, shell_range},
};
use wot_shared_kernel::ShellKind;

use crate::domain::{Loadout, ShellFamily, ShellRange};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct EquippedGun {
    vehicle: u32,
    turret: Option<i32>,
    gun: Option<i32>,
}

impl EquippedGun {
    pub(super) fn from_loadout(loadout: &wot_bot_protocol::Loadout) -> Option<Self> {
        let vehicle = u32::try_from(loadout.vehicle_type_id?).ok()?;
        let fittings = loadout.fittings.as_ref();
        Some(Self {
            vehicle,
            turret: fittings.and_then(|f| f.turret),
            gun: fittings.and_then(|f| f.gun),
        })
    }

    pub(super) fn read(
        self,
        resources: &ResourceBundle,
        models: &CombatModels,
    ) -> Result<StockAmmunition> {
        let nation_id = (self.vehicle >> 4) & 15;
        let nation = NATIONS
            .get(nation_id as usize)
            .context("Unknown vehicle nation")?;
        let id = u16::try_from(self.vehicle >> 8)?;
        let (source, name) = resources
            .vehicle_catalog_by_id(nation, id)
            .context("Unknown vehicle")?;
        let modules = source.module_index()?;
        let mut stock = StockAmmunition {
            artillery: modules
                .vehicle_tags(&name)
                .split_whitespace()
                .any(|tag| tag == "SPG"),
            rounds: BTreeMap::new(),
        };
        let compact = |id: u16, kind| (i32::from(id) << 8) | ((nation_id as i32) << 4) | kind;
        let definition = source.vehicle(&name)?;
        let Some(turret) = modules
            .mounted_modules(VehicleSection::Turrets, &definition)
            .flatten()
            .find(|module| Some(compact(module.id, 3)) == self.turret)
        else {
            return Ok(stock);
        };
        let Some(gun) = modules
            .turret_guns(&turret)?
            .flatten()
            .find(|module| Some(compact(module.id, 4)) == self.gun)
        else {
            return Ok(stock);
        };
        let local = gun.local.and_then(|d| d.get_child_element("shots"));
        let shared = gun.shared.and_then(|d| d.get_child_element("shots"));
        for (name, _) in local
            .or(shared)
            .into_iter()
            .flat_map(|shots| shots.iter_children_all())
        {
            let Ok((id, shell)) = modules.shell(name) else {
                continue;
            };
            let local = local.and_then(|shots| shots.get_child_element(name));
            let shared = shared.and_then(|shots| shots.get_child_element(name));
            let Some(metres) = shell_range(local, shared) else {
                continue;
            };
            let Some(profile) = models.shell_ballistics(local, shared, shell, stock.artillery)
            else {
                continue;
            };
            let damage = shell_damage(local, shared, shell).unwrap_or_default();
            let shell = compact(id, 10);
            stock.rounds.insert(
                shell,
                ShellRange {
                    shell,
                    metres: metres.min(profile.damage_limited_range),
                    speed_mps: profile.speed,
                    gravity_mps2: profile.gravity,
                    family: match profile.kind {
                        ShellKind::ArmorPiercing => ShellFamily::Ap,
                        ShellKind::HollowCharge { .. } => ShellFamily::Heat,
                        ShellKind::HighExplosive { .. } => ShellFamily::He,
                        ShellKind::Other => ShellFamily::Unknown,
                    },
                    penetration_mm: profile.penetration_mm,
                    penetration_spread: Some(profile.penetration_randomization),
                    uniform_penetration: profile.uniform_penetration,
                    ricochet_cos: profile.ricochet_cos,
                    obstacle_damage_hp: profile.obstacle_damage_hp(damage),
                    obstacle_penetration: profile.penetrates_obstacles(),
                    obstacle_penetration_loss_mm: profile.obstacle_penetration_loss,
                },
            );
        }
        Ok(stock)
    }
}

pub(super) struct StockAmmunition {
    artillery: bool,
    rounds: BTreeMap<i32, ShellRange>,
}

impl StockAmmunition {
    pub(super) fn stocked_count(&self, available: &[i32]) -> usize {
        self.rounds
            .keys()
            .filter(|id| available.contains(id))
            .count()
    }

    pub(super) fn apply(&self, loadout: &mut Loadout) {
        loadout.artillery = self.artillery;
        loadout.shell_ranges = self.rounds.values().cloned().collect();
    }
}
