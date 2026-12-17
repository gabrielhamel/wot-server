use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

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
    pub standard_battle: Option<StandardBattleFormat>,
    pub camouflage_kind: Option<String>,
    pub bounds: [Vec2; 2],
    pub spawns: [Vec2; 2],
    pub base_ids: Vec<i32>,
}

#[derive(Clone, Copy)]
pub struct StandardBattleFormat {
    pub max_players_in_team: usize,
    pub duration: Duration,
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
            variants(
                &mut definitions,
                id,
                name,
                &map,
                &defaults,
                &names,
                entry.get_child_boolean("isDevelopment") == Some(true),
            );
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
    development: bool,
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
        let standard_battle = variant.and_then(|variant| {
            let mode_defaults = defaults
                .get_child_value_at(&["gameplayTypes", tag])
                .and_then(pxml::Value::as_element);
            standard_format(
                mode,
                development || map.get_child_boolean("isDevelopment") == Some(true),
                [Some(variant), mode_defaults, Some(map), Some(defaults)],
            )
        });
        out.push(ArenaDefinition {
            id: (mode_id << 16) | i32::from(id),
            explicit_request_only: explicit == Some(true),
            layout: variant
                .and_then(|variant| layout(name, mode, map, variant, names, standard_battle)),
        });
    }
}

fn standard_format(
    mode: ArenaMode,
    development: bool,
    settings: [Option<&Element>; 4],
) -> Option<StandardBattleFormat> {
    let sections = || settings.into_iter().flatten();
    let explicit = sections().find_map(|section| section.get_child_boolean("explicitRequestOnly"));
    if development || !matches!(mode, ArenaMode::Standard) || explicit == Some(true) {
        return None;
    }
    let integer = |name| sections().find_map(|section| section.get_child_integer(name));
    let max_players_in_team = usize::try_from(integer("maxPlayersInTeam")?).ok()?;
    let duration = Duration::from_secs(u64::try_from(integer("roundLength")?).ok()?);
    (integer("maxTeamsInArena") == Some(2) && !duration.is_zero()).then_some(StandardBattleFormat {
        max_players_in_team,
        duration,
    })
}

fn layout(
    name: &str,
    mode: ArenaMode,
    map: &Element,
    variant: &Element,
    names: &BTreeMap<String, String>,
    standard_battle: Option<StandardBattleFormat>,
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
        standard_battle,
        localized_name,
        bounds,
        geometry: map.get_child_string("geometry")?.to_owned(),
        camouflage_kind: map
            .get_child_string("vehicleCamouflageKind")
            .map(str::to_owned),
        spawns: [spawn("team1")?, spawn("team2")?],
        base_ids: base_ids(variant),
    })
}

fn base_ids(variant: &Element) -> Vec<i32> {
    let mut ids = Vec::new();
    let mut add_points = |team: i32, first_number: i32, count: usize| {
        if count == 1 {
            ids.push(team << 4);
        } else {
            ids.extend(
                (first_number..16)
                    .take(count)
                    .map(|number| team << 4 | number),
            );
        }
    };
    let valid_point = |value: &pxml::Value| value.as_vec2().is_some_and(|point| point.is_finite());
    let neutral = variant
        .iter_children("controlPoint")
        .filter(|value| valid_point(value))
        .count();
    add_points(0, 2, neutral);
    for (team, key) in [(1, "team1"), (2, "team2")] {
        if let Some(bases) = variant
            .get_child_element("teamBasePositions")
            .and_then(|teams| teams.get_child_element(key))
        {
            let positions: BTreeSet<_> = bases
                .iter_children_all()
                .filter_map(|(name, value)| {
                    if !valid_point(value) {
                        return None;
                    }
                    name.strip_prefix("position")?.parse::<u32>().ok()
                })
                .collect();
            add_points(team, 1, positions.len());
        }
    }
    ids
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pxml::Value;
    use wot_screenplay::Actor;

    #[test]
    fn standard_format_inherits_team_size_and_round_length_and_excludes_explicit_maps() {
        let host = Actor::named("Host").who_can(standard_format);
        let mut defaults = Element::new();
        defaults.add_children("maxPlayersInTeam", Value::Integer(15));
        defaults.add_children("roundLength", Value::Integer(900));
        defaults.add_children("maxTeamsInArena", Value::Integer(2));
        let mut mode = Element::new();
        mode.add_children("roundLength", Value::Integer(600));
        let mut map = Element::new();
        let layers = [Some(&mode), None, Some(&map), Some(&defaults)];
        let format = host
            .asks(|format_for| format_for(ArenaMode::Standard, false, layers))
            .unwrap();
        assert_eq!(format.max_players_in_team, 15);
        assert_eq!(format.duration, Duration::from_secs(600));
        assert!(
            host.asks(|format_for| format_for(ArenaMode::Standard, true, layers))
                .is_none()
        );
        assert!(
            host.asks(|format_for| format_for(ArenaMode::Assault, false, layers))
                .is_none()
        );
        map.add_children("explicitRequestOnly", Value::Boolean(true));
        assert!(
            host.asks(|format_for| format_for(
                ArenaMode::Standard,
                false,
                [Some(&mode), None, Some(&map), Some(&defaults)]
            ))
            .is_none()
        );
    }

    #[test]
    fn marker_numbers_follow_counts_of_neutral_points_and_distinct_team_bases() {
        let point = Value::String("3 4".into());
        let mut host = Actor::named("Host").who_can(Element::new());
        assert!(host.asks(base_ids).is_empty());
        host.attempts_to(|variant| variant.add_children("controlPoint", point.clone()));
        assert_eq!(host.asks(base_ids), [0]);
        host.attempts_to(|variant| variant.add_children("controlPoint", point.clone()));
        let mut bases = Element::new();
        for name in ["position3", "position9", "position9"] {
            bases.add_children(name, point.clone());
        }
        let mut teams = Element::new();
        teams.add_children("team2", Value::Element(Box::new(bases)));
        host.attempts_to(|variant| {
            variant.add_children("teamBasePositions", Value::Element(Box::new(teams)))
        });
        assert_eq!(host.asks(base_ids), [2, 3, 33, 34]);
    }
}
