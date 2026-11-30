use std::sync::Arc;

use anyhow::Result;
use glam::{Vec2, Vec3};
use wot_resources::ResourceBundle;

use super::{obstacles, terrain};

/// Read-only geometry for a controller running with a local resource bundle.
pub struct BotMap {
    ground: terrain::Terrain,
    obstacles: obstacles::Scenery,
}

impl BotMap {
    pub fn load(resources: &ResourceBundle, geometry: &str, map_id: i32) -> Result<Self> {
        Ok(Self {
            ground: terrain::Terrain::load(resources, geometry)?,
            obstacles: obstacles::Scenery::new(Arc::new(obstacles::Obstacles::load(
                resources, geometry, map_id,
            )?)),
        })
    }

    pub fn height_at(&self, position: Vec2) -> Option<f32> {
        self.ground.height_at(position)
    }

    pub fn shot_clear(&self, origin: Vec3, target: Vec3) -> bool {
        let ray = target - origin;
        let range = ray.length();
        range.is_finite()
            && range > f32::EPSILON
            && self
                .ground
                .shot_intersection(origin, ray / range, range)
                .is_none()
            && self
                .obstacles
                .intersect(origin, ray / range, range)
                .is_none()
    }

    pub fn path_clear(&self, origin: Vec2, target: Vec2, max_grade: f32, half_width: f32) -> bool {
        let travel = target - origin;
        let distance = travel.length();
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
            range.is_finite() && self.obstacles.intersect(from, ray / range, range).is_none()
        })
    }
}
