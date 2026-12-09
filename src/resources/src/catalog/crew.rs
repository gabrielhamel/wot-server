use std::collections::BTreeMap;

use super::{PriceDefinition, resource_key, xml_flag};
use crate::{NATIONS, ResourceBundle, pxml::Element};
use anyhow::{Context, Result};

pub struct CrewBookDefinition {
    pub id: u16,
    pub kind: String,
    pub xp: u32,
    pub nation: Option<u8>,
    pub name_key: Option<String>,
    pub price: PriceDefinition,
    pub not_in_shop: bool,
}

pub struct CrewSkinDefinition {
    pub id: u16,
    pub name_keys: [Option<String>; 2],
    pub icon: Option<String>,
    pub realms: Vec<String>,
    pub nation: Option<u8>,
    pub female: Option<bool>,
    pub max_owned: Option<u32>,
    pub price: PriceDefinition,
    pub not_in_shop: bool,
}

impl ResourceBundle {
    pub fn crew_books(&self) -> Result<Vec<CrewBookDefinition>> {
        let types = self.read_xml("scripts/item_defs/crewBooks/crewBookTypes.xml")?;
        let groups = self.read_xml("scripts/item_defs/crewBooks/priceGroups.xml")?;
        let books = self.read_xml("scripts/item_defs/crewBooks/crewBooks.xml")?;
        let types: BTreeMap<_, _> = types
            .iter_child_elements()
            .filter_map(|(_, item)| {
                Some((
                    item.get_child_string("type")?.trim(),
                    item.get_child_integer("exp")?,
                ))
            })
            .collect();
        let prices = price_groups(&groups);
        books
            .iter_child_elements()
            .map(|(_, item)| {
                let kind = item
                    .get_child_string("type")
                    .context("Missing crew book type")?
                    .trim();
                let price_group = item
                    .get_child_string("priceGroup")
                    .context("Missing crew book price group")?
                    .trim();
                let nation = item
                    .get_child_element("filters")
                    .and_then(|filters| filters.get_child_string("nation"))
                    .map(|nation| nation_id(nation.trim()).context("Unknown crew book nation"))
                    .transpose()?;
                Ok(CrewBookDefinition {
                    id: u16::try_from(
                        item.get_child_integer("id")
                            .context("Missing crew book id")?,
                    )?,
                    kind: kind.to_owned(),
                    xp: u32::try_from(*types.get(kind).context("Unknown crew book type")?)?,
                    nation,
                    name_key: item
                        .get_child_string("name")
                        .and_then(|name| name.trim().strip_prefix("#crew_books:"))
                        .map(str::to_owned),
                    not_in_shop: item.get_child_boolean("notInShop") == Some(true),
                    price: *prices
                        .get(price_group)
                        .context("Unknown crew book price group")?,
                })
            })
            .collect()
    }

    pub fn crew_skins(&self) -> Result<Vec<CrewSkinDefinition>> {
        let groups = self.read_xml("scripts/item_defs/crewSkins/priceGroups.xml")?;
        let skins = self.read_xml("scripts/item_defs/crewSkins/crewSkins.xml")?;
        let prices = price_groups(&groups);
        skins
            .iter_child_elements()
            .map(|(_, item)| {
                let group = item
                    .get_child_string("priceGroup")
                    .context("Missing crew skin price group")?
                    .trim();
                let filters = item.get_child_element("filters");
                let nation = filters
                    .and_then(|filters| filters.get_child_string("nation"))
                    .map(str::trim)
                    .filter(|nation| !nation.is_empty())
                    .map(|nation| nation_id(nation).context("Unknown crew skin nation"))
                    .transpose()?;
                let female = match filters
                    .and_then(|filters| filters.get_child_string("sex"))
                    .map(str::trim)
                {
                    Some("male") => Some(false),
                    Some("female") => Some(true),
                    _ => None,
                };
                Ok(CrewSkinDefinition {
                    id: u16::try_from(
                        item.get_child_integer("id")
                            .context("Missing crew skin id")?,
                    )?,
                    name_keys: ["firstName", "lastName"].map(|field| {
                        item.get_child_string(field)
                            .and_then(|name| name.strip_prefix("#crew_skins:"))
                            .map(str::to_owned)
                    }),
                    icon: item.get_child_string("icon").map(str::to_owned),
                    realms: item
                        .get_child_string("realms")
                        .unwrap_or_default()
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect(),
                    nation,
                    female,
                    max_owned: item
                        .get_child_integer("maxCount")
                        .map(u32::try_from)
                        .transpose()?,
                    price: *prices.get(group).context("Unknown crew skin price group")?,
                    not_in_shop: xml_flag(item, "notInShop"),
                })
            })
            .collect()
    }

    fn nation_crew(&self, nation: &str) -> std::io::Result<Box<Element>> {
        let nation = resource_key(nation)?;
        self.read_xml(&format!("scripts/item_defs/tankmen/{nation}.xml"))
    }

    pub fn crew_skill_parameters<const N: usize>(
        &self,
        attributes: [(&str, &str); N],
    ) -> Result<[f32; N]> {
        let path = "scripts/item_defs/tankmen/tankmen.xml";
        let mut result = [0.0; N];
        if !self.has_file(path) {
            return Ok(result);
        }
        let doc = self.read_xml(path)?;
        for (result, (skill, name)) in result.iter_mut().zip(attributes) {
            *result = ["skills", skill, "UISettings", "descr"]
                .into_iter()
                .try_fold(doc.as_ref(), |e, key| e.get_child_element(key))
                .and_then(|args| {
                    args.iter_child_elements().find_map(|(_, arg)| {
                        (arg.get_child_string("paramName")? == name)
                            .then(|| arg.get_child_float("value"))
                            .flatten()
                    })
                })
                .filter(|v| v.is_finite())
                .with_context(|| format!("Missing {skill} parameter {name}"))?;
        }
        Ok(result)
    }

