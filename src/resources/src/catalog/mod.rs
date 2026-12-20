//! Readers for vehicle, crew, item and customization definitions in an extracted bundle.

mod appearance;
mod combat_models;
mod cover;
mod crew;
mod customization;
mod dog_tags;
mod effects;
mod gun_geometry;
mod items;
mod localization;
mod models;
mod modules;
mod prices;
mod stock;
mod vehicles;

pub use appearance::VehicleAppearance;
pub use combat_models::{
    CombatModels, collision_bounds, collision_model, read_device_health, shell_damage, shell_range,
};
pub use cover::DestructibleShotRules;
pub use crew::{
    CrewBookDefinition, CrewPassports, CrewSkinDefinition, PassportGroup, SpecialRecruitDefinition,
};
pub use customization::{CustomizationCatalog, CustomizationItems, CustomizationTable};
pub use effects::{DamageStickerIds, ShotEffectDefinitions};
pub use gun_geometry::{GunGeometry, module_vector, track_carrying_point, turret_position};
pub use items::{ArmorDefinitions, ArtefactFamily, SupplySlotDefinitions};
pub use localization::TranslationCatalog;
pub use models::ArmorFace;
pub use modules::{ResearchUnlock, VehicleModule, VehicleModuleIndex};
pub use prices::{ItemPrice, PriceDefinition, PricedItem, PricedItemKind};
pub use stock::{CREW_ROLES, StockVehicle};
pub use vehicles::{ListedVehicle, VehicleCatalog, VehicleSection};

use crate::ResourceBundle;
use std::io;

impl ResourceBundle {
    fn catalog_extensions(&self) -> Vec<String> {
        let mut extensions: Vec<_> = self
            .read_dir("")
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|extension| self.has_file(&format!("{extension}/extension.xml")))
            .collect();
        extensions.sort();
        extensions
    }
}

fn resource_key(key: &str) -> io::Result<&str> {
    crate::validate_resource_path(key)?;
    if key.contains('/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a single resource identifier",
        ));
    }
    Ok(key)
}

pub fn xml_flag(section: &crate::pxml::Element, key: &str) -> bool {
    section.get_child_boolean(key) == Some(true)
        || section
            .get_child_string(key)
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn missing_battle_catalogs_stop_loading_the_affected_rules() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        ResourceBundle::write_manifest(directory.path(), Default::default(), "fixture".into())?;
        let host = Actor::named("Host").who_can(ResourceBundle::open(directory.path())?);
        assert!(host.asks(ResourceBundle::forbidden_vehicles).is_err());
        assert!(host.asks(CombatModels::load).is_err());
        assert!(host.asks(ResourceBundle::shot_effects).is_err());
        assert!(
            host.asks(|bundle| bundle
                .crew_skill_parameters([("commander_eagleEye", "circularVisionRadius")]))
                .is_err()
        );
        assert!(
            host.asks(|bundle| bundle
                .crew_skill_multipliers([("driver_rammingMaster", "damageEnemiesByRamming")]))
                .is_err()
        );

        let common = directory.path().join("res").join(items::COMMON);
        std::fs::create_dir_all(&common)?;
        crate::pxml::to_writer(
            std::fs::File::create(common.join("shot_effects.xml"))?,
            &crate::pxml::Element::new(),
        )?;
        assert!(
            matches!(host.asks(ResourceBundle::shot_effects), Err(error) if error.to_string().contains("damage_stickers.xml"))
        );
        Ok(())
    }
}
