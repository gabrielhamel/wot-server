//! Resolve only the mounted model parts announced in a seat's visible contact.
use anyhow::{Context, Result};
use glam::Vec3;
use std::{collections::HashMap, sync::Arc};
use tokio::task::JoinSet;
use wot_resources::{
    NATIONS, ResourceBundle,
    catalog::{CombatModels, VehicleAppearance, VehicleModule, VehicleSection},
    pxml::Value,
};
use wot_shared_kernel::MountedArmor;

use crate::domain::{Pose, State, armor::StockArmor};

fn vector(part: &VehicleModule<'_>, name: &str) -> Option<Vec3> {
    part.local
        .and_then(|local| local.get_child_value(name))
        .or_else(|| part.base.get_child_value(name))
        .and_then(Value::as_vec3)
        .filter(|v| v.is_finite())
}

fn read(
    appearance: VehicleAppearance,
    files: &ResourceBundle,
    models: &CombatModels,
) -> Result<StockArmor> {
    let nation = NATIONS
        .get(usize::from(appearance.nation))
        .context("Unknown nation")?;
    let (source, name) = files
        .vehicle_catalog_by_id(nation, appearance.type_id)
        .context("Unknown visible vehicle type")?;
    let vehicle = source.vehicle(&name)?;
    let index = source.module_index()?;
    let mounted = |section, id| {
        index
            .mounted_modules(section, &vehicle)
            .filter_map(Result::ok)
            .find(|module| module.id == id)
    };
    let chassis =
        mounted(VehicleSection::Chassis, appearance.chassis).context("Unknown visible chassis")?;
    let turret =
        mounted(VehicleSection::Turrets, appearance.turret).context("Unknown visible turret")?;
    let gun = index
        .turret_guns(&turret)?
        .filter_map(Result::ok)
        .find(|g| g.id == appearance.gun)
        .context("Unknown visible gun")?;
    let hull = vehicle
        .get_child_element("hull")
        .context("Missing hull model definition")?;
    let hull_offset = vector(&chassis, "hullPosition").context("Missing hull position")?;
    let pivot = hull
        .get_child_element("turretPositions")
        .and_then(|list| list.iter_children_all().next())
        .and_then(|(_, v)| v.as_vec3())
        .filter(|v| v.is_finite())
        .context("Missing turret position")?;
    let mesh = |part: &VehicleModule<'_>, offset| -> Result<_> {
        Ok(models
            .mesh(files, part.local, part.base)?
            .map(|mesh| MountedArmor { offset, mesh }))
    };
    let parts = [
        mesh(&chassis, Vec3::ZERO)?,
        models.mesh(files, None, hull)?.map(|mesh| MountedArmor {
            offset: hull_offset,
            mesh,
        }),
        mesh(&turret, Vec3::ZERO)?,
        match vector(&turret, "gunPosition") {
            Some(offset) => mesh(&gun, offset)?,
            None => None,
        },
    ];
    anyhow::ensure!(
        parts.iter().any(Option::is_some),
        "No collision meshes available"
    );
    Ok(StockArmor::new(parts, hull_offset + pivot))
}
const CACHE_ENTRIES: usize = 64;
const LOADERS: usize = 2;

#[derive(Default)]
pub(super) struct VisibleModels {
    models: HashMap<VehicleAppearance, (u64, Option<Arc<StockArmor>>)>,
    pending: HashMap<VehicleAppearance, tokio::task::Id>,
    loaders: JoinSet<(VehicleAppearance, Option<Arc<StockArmor>>)>,
    access: u64,
}

