use crate::ResourceBundle;
use anyhow::Result;
use glam::{Vec2, Vec3};

mod definitions;
pub use definitions::{ArenaDefinition, ArenaLayout, ArenaMode};
pub mod collision;
pub mod terrain;

impl ResourceBundle {
    pub fn has_arena_definitions(&self) -> bool {
        self.has_file("scripts/arena_defs/_list_.xml")
    }

    pub fn has_terrain(&self, geometry: &str) -> bool {
        self.read_dir(&format!("{geometry}/terrain"))
            .is_ok_and(|mut entries| entries.next().is_some())
    }

    pub fn has_scenery_collisions(&self, geometry: &str) -> bool {
        self.has_file(&format!("{geometry}/collision.bin"))
    }
}

// Terrain ray tests sample once per metre. Bound the work requested by a connector observation.
const MAX_SHOT_PROBE_METRES: f32 = 65_536.0;

/// Static terrain and scenery for a map and gameplay variant.
pub struct MapGeometry {
    ground: terrain::Terrain,
    obstacles: collision::ObstacleGeometry,
}

impl MapGeometry {
    pub fn load(resources: &ResourceBundle, geometry: &str, map_id: i32) -> Result<Self> {
        Ok(Self {
            ground: terrain::Terrain::load_elevation(resources, geometry)?,
            obstacles: collision::ObstacleGeometry::load_projectile_obstacles(
                resources, geometry, map_id,
            )?,
        })
    }

    pub fn height_at(&self, position: Vec2) -> Option<f32> {
        self.ground.height_at(position)
    }

    pub fn shot_clear(&self, origin: Vec3, target: Vec3) -> bool {
        let ray = target - origin;
        let range = ray.length();
        range > f32::EPSILON
            && range <= MAX_SHOT_PROBE_METRES
            && self
                .ground
                .shot_intersection(origin, ray / range, range)
                .is_none()
            && self
                .obstacles
                .projectile_intersection(origin, ray / range, range, |_| false)
                .is_none()
    }

    pub fn path_clear(&self, origin: Vec2, target: Vec2, max_grade: f32, half_width: f32) -> bool {
        let travel = target - origin;
        let distance = travel.length();
        if !distance.is_finite() || !max_grade.is_finite() || !half_width.is_finite() {
            return false;
        }
        if distance <= f32::EPSILON {
            return true;
        }
        let lateral = Vec2::new(travel.y, -travel.x) * (half_width / distance);
        [-lateral, Vec2::ZERO, lateral].into_iter().all(|offset| {
            let start = origin + offset;
            let Some(base) = self.height_at(start) else {
                return false;
            };
            let mut previous = base;
            for fraction in [0.25, 0.5, 0.75, 1.0] {
                let point = start + travel * fraction;
                let Some(height) = self.height_at(point) else {
                    return false;
                };
                if (height - previous).abs() / (distance * 0.25) > max_grade {
                    return false;
                }
                previous = height;
            }
            let from = Vec3::new(start.x, base + 0.8, start.y);
            let to = Vec3::new(start.x + travel.x, previous + 0.8, start.y + travel.y);
            let ray = to - from;
            let range = ray.length();
            range.is_finite()
                && self
                    .obstacles
                    .projectile_intersection(from, ray / range, range, |_| false)
                    .is_none()
        })
    }
}

#[cfg(test)]
mod tests;
