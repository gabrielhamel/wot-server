use crate::ResourceBundle;
use anyhow::Result;
use glam::{Vec2, Vec3, Vec3Swizzles};

mod definitions;
mod prebattle;
pub use definitions::{ArenaDefinition, ArenaLayout, ArenaMode, StandardBattleFormat};
pub use prebattle::PrebattleMarker;
pub mod collision;
pub use collision::{FragmentHit, ShotPath, VehiclePath};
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
    #[cfg(feature = "map-test-support")]
    pub fn flat_with_obstacles(obstacles: collision::ObstacleGeometry) -> Self {
        Self {
            ground: terrain::Terrain::flat(),
            obstacles,
        }
    }

    pub fn load(resources: &ResourceBundle, geometry: &str, map_id: i32) -> Result<Self> {
        Ok(Self {
            ground: terrain::Terrain::load_elevation(resources, geometry)?,
            obstacles: collision::ObstacleGeometry::load_navigation_obstacles(
                resources, geometry, map_id,
            )?,
        })
    }

    pub fn height_at(&self, position: Vec2) -> Option<f32> {
        self.ground.height_at(position)
    }

    pub fn shot_clear(&self, origin: Vec3, target: Vec3) -> bool {
        matches!(self.shot_path(origin, target, |_| false), ShotPath::Clear)
    }

    /// Intersect one segment, including its endpoint. Solid or unknown terrain takes precedence
    /// over any destructible in front of it. Returned fragments are ordered by first contact.
    pub fn shot_path(
        &self,
        origin: Vec3,
        target: Vec3,
        destroyed: impl Fn(collision::Fragment) -> bool,
    ) -> ShotPath {
        let ray = target - origin;
        let range = ray.length();
        if !(f32::EPSILON..=MAX_SHOT_PROBE_METRES).contains(&range) {
            return ShotPath::Blocked;
        }
        let direction = ray / range;
        for step in 0..=range.ceil() as u32 {
            let point = origin + direction * (step as f32).min(range);
            if self
                .height_at(point.xz())
                .is_none_or(|ground| point.y <= ground)
            {
                return ShotPath::Blocked;
            }
        }
        self.obstacles
            .shot_path(origin, direction, range, &destroyed)
    }

    pub fn path_clear(&self, origin: Vec2, target: Vec2, max_grade: f32, half_width: f32) -> bool {
        matches!(
            self.vehicle_path(origin, target, max_grade, half_width, |_| false),
            VehiclePath::Clear
        )
    }

    /// Samples both tracks and the center along the terrain. A breakable result identifies
    /// the first intact fragment by horizontal distance from the start of the footprint.
    pub fn vehicle_path(
        &self,
        origin: Vec2,
        target: Vec2,
        max_grade: f32,
        half_width: f32,
        destroyed: impl Fn(collision::Fragment) -> bool,
    ) -> VehiclePath {
        let travel = target - origin;
        let distance = travel.length();
        if !(0.0..=MAX_SHOT_PROBE_METRES).contains(&distance)
            || !max_grade.is_finite()
            || max_grade < 0.0
            || !half_width.is_finite()
            || half_width < 0.0
        {
            return VehiclePath::Blocked;
        }
        if distance <= f32::EPSILON {
            return if self.height_at(origin).is_some() {
                VehiclePath::Clear
            } else {
                VehiclePath::Blocked
            };
        }
        let lateral = Vec2::new(travel.y, -travel.x) * (half_width / distance);
        let mut path = VehiclePath::Clear;
        for offset in [-lateral, Vec2::ZERO, lateral] {
            let start = origin + offset;
            let Some(base) = self.height_at(start) else {
                return VehiclePath::Blocked;
            };
            let mut from = Vec3::new(start.x, base + 0.8, start.y);
            let step_metres = distance * 0.25;
            for step in 1..=4 {
                let point = start + travel * (step as f32 * 0.25);
                let Some(height) = self.height_at(point) else {
                    return VehiclePath::Blocked;
                };
                let to = Vec3::new(point.x, height + 0.8, point.y);
                let ray = to - from;
                let range = ray.length();
                if !range.is_finite() || range <= 0.0 || ray.y.abs() > max_grade * step_metres {
                    return VehiclePath::Blocked;
                }
                match self
                    .obstacles
                    .vehicle_path(from, ray / range, range, &destroyed)
                {
                    VehiclePath::Clear => {}
                    VehiclePath::Blocked => return VehiclePath::Blocked,
                    VehiclePath::Breakable(mut hit) => {
                        hit.distance = step_metres * ((step - 1) as f32 + hit.distance / range);
                        path.add_fragment(hit);
                    }
                }
                from = to;
            }
        }
        path
    }
}

#[cfg(test)]
mod tests;