impl VisibleModels {
    pub fn attach(
        &mut self,
        files: &ResourceBundle,
        stock: Option<&Arc<CombatModels>>,
        state: &State,
        poses: &mut [Pose],
    ) {
        while let Some(done) = self.loaders.try_join_next() {
            let (key, model) = match done {
                Ok(loaded) => loaded,
                Err(error) => {
                    self.pending.retain(|_, id| *id != error.id());
                    tracing::error!(%error, "Visible model loader failed");
                    continue;
                }
            };
            self.pending.remove(&key);
            if self.models.len() >= CACHE_ENTRIES
                && let Some((&old, _)) = self.models.iter().min_by_key(|(_, entry)| entry.0)
            {
                self.models.remove(&old);
            }
            self.models.insert(key, (self.access, model));
        }
        for pose in poses {
            let key = state
                .visible
                .iter()
                .find(|c| c.vehicle == pose.vehicle)
                .and_then(|c| c.appearance);
            if let Some(key) = key {
                self.access = self.access.saturating_add(1);
                match self.models.get_mut(&key) {
                    Some((used, model)) => {
                        *used = self.access;
                        if let Some(model) = model {
                            model.apply_dimensions(pose);
                            pose.armor = Some(model.clone());
                        }
                    }
                    None if let Some(stock) = stock
                        && self.loaders.len() < LOADERS
                        && !self.pending.contains_key(&key) =>
                    {
                        let files = files.clone();
                        let stock = stock.clone();
                        let span = tracing::info_span!(
                            "bot.load_visible_model",
                            ddd.bounded_context.name = "bot_controller",
                            input.vehicle.nation = key.nation,
                            input.vehicle.type_id = key.type_id,
                            input.vehicle.chassis_id = key.chassis,
                            input.vehicle.turret_id = key.turret,
                            input.vehicle.gun_id = key.gun,
                            output.outcome = tracing::field::Empty
                        );
                        let handle = self.loaders.spawn_blocking(move || {
                            span.in_scope(|| {
                                let model = read(key, &files, &stock).ok().map(Arc::new);
                                span.record(
                                    "output.outcome",
                                    if model.is_some() {
                                        "loaded"
                                    } else {
                                        "unavailable"
                                    },
                                );
                                (key, model)
                            })
                        });
                        self.pending.insert(key, handle.id());
                    }
                    None => {}
                }
            }
            if pose.aim_points.is_empty()
                && let Some(position) = pose.position
            {
                pose.aim_points.push(position + Vec3::Y);
            }
            if pose.track_half_width <= 0.0 {
                pose.track_half_width = 1.5;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ShellFamily, ShellRange, armor::EstimateArmor};

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with stock EU vehicle geometry"]
    fn visible_cunningham_stock_model_has_exposed_plates_and_track_shots() {
        let dir = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let files = ResourceBundle::open(std::path::Path::new(&dir)).unwrap();
        let v = files.stock_vehicle("usa", "A01_T1_Cunningham").unwrap();
        let key = VehicleAppearance {
            nation: v.nation,
            type_id: v.type_id,
            chassis: v.chassis,
            turret: v.turret,
            gun: v.gun,
        };
        let model = read(key, &files, &CombatModels::load(&files).unwrap()).unwrap();
        let mut pose = Pose {
            position: Some(Vec3::ZERO),
            ..Default::default()
        };
        model.apply_dimensions(&mut pose);
        assert!(pose.track_half_width > 0.0 && !pose.aim_points.is_empty());
        let he = ShellRange {
            shell: 10,
            family: ShellFamily::He,
            penetration_mm: [40.0; 2],
            penetration_spread: Some(0.25),
            speed_mps: 600.0,
            metres: 600.0,
            ..Default::default()
        };
        let ap = ShellRange {
            shell: 11,
            family: ShellFamily::Ap,
            penetration_mm: [150.0; 2],
            penetration_spread: Some(0.25),
            speed_mps: 600.0,
            metres: 600.0,
            ..Default::default()
        };
        let options = model.estimate(&pose, Vec3::new(40.0, 1.0, 0.0), &[he, ap], &[10, 11]);
        assert!(
            options
                .iter()
                .any(|o| o.shell == 10 && o.hull && o.penetration_chance.is_some_and(|p| p > 0.8))
        );
        assert!(options.iter().any(|o| o.shell == 11 && o.track && o.hull));
    }
}
