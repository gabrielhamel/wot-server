use crate::{ResourceBundle, pxml};
use anyhow::{Context, Result, ensure};
use glam::Vec3;

#[derive(Clone)]
pub struct PrebattleMarker {
    pub name: String,
    pub position: Vec3,
    pub teams: [bool; 2],
}

impl ResourceBundle {
    pub fn prebattle_markers(
        &self,
        geometry: &str,
        arena_type: i32,
    ) -> Result<Vec<PrebattleMarker>> {
        let path = format!("{geometry}/prebattle_markers.xml");
        if !self.has_file(&path) {
            return Ok(Vec::new());
        }
        let mask = super::definitions::visibility_mask(self, geometry, arena_type)?;
        let data = self.read_xml(&path)?;
        let mut markers = Vec::new();
        for (_, object) in data.iter_child_elements() {
            let visibility = object
                .get_child_integer("visibilityMask")
                .context("Missing prebattle marker visibility mask")?
                as u32;
            if mask & visibility == 0 {
                continue;
            }
            let properties = object
                .get_child_element("properties")
                .context("Missing prebattle marker properties")?;
            let teams = match properties.get_child_string("Teams") {
                Some("both") => [true, true],
                Some("team1") => [true, false],
                Some("team2") => [false, true],
                _ => anyhow::bail!("Unknown prebattle marker team"),
            };
            let name = properties
                .get_child_string("LocationName")
                .context("Missing prebattle marker name")?;
            let transform = object
                .get_child_value("transform")
                .and_then(pxml::Value::as_affine3)
                .context("Missing prebattle marker transform")?;
            ensure!(
                !name.is_empty() && transform.translation.is_finite(),
                "Invalid prebattle marker"
            );
            markers.push(PrebattleMarker {
                name: name.into(),
                position: transform.translation.into(),
                teams,
            });
        }
        Ok(markers)
    }
}
