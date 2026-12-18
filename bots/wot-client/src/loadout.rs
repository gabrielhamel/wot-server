use crate::{InstalledFittings, Loadout};
use anyhow::{Context, Result};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::{OnceCell, Semaphore};
use wot_resources::{
    NATIONS, ResourceBundle,
    catalog::{GunGeometry, VehicleAppearance, VehicleSection},
};

pub(crate) fn loadout(descriptor: &[u8]) -> Option<Loadout> {
    let model = VehicleAppearance::from_descriptor(descriptor)?;
    let compact = |id: u16, kind| (i32::from(id) << 8) | (i32::from(model.nation) << 4) | kind;
    Some(Loadout {
        vehicle_type_id: Some(i64::from(compact(model.type_id, 1))),
        fittings: Some(InstalledFittings {
            chassis: Some(compact(model.chassis, 2)),
            turret: Some(compact(model.turret, 3)),
            gun: Some(compact(model.gun, 4)),
        }),
    })
}

fn pitch_bounds(resources: &ResourceBundle, model: VehicleAppearance) -> Option<[f32; 2]> {
    let nation = NATIONS.get(usize::from(model.nation))?;
    let (source, name) = resources.vehicle_catalog_by_id(nation, model.type_id)?;
    let modules = source.module_index().ok()?;
    let definition = source.vehicle(&name).ok()?;
    let turret = modules
        .mounted_modules(VehicleSection::Turrets, &definition)
        .flatten()
        .find(|module| module.id == model.turret)?;
    let gun = modules
        .turret_guns(&turret)
        .ok()?
        .flatten()
        .find(|module| module.id == model.gun)?;
    let geometry = GunGeometry::read(gun.local, gun.base, None)?;
    Some([
        geometry
            .min_pitch
            .into_iter()
            .map(|(_, pitch)| pitch)
            .reduce(f32::min)?,
        geometry
            .max_pitch
            .into_iter()
            .map(|(_, pitch)| pitch)
            .reduce(f32::max)?,
    ])
}

type CachedPitch = Arc<OnceCell<[f32; 2]>>;
const MAX_CACHED_MODELS: usize = 512;
const MAX_MODEL_READERS: usize = 4;

pub(crate) struct Models {
    resources: ResourceBundle,
    pitch: Mutex<HashMap<VehicleAppearance, CachedPitch>>,
    readers: Arc<Semaphore>,
    pub tracks: [u8; 2],
}

impl Models {
    pub fn load(resources: &ResourceBundle) -> Result<Self> {
        let defaults = resources.vehicle_defaults()?;
        let extras = defaults
            .get_child_element("extras")
            .context("Missing vehicle extras")?;
        let side = |name: &str| -> Result<u8> {
            let index = extras
                .iter_children_all()
                .position(|(key, _)| key == name)
                .context("Missing track extra")?;
            Ok(u8::try_from(index + 1)?)
        };
        Ok(Self {
            resources: resources.clone(),
            pitch: Default::default(),
            readers: Arc::new(Semaphore::new(MAX_MODEL_READERS)),
            tracks: [side("leftTrack0Health")?, side("rightTrack0Health")?],
        })
    }

    pub async fn pitch(&self, model: VehicleAppearance) -> Result<[f32; 2]> {
        let slot = {
            let mut cache = self
                .pitch
                .lock()
                .map_err(|_| anyhow::anyhow!("Model cache unavailable"))?;
            if cache.len() >= MAX_CACHED_MODELS && !cache.contains_key(&model) {
                cache.clear();
            }
            cache.entry(model).or_default().clone()
        };
        let bounds = slot
            .get_or_try_init(|| async {
                let permit = self.readers.clone().acquire_owned().await?;
                let resources = self.resources.clone();
                let span = tracing::Span::current();
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    span.in_scope(|| pitch_bounds(&resources, model).unwrap_or_default())
                })
                .await
                .context("Read gun geometry")
            })
            .await?;
        Ok(*bounds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn derives_compact_equipment_ids_from_the_native_vehicle_descriptor() {
        let client = Actor::named("Driver").who_can(loadout);
        let descriptor = [0x13, 17, 2, 3, 1, 4, 0, 5, 0, 6, 0, 5, 3, 7, 4, 0];
        let equipped = client.reads(&descriptor).unwrap();
        assert_eq!(equipped.vehicle_type_id, Some(0x21111));
        let parts = equipped.fittings.unwrap();
        assert_eq!(parts.chassis, Some(0x10312));
        assert_eq!(parts.turret, Some(0x30513));
        assert_eq!(parts.gun, Some(0x40714));
        assert!(client.reads(&descriptor[..14]).is_none());
    }

    #[tokio::test]
    #[ignore = "Requires WOT_RESOURCE_DIR with stock EU vehicle geometry"]
    async fn concurrent_seats_share_gun_geometry_read_from_the_bundle() {
        let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(std::path::Path::new(&path)).unwrap();
        let stock = resources.stock_vehicle("usa", "A01_T1_Cunningham").unwrap();
        let appearance = VehicleAppearance {
            nation: stock.nation,
            type_id: stock.type_id,
            chassis: stock.chassis,
            gun: stock.gun,
            turret: stock.turret,
        };
        let driver = Actor::named("Driver").who_can(Models::load(&resources).unwrap());
        let observer = Actor::named("Observer").who_can(driver.ability());
        let (driver_view, observed_view) = tokio::join!(
            driver.asks(|models| models.pitch(appearance)),
            observer.asks(|models| models.pitch(appearance)),
        );
        let [min, max] = driver_view.unwrap();
        assert!(min < 0. && max > 0.);
        assert_eq!(observed_view.unwrap(), [min, max]);
        assert_eq!(driver.asks(|models| models.pitch.lock().unwrap().len()), 1);
    }
}
