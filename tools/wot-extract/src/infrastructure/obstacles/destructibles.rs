use super::{ClientResources, foliage::BUSHES_PATH};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use wot_resources::pxml;

const FIRST_MODULE_KIND: u32 = 73;
const MAX_MODULES: usize = 13;

#[derive(Clone, Copy)]
pub(super) struct Fragment {
    pub part: u32,
    pub health: u32,
    pub cascade: u32,
    pub impact_material: Option<u32>,
}

pub(super) enum Model {
    Single(Fragment),
    Structure(HashMap<String, Fragment>),
}

impl Model {
    pub(super) fn fragile(&self) -> Option<Fragment> {
        match self {
            Self::Single(fragment) if fragment.part == 1 => Some(*fragment),
            _ => None,
        }
    }

    pub(super) fn fragment(&self, name: &str, material: u32) -> Option<Fragment> {
        match self {
            Self::Single(fragment) => Some(*fragment),
            Self::Structure(parts) => parts
                .get(material_name(name))
                .or_else(|| parts.values().find(|fragment| fragment.part == material))
                .copied(),
        }
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    models: HashMap<String, Model>,
    trees: HashMap<String, Tree>,
}

pub(super) struct Tree {
    pub health: u32,
    pub height: f32,
}

impl Catalog {
    pub(super) fn load(client: &mut ClientResources, bushes: &HashSet<String>) -> Result<Self> {
        const PATH: &str = "scripts/destructibles.xml";
        if !client.contains(PATH) {
            return Ok(Self::default());
        }
        let bytes = client.read_bounded(PATH, 16 * 1024 * 1024)?;
        let root = pxml::from_bytes(bytes).context("Read scenery destruction definitions")?;
        let material_kinds = impact_material_kinds(client)?;
        let mut result = Self {
            trees: trees(&root, bushes)?,
            ..Self::default()
        };
        for group in ["fragiles", "fallingAtoms", "structures"] {
            let Some(section) = root.get_child_element(group) else {
                continue;
            };
            for (_, item) in section.iter_child_elements() {
                let Some(model_path) = item
                    .get_child_string("filename")
                    .and_then(|name| name.trim().strip_suffix(".model"))
                else {
                    continue;
                };
                let model = if group == "structures" {
                    let Some(modules) = item.get_child_element("modules") else {
                        continue;
                    };
                    Model::Structure(structure(modules, &material_kinds))
                } else {
                    let Some(health) = health(item) else { continue };
                    Model::Single(Fragment {
                        part: if group == "fallingAtoms" { 2 } else { 1 },
                        health,
                        cascade: 0,
                        impact_material: item
                            .get_child_string("matName")
                            .and_then(|name| impact_material(name.trim(), &material_kinds)),
                    })
                };
                result.models.insert(format!("{model_path}.havok"), model);
            }
        }
        Ok(result)
    }

    pub(super) fn model(&self, path: &str) -> Option<&Model> {
        self.models.get(path)
    }

