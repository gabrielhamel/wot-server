use super::resource_key;
use crate::{ResourceBundle, gettext};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub enum TranslationCatalog<'a> {
    Artefacts,
    CrewBooks,
    CrewPerks,
    CrewSkins,
    Customization,
    Nations,
    Crew(&'a str),
    Vehicles(&'a str),
}

impl ResourceBundle {
    pub fn translations(
        &self,
        catalog: TranslationCatalog<'_>,
    ) -> Option<BTreeMap<String, String>> {
        let key = match catalog {
            TranslationCatalog::Artefacts => "artefacts",
            TranslationCatalog::CrewBooks => "crew_books",
            TranslationCatalog::CrewPerks => "crew_perks",
            TranslationCatalog::CrewSkins => "crew_skins",
            TranslationCatalog::Customization => "vehicle_customization",
            TranslationCatalog::Nations => "nations",
            TranslationCatalog::Crew(nation) => &format!("{}_crew", resource_key(nation).ok()?),
            TranslationCatalog::Vehicles(nation) => {
                &format!("{}_vehicles", resource_key(nation).ok()?)
            }
        };
        gettext::localized_names(self.read(format!("text/lc_messages/{key}.mo")).ok()?)
    }

    pub fn vehicle_names(&self, nation: &str) -> Option<BTreeMap<String, String>> {
        let locale = if nation == "uk" && self.has_file("text/lc_messages/gb_vehicles.mo") {
            "gb"
        } else {
            nation
        };
        self.translations(TranslationCatalog::Vehicles(locale))
    }

    pub fn crew_names(&self, nation: &str) -> Option<(String, BTreeMap<String, String>)> {
        let locale = if nation == "uk" { "gb" } else { nation };
        Some((
            format!("{locale}_crew"),
            self.translations(TranslationCatalog::Crew(locale))?,
        ))
    }
}
