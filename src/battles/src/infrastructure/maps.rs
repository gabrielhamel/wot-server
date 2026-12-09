use anyhow::Result;
use glam::Vec2;
use std::collections::HashMap;
use wot_resources::ResourceBundle;
use wot_resources::maps::{ArenaLayout, ArenaMode};
use wot_shared_kernel::ArenaSeason;

#[derive(Clone)]
pub(super) struct ArenaMap {
    pub(super) geometry: String,
    pub(super) season: ArenaSeason,
    pub(super) name: String,
    pub(super) random_duration: Option<std::time::Duration>,
    pub(super) spawns: [Vec2; 2],
    pub(super) bounds: [Vec2; 2],
    pub(super) base_ids: Vec<i32>,
}

impl From<ArenaLayout> for ArenaMap {
    fn from(layout: ArenaLayout) -> Self {
        let season = match layout.camouflage_kind.as_deref() {
            Some("winter") => ArenaSeason::Winter,
            Some("desert") => ArenaSeason::Desert,
            _ => ArenaSeason::Summer,
        };
        let mode = match layout.mode {
            ArenaMode::Standard => "Standard Battle",
            ArenaMode::Encounter => "Encounter",
            ArenaMode::Assault => "Assault",
            ArenaMode::AssaultReversed => "Assault (reversed)",
        };
        let label = layout.localized_name.unwrap_or_else(|| {
            let name = &layout.name;
            name.split_once('_')
                .map_or(name.as_str(), |(_, rest)| rest)
                .split('_')
                .map(|word| {
                    let mut letters = word.chars();
                    letters.next().map_or_else(String::new, |first| {
                        first.to_uppercase().chain(letters).collect()
                    })
                })
                .collect::<Vec<_>>()
                .join(" ")
        });
        Self {
            random_duration: layout
                .standard_battle
                .filter(|format| format.max_players_in_team >= crate::contract::RANDOM_TEAM_SIZE)
                .map(|format| format.duration),
            bounds: layout.bounds,
            spawns: layout.spawns,
            base_ids: layout.base_ids,
            season,
            geometry: layout.geometry,
            name: format!("{label} · {mode}"),
        }
    }
}

pub(super) fn load(resources: &ResourceBundle) -> Result<HashMap<i32, Option<ArenaMap>>> {
    Ok(resources
        .arena_definitions()?
        .into_iter()
        .filter(|definition| !definition.explicit_request_only)
        .map(|definition| (definition.id, definition.layout.map(ArenaMap::from)))
        .collect())
}
