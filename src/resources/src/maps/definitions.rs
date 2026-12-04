use std::collections::BTreeMap;

use anyhow::{Context, Result};
use glam::Vec2;

use crate::{
    ResourceBundle,
    pxml::{self, Element},
};

pub struct ArenaDefinition {
    pub id: i32,
    pub explicit_request_only: bool,
    pub layout: Option<ArenaLayout>,
}

pub struct ArenaLayout {
    pub geometry: String,
    pub name: String,
    pub localized_name: Option<String>,
    pub mode: ArenaMode,
    pub camouflage_kind: Option<String>,
    pub bounds: [Vec2; 2],
    pub spawns: [Vec2; 2],
}

#[derive(Clone, Copy)]
pub enum ArenaMode {
    Standard,
    Encounter,
    Assault,
    AssaultReversed,
}

impl ResourceBundle {
    pub fn arena_definitions(&self) -> Result<Vec<ArenaDefinition>> {
        const LIST: &str = "scripts/arena_defs/_list_.xml";
        if !self.has_file(LIST) {
            return Ok(Vec::new());
        }
        let list = self.read_xml(LIST)?;
        let defaults = self.read_xml("scripts/arena_defs/_default_.xml")?;
        let names = self
            .read("text/lc_messages/arenas.mo")
            .ok()
            .and_then(crate::gettext::localized_names)
            .unwrap_or_default();
        let mut definitions = Vec::new();
        for entry in list
            .iter_children("map")
            .filter_map(pxml::Value::as_element)
        {
            if entry.get_child_boolean("isHangar") == Some(true) {
                continue;
            }
            let Some(id) = entry
                .get_child_integer("id")
                .and_then(|id| u16::try_from(id).ok())
            else {
                continue;
            };
            let name = entry
                .get_child_string("name")
                .context("Arena entry has no name")?;
            let path = format!("scripts/arena_defs/{name}.xml");
            if entry.get_child_boolean("isDevelopment") == Some(true) && !self.has_file(&path) {
                continue;
            }
            let map = self.read_xml(&path)?;
            variants(&mut definitions, id, name, &map, &defaults, &names);
        }
        Ok(definitions)
    }
}

fn variants(
    out: &mut Vec<ArenaDefinition>,
    id: u16,
    name: &str,
    map: &Element,
    defaults: &Element,
    names: &BTreeMap<String, String>,
) {
    let Some(gameplays) = map.get_child_element("gameplayTypes") else {
        out.push(ArenaDefinition {
            id: i32::from(id),
            explicit_request_only: false,
            layout: None,
        });
        return;
    };
    for (tag, mode_id, mode) in [
        ("ctf", 0, ArenaMode::Standard),
        ("domination", 1, ArenaMode::Encounter),
        ("assault", 2, ArenaMode::Assault),
        ("assault2", 6, ArenaMode::AssaultReversed),
    ] {
        let Some(value) = gameplays.get_child(tag) else {
            continue;
        };
        let variant = value.as_element();
        let explicit = variant
            .and_then(|data| data.get_child_boolean("explicitRequestOnly"))
            .or_else(|| {
                defaults
                    .get_child_value_at(&["gameplayTypes", tag, "explicitRequestOnly"])
                    .and_then(pxml::Value::as_boolean)
            });
        out.push(ArenaDefinition {
            id: (mode_id << 16) | i32::from(id),
            explicit_request_only: explicit == Some(true),
            layout: variant.and_then(|variant| layout(name, mode, map, variant, names)),
        });
    }
}

fn layout(
    name: &str,
    mode: ArenaMode,
    map: &Element,
    variant: &Element,
    names: &BTreeMap<String, String>,
) -> Option<ArenaLayout> {
    let corner = |key| {
        map.get_child_value_at(&["boundingBox", key])
            .and_then(pxml::Value::as_vec2)
            .filter(|p| p.is_finite())
    };
    let bounds = [corner("bottomLeft")?, corner("upperRight")?];
    if !bounds[0].cmplt(bounds[1]).all() {
        return None;
    }
    let spawn = |team| {
        variant
            .get_child_value_at(&["teamSpawnPoints", team, "position"])
            .or_else(|| variant.get_child_value_at(&["teamBasePositions", team, "position1"]))
            .and_then(pxml::Value::as_vec2)
            .filter(|p| p.is_finite())
    };
    let key = map.get_child_string("name").unwrap_or(name);
    let localized_name = names
        .get(key.strip_prefix("#arenas:").unwrap_or(key))
        .or_else(|| names.get(&format!("{name}/name")))
        .cloned();
    Some(ArenaLayout {
        name: name.into(),
        mode,
        localized_name,
        bounds,
        geometry: map.get_child_string("geometry")?.to_owned(),
        camouflage_kind: map
            .get_child_string("vehicleCamouflageKind")
            .map(str::to_owned),
        spawns: [spawn("team1")?, spawn("team2")?],
    })
}

pub(super) fn visibility_mask(
    resources: &ResourceBundle,
    geometry: &str,
    arena_type: i32,
) -> Result<u32> {
    let gameplay = (arena_type >> 16) as u32;
    let tag = match gameplay {
        0 => "ctf",
        1 => "domination",
        2 => "assault",
        6 => "assault2",
        _ => anyhow::bail!("Unknown Training Room gameplay {gameplay}"),
    };
    let settings = resources.read_xml(&format!("{geometry}/space.settings"))?;
    let bit = if let Some(flags) = settings.get_child_element("spaceVisibilityFlags") {
        flags
            .iter_children("type")
            .filter_map(pxml::Value::as_element)
            .find(|flag| flag.get_child_string("tag") == Some(tag))
            .and_then(|flag| flag.get_child_integer("bitIndex"))
            .and_then(|bit| u32::try_from(bit).ok())
            .context("Missing gameplay visibility bit")?
    } else {
        gameplay
    };
    anyhow::ensure!(bit < 20, "Invalid gameplay visibility bit");
    Ok(1 << bit)
}
