use super::items::COMMON;
use crate::{ResourceBundle, pxml::Element};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

const STICKERS: &str = "scripts/item_defs/vehicles/common/damage_stickers.xml";
#[derive(Default)]
pub struct ShotEffectDefinitions {
    pub legacy: BTreeMap<String, u8>,
    pub stickers: BTreeMap<String, DamageStickerIds>,
    pub prefabs: BTreeMap<String, u8>,
    pub defaults: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DamageStickerIds {
    pub pierced: Option<u8>,
    pub resisted: Option<u8>,
}

impl ResourceBundle {
    pub fn has_damage_stickers(&self) -> bool {
        self.has_file(STICKERS)
    }

    pub fn shot_effects(&self) -> Result<Option<ShotEffectDefinitions>> {
        let legacy = format!("{COMMON}/shot_effects.xml");
        let prefabs = format!("{COMMON}/prefab_effects/shot_effects.xml");
        let vehicle = format!("{COMMON}/vehicle.xml");
        if [&legacy, &prefabs, &vehicle]
            .into_iter()
            .all(|path| !self.has_file(path))
        {
            return Ok(None);
        }
        let effects = self.read_xml(&legacy)?;
        let legacy = effect_indices(&effects)?;
        let stickers = if self.has_damage_stickers() {
            damage_sticker_ids(&effects, self.read_xml(STICKERS)?.as_ref())?
        } else {
            BTreeMap::new()
        };
        let prefabs = effect_indices(self.read_xml(&prefabs)?.as_ref())?;
        let vehicle = self.vehicle_defaults()?;
        let defaults = vehicle
            .get_child_element("defaultPrefabEffects")
            .and_then(|defaults| defaults.get_child_element("shot"))
            .context("Missing default shell prefab effects")?
            .iter_children_all()
            .filter_map(|(name, value)| Some((name.clone(), value.as_string()?.trim().to_owned())))
            .collect();
        Ok(Some(ShotEffectDefinitions {
            legacy,
            prefabs,
            stickers,
            defaults,
        }))
    }
}
fn damage_sticker_ids(
    effects: &Element,
    stickers: &Element,
) -> Result<BTreeMap<String, DamageStickerIds>> {
    let ids: BTreeMap<_, _> = stickers
        .iter_children_all()
        .filter(|(name, _)| !matches!(name.as_str(), "texture" | "xmlns:xmlref"))
        .enumerate()
        .map(|(id, (name, _))| Ok((name.as_str(), u8::try_from(id)?)))
        .collect::<Result<_>>()?;
    effects
        .iter_children_all()
        .filter_map(|(effect, value)| {
            Some((
                effect,
                value.as_element()?.get_child_element("targetStickers")?,
            ))
        })
        .map(|(effect, target)| {
            let resolve = |name| {
                target
                    .get_child_string(name)
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(|sticker| {
                        ids.get(sticker).copied().with_context(|| {
                            format!("Unknown damage sticker {sticker} for shell effect {effect}")
                        })
                    })
                    .transpose()
            };
            Ok((
                effect.clone(),
                DamageStickerIds {
                    pierced: resolve("armorPierced")?,
                    resisted: resolve("armorResisted")?,
                },
            ))
        })
        .collect()
}

fn effect_indices(table: &Element) -> Result<BTreeMap<String, u8>> {
    table
        .iter_children_all()
        .filter(|(name, _)| name != "xmlns:xmlref")
        .enumerate()
        .map(|(index, (name, _))| {
            ensure!(
                index < usize::from(u8::MAX),
                "Too many shell effect entries"
            );
            Ok((name.clone(), u8::try_from(index)?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pxml::Value;
    use wot_screenplay::Actor;

    #[test]
    fn resolves_penetration_and_resisted_stickers_from_each_shot_effect() {
        let mut stickers = Element::new();
        for name in ["texture", "ap_hole", "xmlns:xmlref", "ap_scar", "he_scar"] {
            stickers.add_children(name, Value::String(String::new()));
        }
        let mut effects = Element::new();
        for (name, pierced, resisted) in [
            ("ap", Some("ap_hole"), " ap_scar "),
            ("he", None, "he_scar"),
            ("smoke", None, ""),
        ] {
            let mut shot = Element::new();
            let mut target = Element::new();
            if let Some(pierced) = pierced {
                target.add_children("armorPierced", Value::String(pierced.into()));
            }
            target.add_children("armorResisted", Value::String(resisted.into()));
            shot.add_children("targetStickers", Value::Element(Box::new(target)));
            effects.add_children(name, Value::Element(Box::new(shot)));
        }
        let observer = Actor::named("Observer").who_can(stickers);
        assert_eq!(
            observer
                .asks(|stickers| damage_sticker_ids(&effects, stickers))
                .unwrap(),
            BTreeMap::from([
                (
                    "ap".to_owned(),
                    DamageStickerIds {
                        pierced: Some(0),
                        resisted: Some(1)
                    }
                ),
                (
                    "he".to_owned(),
                    DamageStickerIds {
                        pierced: None,
                        resisted: Some(2)
                    }
                ),
                ("smoke".to_owned(), DamageStickerIds::default()),
            ])
        );
    }
}
