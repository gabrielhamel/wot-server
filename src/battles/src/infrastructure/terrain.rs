use super::*;
use rapier3d::parry::shape::{HeightFieldCellStatus, HeightFieldFlags};
use rapier3d::prelude::{Array2, ColliderBuilder, ColliderSet, HeightField, SharedShape, Vector};
use std::sync::OnceLock;
use wot_resources::maps::terrain::{Terrain as TerrainGeometry, Tile};

const TRACK_HALF_WIDTH: f32 = 1.25;
const TRACK_HALF_LENGTH: f32 = 2.5;

pub(super) struct Terrain {
    ground: TerrainGeometry,
    physics_tiles: OnceLock<Vec<(Vector, SharedShape)>>,
}

impl std::ops::Deref for Terrain {
    type Target = TerrainGeometry;

    fn deref(&self) -> &Self::Target {
        &self.ground
    }
}

impl Terrain {
    pub(super) fn new(ground: TerrainGeometry) -> Self {
        Self {
            ground,
            physics_tiles: OnceLock::new(),
        }
    }

    #[tracing::instrument(name = "battles.load_terrain", skip_all, fields(
        ddd.bounded_context.name = "battles", input.geometry = geometry,
        output.terrain.tiles = tracing::field::Empty, output.terrain.surface_tiles = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ), err)]
    pub(super) fn load(resources: &ResourceBundle, geometry: &str) -> Result<Self> {
        Ok(Self::new(TerrainGeometry::load(resources, geometry)?))
    }

    #[cfg(test)]
    pub(super) fn empty() -> Self {
        Self::new(TerrainGeometry::empty())
    }

    #[cfg(test)]
    pub(super) fn flat() -> Self {
        Self::new(TerrainGeometry::flat())
    }

    #[cfg(test)]
    pub(super) fn flat_with_material(surface_kind: u8) -> Self {
        Self::new(TerrainGeometry::flat_with_material(surface_kind))
    }

    #[cfg(test)]
    pub(super) fn with_water(self, min: Vec3, max: Vec3) -> Self {
        Self::new(self.ground.with_water(min, max))
    }
    pub(super) fn insert_physics_colliders(&self, colliders: &mut ColliderSet) {
        let tiles = self.physics_tiles.get_or_init(|| {
            let mut tiles: Vec<_> = self.height_tiles().collect();
            tiles.sort_unstable_by_key(|(coordinates, _)| **coordinates);
            tiles
                .into_iter()
                .map(|(&(x, z), tile)| {
                    let center = Vector::new(f32::from(x) + 0.5, 0.0, f32::from(z) + 0.5)
                        * self.chunk_metres();
                    (
                        center,
                        SharedShape::new(heightfield(tile, self.chunk_metres())),
                    )
                })
                .collect()
        });
        for (center, shape) in tiles {
            colliders.insert(ColliderBuilder::new(shape.clone()).translation(*center));
        }
    }

    pub(super) fn vehicle_pose(&self, point: Vec2, yaw: f32) -> Option<(Vec3, Vec3)> {
        let center = self.height_at(point)?;
        Some(pose_from_samples(
            point,
            yaw,
            Vec2::new(TRACK_HALF_WIDTH, TRACK_HALF_LENGTH),
            center,
            |sample| self.height_at(sample).unwrap_or(center),
        ))
    }
}

pub(super) fn pose_from_samples(
    point: Vec2,
    yaw: f32,
    half_size: Vec2,
    center: f32,
    height: impl Fn(Vec2) -> f32,
) -> (Vec3, Vec3) {
    let forward = Vec2::new(yaw.sin(), yaw.cos()) * half_size.y;
    let right = Vec2::new(yaw.cos(), -yaw.sin()) * half_size.x;
    let front_left = height(point + forward - right);
    let front_right = height(point + forward + right);
    let rear_left = height(point - forward - right);
    let rear_right = height(point - forward + right);
    let rise_right = (front_right + rear_right - front_left - rear_left) * 0.25;
    let rise_forward = (front_left + front_right - rear_left - rear_right) * 0.25;
    let y = center
        .max(front_left + rise_right - rise_forward)
        .max(front_right - rise_right - rise_forward)
        .max(rear_left + rise_right + rise_forward)
        .max(rear_right - rise_right + rise_forward);
    (
        Vec3::new(point.x, y, point.y),
        Vec3::new(
            (rise_right / half_size.x).atan(),
            (-rise_forward / half_size.y).atan(),
            yaw,
        ),
    )
}

fn heightfield(tile: &Tile, metres: f32) -> HeightField {
    let (depth, width) = tile.sample_dimensions();
    let samples = Array2::from_fn(depth, width, |z, x| {
        tile.sample_metres(z, x).unwrap_or_default()
    });
    let mut shape = HeightField::with_flags(
        samples,
        Vector::new(metres, 1.0, metres),
        HeightFieldFlags::FIX_INTERNAL_EDGES,
    );
    for z in 0..shape.nrows() {
        for x in ((z % 2)..shape.ncols()).step_by(2) {
            shape.set_cell_status(z, x, HeightFieldCellStatus::ZIGZAG_SUBDIVISION);
        }
    }
    shape
}

#[cfg(test)]
mod tests {
    use super::*;

    fn height_at(x: f32, z: f32) -> impl FnOnce(&Terrain) -> Option<f32> {
        move |ground| ground.height_at(Vec2::new(x, z))
    }

    fn surface_at(x: f32, z: f32) -> impl FnOnce(&Terrain) -> Option<usize> {
        move |ground| ground.surface_at(Vec2::new(x, z))
    }

