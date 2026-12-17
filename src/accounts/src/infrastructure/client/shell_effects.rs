use super::item_prices::Price;
use anyhow::Result;
use wot_resources::ResourceBundle;
use wot_resources::pxml::Element;
use wot_shared_kernel::ShellEffects;

const NO_PREFAB: u8 = 255;
const SHELL_KINDS: [&str; 6] = [
    "HOLLOW_CHARGE",
    "HIGH_EXPLOSIVE",
    "ARMOR_PIERCING",
    "ARMOR_PIERCING_HE",
    "ARMOR_PIERCING_CR",
    "SMOKE",
];

#[derive(Default)]
pub(super) struct ShellEffectCatalog(wot_resources::catalog::ShotEffectDefinitions);

impl ShellEffectCatalog {
    pub(super) fn load(resources: &ResourceBundle) -> Result<Self> {
        let has_stickers = resources.has_damage_stickers();
        if !has_stickers {
            tracing::warn!(
                ddd.bounded_context.name = "accounts",
                resource.file = "scripts/item_defs/vehicles/common/damage_stickers.xml",
                "Vehicle impact marks are unavailable. Re-extract the game resource bundle."
            );
        }
        Ok(Self(resources.shot_effects()?.unwrap_or_default()))
    }

    pub(super) fn resolve(&self, shot: Option<&Element>, shell: &Element) -> Option<ShellEffects> {
        let kind = shell.get_child_string("kind")?.trim();
        let caliber_mm = shell
            .get_child_float("effectsCaliber")
            .or_else(|| shell.get_child_float("caliber"))?;
        if !caliber_mm.is_finite() || !(0.0..=6553.5).contains(&caliber_mm) || caliber_mm == 0.0 {
            return None;
        }
        let effect = shot
            .and_then(|shot| shot.get_child_string("effects"))
            .or_else(|| shell.get_child_string("effects"))?;
        let prefab = shell.get_child_string("prefabEffects").or_else(|| {
            self.0
                .defaults
                .get(kind)
                .or_else(|| self.0.defaults.get("default"))
                .map(String::as_str)
        });
        let stickers = self
            .0
            .stickers
            .get(effect.trim())
            .copied()
            .unwrap_or_default();
        Some(ShellEffects {
            kind: u8::try_from(SHELL_KINDS.iter().position(|&name| name == kind)?).ok()?,
            damage_log_type: damage_log_type(kind, shot, shell),
            premium: Price::from_definition(shell).currency == "gold"
                || shell.get_child_boolean("improved") == Some(true),
            caliber_mm,
            legacy_index: self
                .0
                .legacy
                .get(effect.trim())
                .copied()
                .unwrap_or_default(),
            pierced_sticker: stickers.pierced,
            resisted_sticker: stickers.resisted,
            prefab_index: prefab
                .and_then(|name| self.0.prefabs.get(name.trim()).copied())
                .unwrap_or(NO_PREFAB),
        })
    }
}

fn damage_log_type(kind: &str, shot: Option<&Element>, shell: &Element) -> Option<u8> {
    Some(match kind {
        "HOLLOW_CHARGE" => 0,
        "ARMOR_PIERCING" => 1,
        "ARMOR_PIERCING_HE" => 2,
        "ARMOR_PIERCING_CR" => 3,
        "SMOKE" => 4,
        "HIGH_EXPLOSIVE"
            if shell.get_child_string("mechanics").map(str::trim) == Some("MODERN") =>
        {
            5
        }
        "HIGH_EXPLOSIVE"
            if shot
                .and_then(|shot| shot.get_child_boolean("hasStun"))
                .or_else(|| shell.get_child_boolean("hasStun"))
                == Some(true) =>
        {
            6
        }
        "HIGH_EXPLOSIVE" => 7,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_resources::pxml::Value;
    use wot_screenplay::Actor;

    #[test]
    fn resolves_damage_log_types_independently_of_projectile_types() {
        let observer = Actor::named("Observer").who_can(ShellEffectCatalog::default());
        for (kind, projectile_type, log_type) in [
            ("HOLLOW_CHARGE", 0, 0),
            ("HIGH_EXPLOSIVE", 1, 7),
            ("ARMOR_PIERCING", 2, 1),
            ("ARMOR_PIERCING_HE", 3, 2),
            ("ARMOR_PIERCING_CR", 4, 3),
            ("SMOKE", 5, 4),
        ] {
            let mut shell = Element::new();
            shell.add_children("kind", Value::String(kind.into()));
            shell.add_children("caliber", Value::Integer(100));
            shell.add_children("effects", Value::String("example".into()));
            let resolved = observer
                .asks(|effects| effects.resolve(None, &shell))
                .unwrap();
            assert_eq!(
                (resolved.kind, resolved.damage_log_type),
                (projectile_type, Some(log_type))
            );
            assert!(!resolved.premium);
        }
    }

    #[test]
    fn resolves_he_mechanics_and_uses_local_stun_override() {
        let observer = Actor::named("Observer").who_can(damage_log_type);
        let mut shell = Element::new();
        shell.add_children("hasStun", Value::Boolean(true));
        let mut shot = Element::new();
        shot.add_children("hasStun", Value::Boolean(false));
        assert_eq!(
            observer.asks(|damage_type| damage_type("HIGH_EXPLOSIVE", None, &shell)),
            Some(6)
        );
        assert_eq!(
            observer.asks(|damage_type| damage_type("HIGH_EXPLOSIVE", Some(&shot), &shell)),
            Some(7)
        );
        shell.add_children("mechanics", Value::String("MODERN".into()));
        assert_eq!(
            observer.asks(|damage_type| damage_type("HIGH_EXPLOSIVE", None, &shell)),
            Some(5)
        );
    }
}
