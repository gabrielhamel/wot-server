use crate::{ResourceBundle, pxml::Value};
use anyhow::{Context, Result, ensure};
use glam::Vec2;
use std::collections::BTreeMap;

/// Stock rules for passing through destructible scenery, from the client's destruction catalog.
#[derive(Default)]
pub struct DestructibleShotRules {
    pub max_health: f32,
    default_loss: Vec2,
    material_losses: BTreeMap<u32, Vec2>,
}

impl DestructibleShotRules {
    /// Penetration lost, in millimetres. An unspecified surface uses the ground material.
    pub fn loss_mm(&self, material: Option<u32>, penetration: f32) -> f32 {
        let rule = material
            .and_then(|kind| self.material_losses.get(&kind))
            .unwrap_or(&self.default_loss);
        (rule.x * penetration).max(rule.y)
    }
}

impl ResourceBundle {
    pub fn destructible_shot_rules(&self) -> Result<DestructibleShotRules> {
        let root = self
            .read_xml("scripts/destructibles.xml")
            .context("Read scripts/destructibles.xml; regenerate the bundle with wot-extract")?;
        let max_health = root
            .get_child_float("maxHpForShootingThrough")
            .filter(|value| value.is_finite() && *value >= 0.0)
            .context("Invalid maxHpForShootingThrough")?;
        let section = root
            .get_child_element("projectilePiercingPowerReduction")
            .context("Missing projectilePiercingPowerReduction")?;
        let loss = |value: &Value| -> Result<Vec2> {
            let rule = value
                .as_vec2()
                .context("Expected a scenery penetration loss factor and minimum")?;
            ensure!(
                rule.is_finite() && rule.min_element() >= 0.0,
                "Invalid scenery penetration loss"
            );
            Ok(rule)
        };
        let default_loss = loss(
            section
                .get_child_value("ground")
                .context("Missing ground penetration loss")?,
        )?;
        let materials = self
            .material_kinds()?
            .context("Missing system/data/material_kinds.xml")?;
        let mut material_losses = BTreeMap::new();
        for (_, material) in materials.iter_child_elements() {
            if let Some(value) = material
                .get_child_string("effect_material")
                .and_then(|name| section.get_child_value(name.trim()))
                && let Some(kind) = material
                    .get_child_integer("id")
                    .and_then(|id| u32::try_from(id).ok())
            {
                material_losses.insert(kind, loss(value)?);
            }
        }
        Ok(DestructibleShotRules {
            max_health,
            default_loss,
            material_losses,
        })
    }
}