    #[test]
    fn a_moving_hull_crosses_a_physical_tile_seam_without_a_vertical_impulse() {
        use rapier3d::prelude::{CoefficientCombineRule, PhysicsWorld, RigidBodyBuilder};

        let mut world = PhysicsWorld::default();
        Terrain::flat().insert_physics_colliders(&mut world.colliders);
        let (body, _) = world.insert(
            RigidBodyBuilder::dynamic()
                .translation(Vector::new(-6.0, 0.5, 5.0))
                .linvel(Vector::X * 6.0),
            ColliderBuilder::cuboid(1.0, 0.5, 2.0)
                .mass(30_000.0)
                .friction(0.0)
                .friction_combine_rule(CoefficientCombineRule::Min),
        );
        let mut driver = wot_screenplay::Actor::named("Driver").who_can(world);
        let position = |world: &PhysicsWorld| world.bodies[body].translation();
        for _ in 0..120 {
            driver.attempts_to(PhysicsWorld::step);
            assert!((driver.asks(position).y - 0.5).abs() < 0.025);
        }
        assert!(driver.asks(position).x > 5.9);
    }

    #[test]
    fn physics_heightfields_match_both_diagonals_and_shared_tile_edges() {
        use rapier3d::prelude::Ray;

        let mut geometry = TerrainGeometry::empty();
        for chunk in -1..=0 {
            let millimetres = (0_i32..7)
                .flat_map(|z| {
                    (0_i32..8).map(move |x| {
                        let world_x = 3 * chunk + x - 2;
                        1000 * (world_x * z + (world_x + z).rem_euclid(3))
                    })
                })
                .collect();
            geometry = geometry.with_height_tile((chunk as i16, 0), 3.0, 8, 7, millimetres);
        }
        let mut surveyor =
            wot_screenplay::Actor::named("Terrain surveyor").who_can(Terrain::new(geometry));
        let mut colliders = ColliderSet::new();
        surveyor.attempts_to(|ground| ground.insert_physics_colliders(&mut colliders));
        for x in [-2.8, -2.2, -1.7, -0.001, 0.0, 0.001, 0.4, 1.6] {
            for z in [0.1, 0.9, 1.65, 2.35] {
                let ray = Ray::new(Vector::new(x, 100.0, z), -Vector::Y);
                let distance = colliders
                    .iter()
                    .filter_map(|(_, collider)| {
                        collider
                            .shape()
                            .cast_ray(collider.position(), &ray, 200.0, false)
                    })
                    .min_by(f32::total_cmp)
                    .unwrap();
                let expected = surveyor.asks(height_at(x, z)).unwrap();
                assert!(
                    (100.0 - distance - expected).abs() < 0.0001,
                    "({x}, {z}): {distance}, {expected}"
                );
            }
        }
    }

    #[test]
    fn surface_tiles_use_the_ground_nibble_in_signed_chunks() {
        use flate2::{Compression, write::ZlibEncoder};
        use std::io::Write;

        let mut tile = Vec::new();
        for word in [u32::from_le_bytes(*b"mat\0"), 1, 1, 4, 2, 2, 0, 0] {
            tile.extend(word.to_le_bytes());
        }
        tile.extend(b"dds\0");
        for word in [0x7a697000_u32, 0, 4] {
            tile.extend(word.to_le_bytes());
        }
        let mut compressed = ZlibEncoder::new(tile, Compression::default());
        compressed.write_all(&[0x1b, 0x11, 0x23, 0x3a]).unwrap();
        let tile = compressed.finish().unwrap();
        let surveyor = wot_screenplay::Actor::named("Terrain surveyor").who_can(Terrain::new(
            TerrainGeometry::empty()
                .with_surface_tile((-1, 0), tile.as_slice())
                .unwrap(),
        ));
        assert_eq!(surveyor.asks(surface_at(-90., 10.)), Some(0));
        assert_eq!(surveyor.asks(surface_at(-90., 90.)), Some(1));
        assert_eq!(surveyor.asks(surface_at(-10., 90.)), Some(2));
        assert!(
            TerrainGeometry::empty()
                .with_surface_tile((-1, 0), &tile[..40])
                .is_err()
        );
        assert_eq!(surveyor.asks(surface_at(0.0, 75.0)), None);
    }

    #[test]
    fn terrain_interpolates_slopes_and_uses_signed_tile_coordinates() {
        let millimetres = (0..7)
            .flat_map(|z| (0..7).map(move |x| 20_000 + 2_000 * x + 4_000 * z))
            .collect();
        let surveyor = wot_screenplay::Actor::named("Terrain surveyor").who_can(Terrain::new(
            TerrainGeometry::empty().with_height_tile((-1, 0), 100.0, 7, 7, millimetres),
        ));
        assert_eq!(surveyor.asks(height_at(-100.0, 0.0)), Some(32.0));
        assert_eq!(surveyor.asks(height_at(-25.0, 50.0)), Some(39.0));
        assert_eq!(surveyor.asks(height_at(0.0, 50.0)), None);
        let (position, direction) = surveyor
            .asks(|ground| ground.vehicle_pose(Vec2::new(-25.0, 50.0), 0.0))
            .unwrap();
        assert!((position.y - 39.0).abs() < 0.001);
        assert!(direction.x > 0.0 && direction.y < 0.0);

        let origin = position + 5.25 * Vec3::Y;
        assert_eq!(
            surveyor.asks(|ground| ground.shot_intersection(origin, -Vec3::Y, 4.0)),
            None
        );
        assert_eq!(
            surveyor.asks(|ground| ground.shot_intersection(origin, Vec3::Y, 10.0)),
            None
        );
        assert_eq!(
            surveyor.asks(|ground| ground.shot_intersection(origin, -Vec3::Y, 10.0)),
            Some(5.25)
        );
    }
}