    pub(super) fn tree(&self, path: &str) -> Option<&Tree> {
        self.trees.get(&path.to_ascii_lowercase())
    }
}

fn trees(root: &pxml::Element, bushes: &HashSet<String>) -> Result<HashMap<String, Tree>> {
    let Some(section) = root.get_child_element("trees") else {
        return Ok(HashMap::new());
    };
    anyhow::ensure!(
        !bushes.is_empty(),
        "Missing or empty {BUSHES_PATH}; cannot classify destructible trees"
    );
    Ok(section
        .iter_child_elements()
        .filter_map(|(_, entry)| {
            let path = entry
                .get_child_string("filename")?
                .trim()
                .to_ascii_lowercase();
            let name = path.rsplit('/').next()?.strip_suffix(".srt")?;
            if bushes.contains(name) {
                return None;
            }
            let height = entry
                .get_child_string("physicParams")?
                .split_whitespace()
                .nth(1)?
                .parse::<f32>()
                .ok()?;
            (height.is_finite() && height > 0.0).then_some((
                path,
                Tree {
                    height,
                    health: health(entry)?,
                },
            ))
        })
        .collect())
}

fn impact_material_kinds(client: &mut ClientResources) -> Result<HashMap<String, u32>> {
    const PATH: &str = "system/data/material_kinds.xml";
    if !client.contains(PATH) {
        return Ok(HashMap::new());
    }
    let bytes = client.read_bounded(PATH, 1024 * 1024)?;
    let root = pxml::from_bytes(&bytes).context("Read collision effect materials")?;
    let mut kinds = HashMap::new();
    for (_, entry) in root.iter_child_elements() {
        if let Some(name) = entry.get_child_string("effect_material").map(str::trim)
            && !name.is_empty()
            && let Some(kind) = entry
                .get_child_integer("id")
                .and_then(|id| u32::try_from(id).ok())
        {
            kinds.entry(name.to_owned()).or_insert(kind);
        }
    }
    Ok(kinds)
}

fn impact_material(name: &str, kinds: &HashMap<String, u32>) -> Option<u32> {
    let surface: String = material_name(name)
        .split('_')
        .next()?
        .chars()
        .filter(char::is_ascii_alphabetic)
        .collect();
    kinds.get(&surface).copied()
}

fn structure(
    modules: &pxml::Element,
    material_kinds: &HashMap<String, u32>,
) -> HashMap<String, Fragment> {
    let definitions: BTreeMap<_, _> = modules
        .iter_child_elements()
        .filter_map(|(_, module)| {
            let name = material_name(module.get_child_string("matName")?.trim());
            let mut tokens = name.split('_');
            tokens.next()?;
            let id = tokens.next()?.parse::<u32>().ok()?;
            let dependencies = tokens
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            Some((id, (name, health(module).unwrap_or(0), dependencies)))
        })
        .take(MAX_MODULES)
        .collect();
    let indexed: BTreeMap<_, _> = definitions
        .into_iter()
        .enumerate()
        .map(|(position, (id, (name, health, dependencies)))| {
            (id, (position, name, health, dependencies))
        })
        .collect();
    indexed
        .values()
        .filter(|(_, _, health, _)| *health != 0)
        .map(|&(position, name, health, ref dependencies)| {
            let mut cascade = 0;
            let mut visited = 1 << position;
            let mut pending = dependencies.clone();
            while let Some(next) = pending.pop() {
                let Some(&(index, _, _, ref dependencies)) = indexed.get(&next) else {
                    continue;
                };
                let bit = 1 << index;
                if visited & bit == 0 {
                    visited |= bit;
                    pending.extend(dependencies);
                    cascade |= bit;
                }
            }
            (
                name.to_owned(),
                Fragment {
                    part: FIRST_MODULE_KIND + position as u32,
                    health,
                    cascade,
                    impact_material: impact_material(name, material_kinds),
                },
            )
        })
        .collect()
}

fn material_name(name: &str) -> &str {
    name.strip_prefix("s_")
        .or_else(|| name.strip_prefix("n_"))
        .unwrap_or(name)
}

fn health(item: &pxml::Element) -> Option<u32> {
    u32::try_from(item.get_child_integer("health")?)
        .ok()
        .filter(|&health| health > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    fn vegetation(paths: &[&str]) -> pxml::Element {
        let mut section = pxml::Element::new();
        for &path in paths {
            let mut entry = pxml::Element::new();
            entry.add_children("filename", pxml::Value::String(path.into()));
            entry.add_children("physicParams", pxml::Value::String("10 3".into()));
            entry.add_children("health", pxml::Value::Integer(3));
            section.add_children("entry", pxml::Value::Element(Box::new(entry)));
        }
        let mut root = pxml::Element::new();
        root.add_children("trees", pxml::Value::Element(Box::new(section)));

        root
    }

    fn modules(names: &[&str], health: i64) -> pxml::Element {
        let mut modules = pxml::Element::new();
        for &name in names {
            let mut module = pxml::Element::new();
            module.add_children("matName", pxml::Value::String(name.into()));
            module.add_children("health", pxml::Value::Integer(health));
            modules.add_children("module", pxml::Value::Element(Box::new(module)));
        }
        modules
    }

    #[test]
    fn numbered_tree_definitions_require_the_bush_catalog_and_exclude_its_entries() {
        let extractor = Actor::named("Resource extractor").who_can(vegetation(&[
            "vegetation/Hawthorn_01.srt",
            "vegetation/Hawthorn_03.srt",
        ]));
        let error = extractor
            .asks(|root| trees(root, &HashSet::new()))
            .err()
            .unwrap();
        assert!(error.to_string().contains("vegetation/bushes.xml"));

        let bushes = HashSet::from(["hawthorn_01".into()]);
        let definitions = extractor.asks(|root| trees(root, &bushes)).unwrap();
        assert_eq!(definitions.len(), 1);
        assert_eq!(definitions["vegetation/hawthorn_03.srt"].health, 3);
    }

    #[test]
    fn sorts_native_module_kinds_and_resolves_transitive_and_cyclic_dependencies() {
        let extractor = Actor::named("Resource extractor").who_can(modules(
            &["s_wood_20_30", "s_wood_40", "s_wood_30_10", "s_wood_10_20"],
            100,
        ));
        let material_kinds = HashMap::from([("wood".into(), 110)]);
        let fragments = extractor.asks(|modules| structure(modules, &material_kinds));

        for (name, kind, cascade) in [
            ("wood_10_20", 73, 0b0110),
            ("wood_20_30", 74, 0b0101),
            ("wood_30_10", 75, 0b0011),
            ("wood_40", 76, 0),
        ] {
            let fragment = fragments[name];
            assert_eq!(
                (
                    fragment.part,
                    fragment.health,
                    fragment.cascade,
                    fragment.impact_material
                ),
                (kind, 100, cascade, Some(110))
            );
        }
    }

    #[test]
    fn assigns_vehicle_wall_helpers_by_havok_material_kind() {
        let walls = modules(&["n_wood0_1", "n_wood0_2"], 10);
        let extractor = Actor::named("Resource extractor")
            .who_can(Model::Structure(structure(&walls, &HashMap::new())));

        for (name, material, expected) in [
            ("s_wall_1", 73, Some(73)),
            ("s_wall_2", 74, Some(74)),
            ("s_ramp_0", 108, None),
        ] {
            let fragment = extractor.asks(|model| model.fragment(name, material));
            assert_eq!(fragment.map(|part| part.part), expected, "{name}");
        }
    }
}