    pub fn crew_skill_multipliers<const N: usize>(
        &self,
        attributes: [(&str, &str); N],
    ) -> Result<Option<[f32; N]>> {
        let path = "scripts/item_defs/tankmen/tankmen.xml";
        if !self.has_file(path) {
            return Ok(None);
        }
        let definitions = self.read_xml(path)?;
        let mut multipliers = [1.0; N];
        for (result, (skill, name)) in multipliers.iter_mut().zip(attributes) {
            let stats = ["skills", skill, "UISettings", "kpi"]
                .iter()
                .try_fold(definitions.as_ref(), |node, key| {
                    node.get_child_element(key)
                })
                .with_context(|| format!("Missing coefficients for {skill}"))?;
            *result = stats
                .iter_child_elements()
                .filter(|(operation, stat)| {
                    *operation == "mul" && stat.get_child_string("name") == Some(name)
                })
                .find_map(|(_, stat)| stat.get_child_float("value"))
                .filter(|value| value.is_finite() && *value >= 0.0)
                .with_context(|| format!("Missing {skill} multiplier {name}"))?;
        }
        Ok(Some(multipliers))
    }
}

fn price_groups(groups: &Element) -> BTreeMap<&str, PriceDefinition> {
    groups
        .iter_child_elements()
        .filter_map(|(_, group)| {
            Some((
                group.get_child_string("name")?.trim(),
                PriceDefinition::from_definition(group),
            ))
        })
        .collect()
}

fn nation_id(nation: &str) -> Option<u8> {
    NATIONS
        .iter()
        .position(|&name| name == nation)
        .map(|id| id as u8)
}

pub struct CrewPassports {
    pub standard_group: Option<u16>,
    pub groups: Vec<PassportGroup>,
}

pub struct PassportGroup {
    pub id: u16,
    pub male: bool,
    pub not_in_shop: bool,
    pub parts: [Vec<u16>; 3],
}

pub struct SpecialRecruitDefinition {
    pub key: String,
    pub group: u16,
    pub name_labels: [String; 2],
    pub passport: [u16; 3],
    pub roles: Vec<u8>,
    pub passport_locked: bool,
    pub female: bool,
}

impl ResourceBundle {
    pub fn crew_passports(&self, nation: &str) -> std::io::Result<CrewPassports> {
        let config = self.nation_crew(nation)?;
        let normal = config.get_child_element("normalGroups");
        let standard_group = normal
            .and_then(|groups| groups.get_child_element("men1"))
            .and_then(|group| u16::try_from(group.get_child_integer("groupID")?).ok());
        let groups = normal
            .into_iter()
            .flat_map(Element::iter_child_elements)
            .filter_map(|(_, group)| {
                Some(PassportGroup {
                    id: u16::try_from(group.get_child_integer("groupID")?).ok()?,
                    male: group.get_child_string("sex").map(str::trim) == Some("male"),
                    not_in_shop: group.get_child_boolean("notInShop") == Some(true),
                    parts: ["firstNames", "lastNames", "icons"].map(|name| {
                        group
                            .get_child_element(name)
                            .into_iter()
                            .flat_map(Element::iter_children_all)
                            .filter_map(|(key, _)| key.strip_prefix('_')?.parse().ok())
                            .collect()
                    }),
                })
            })
            .collect();
        Ok(CrewPassports {
            standard_group,
            groups,
        })
    }

    pub fn special_recruits(&self, nation: &str) -> std::io::Result<Vec<SpecialRecruitDefinition>> {
        let definitions = self.nation_crew(nation)?;
        let groups = definitions.get_child_element("premiumGroups");
        Ok(groups
            .into_iter()
            .flat_map(Element::iter_child_elements)
            .filter_map(|(key, group)| {
                let id = u16::try_from(group.get_child_integer("groupID")?).ok()?;
                let (first, first_name) = passport_part(group, "firstNames")?;
                let (last, last_name) = passport_part(group, "lastNames")?;
                let (portrait, _) = passport_part(group, "icons")?;
                let roles = group
                    .get_child_string("roles")
                    .unwrap_or_default()
                    .split_whitespace()
                    .filter_map(|role| {
                        super::CREW_ROLES
                            .iter()
                            .find_map(|&(key, id)| (key == role).then_some(id))
                    })
                    .collect();
                Some(SpecialRecruitDefinition {
                    key: key.to_owned(),
                    group: id,
                    passport: [first, last, portrait],
                    roles,
                    name_labels: [first_name.to_owned(), last_name.to_owned()],
                    female: group
                        .get_child_string("sex")
                        .is_some_and(|sex| sex.trim() == "female"),
                    passport_locked: group
                        .get_child_string("tags")
                        .unwrap_or_default()
                        .split_whitespace()
                        .any(|tag| tag == "passportReplacementForbidden"),
                })
            })
            .collect())
    }
}
fn passport_part<'a>(group: &'a Element, section: &str) -> Option<(u16, &'a str)> {
    group
        .get_child_element(section)?
        .iter_children_all()
        .find_map(|(key, value)| Some((key.strip_prefix('_')?.parse().ok()?, value.as_string()?)))
}
