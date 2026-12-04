use crate::{ResourceBundle, pxml};
use anyhow::{Context, Result};
use byteorder::{LE, ReadBytesExt};
use glam::{Affine3A, Vec3};
use std::collections::HashMap;
use std::io::{BufReader, Read};

mod paths;
pub use paths::{FragmentHit, ShotPath, VehiclePath};
use paths::{RayHits, RayKind};
mod foliage;
pub use foliage::{Foliage, Plant, foliage_cell};
mod trees;
pub use trees::{TREE_PART, Tree};

#[derive(Default)]
pub struct ObstacleGeometry {
    meshes: Vec<Mesh>,
    instances: Vec<Instance>,
    index: Option<Box<CollisionIndex>>,
    trees: trees::Trees,
    foliage: foliage::Foliage,
}

#[derive(Clone, Copy)]
pub struct ObstacleHit {
    pub distance: f32,
    pub material: u32,
    pub impact_material: u32,
    pub fragment: Option<Fragment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fragment {
    pub object: Object,
    pub part: u32,
    pub health: u32,
    pub cascade: u32,
}

impl Fragment {
    pub fn same_part(self, other: Self) -> bool {
        self.object == other.object && self.part == other.part
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Object {
    Placement(u32),
    Native(u32),
}

pub const FIRST_MODULE: u32 = 73;
pub const VEHICLES_PASS: u32 = 1;
pub const SHELLS_PASS: u32 = 2;
pub const RETAIN_VEHICLE_WALL: u32 = 4;
pub const DESTROYED_PROJECTILE_COLLISION: u32 = 8;
const CASCADE_MASK: u32 = (1 << 13) - 1;

pub struct Mesh {
    pub has_fragments: bool,
    pub bounds: Bounds,
    pub triangles: Vec<Triangle>,
}

pub struct Triangle {
    pub vertices: [Vec3; 3],
    pub material: u32,
    pub impact_material: u32,
    pub pass_flags: u32,
    pub fragment: Option<(u32, u32, u32)>,
}

pub struct Instance {
    pub id: u32,
    pub native: Option<u32>,
    pub health_scale: f32,
    pub shells_pass: bool,
    pub world_to_model: Affine3A,
    pub bounds: Bounds,
    pub mesh: usize,
}

struct CollisionIndex {
    bounds: Bounds,
    children: Option<[Box<Self>; 2]>,
    count: usize,
}

#[derive(Clone, Copy)]
pub struct Bounds {
    pub min: Vec3,
    pub max: Vec3,
}

impl ObstacleGeometry {
    pub fn load(resources: &ResourceBundle, geometry: &str, arena_type: i32) -> Result<Self> {
        Self::read(resources, geometry, arena_type, true)
    }

    pub(super) fn load_navigation_obstacles(
        resources: &ResourceBundle,
        geometry: &str,
        arena_type: i32,
    ) -> Result<Self> {
        Self::read(resources, geometry, arena_type, false)
    }

    fn read(
        resources: &ResourceBundle,
        geometry: &str,
        arena_type: i32,
        include_foliage: bool,
    ) -> Result<Self> {
        let path = format!("{geometry}/collision.bin");
        if !resources.has_file(&path) {
            tracing::Span::current().record("output.obstacles.instances", 0);
            return Ok(Self::default());
        }
        let mask = visibility_mask(resources, geometry, arena_type)?;
        let (header, input) = record_input(resources, &path)?;
        let stride = match &header {
            b"WCP1" => 56,
            b"WCP2" => 60,
            _ => anyhow::bail!("Invalid placement format in {path}"),
        };
        let placements = read_records(&path, input, stride, 200_000)?;
        let mut meshes = Vec::new();
        let mut ids = HashMap::new();
        let mut instances = Vec::new();
        let mut triangle_count = 0;
        for mut placement in placements.chunks_exact(stride) {
            let id = placement.read_u32::<LE>()?;
            if placement.read_u32::<LE>()? & mask == 0 {
                continue;
            }
            let native = if stride == 60 {
                let number = placement.read_u32::<LE>()?;
                anyhow::ensure!(
                    number == u32::MAX || number & 0xffff < 1024,
                    "Invalid destructible index"
                );
                (number != u32::MAX).then_some(number)
            } else {
                None
            };
            let mut transform = [0.0; 12];
            placement.read_f32_into::<LE>(&mut transform)?;
            let transform = Affine3A::from_cols_array(&transform);
            let determinant = transform.matrix3.determinant();
            if !transform.is_finite() || !determinant.is_finite() || determinant.abs() < 1e-8 {
                continue;
            }
            let mesh = match ids.get(&id) {
                Some(&mesh) => mesh,
                None => {
                    let mesh = Mesh::load(resources, id)?;
                    triangle_count += mesh.triangles.len();
                    anyhow::ensure!(
                        triangle_count <= 4_000_000,
                        "Map collision exceeds triangle limit"
                    );
                    let index = meshes.len();
                    meshes.push(mesh);
                    ids.insert(id, index);
                    index
                }
            };
            let world_to_model = transform.inverse();
            let bounds = meshes[mesh].bounds.transform(transform);
            if world_to_model.is_finite() && bounds.min.is_finite() && bounds.max.is_finite() {
                instances.push(Instance {
                    id: u32::try_from(instances.len())?,
                    native,
                    health_scale: if native.is_some() {
                        transform.matrix3.x_axis.length_squared()
                    } else {
                        1.0
                    },
                    shells_pass: false,
                    world_to_model,
                    bounds,
                    mesh,
                });
            }
        }
        let trees = trees::Trees::load(resources, geometry, &mut meshes, &mut instances)?;
        let foliage = if include_foliage {
            foliage::Foliage::load(resources, geometry)?
        } else {
            Default::default()
        };
        let index =
            (!instances.is_empty()).then(|| Box::new(CollisionIndex::build(&mut instances)));
        tracing::Span::current().record("output.obstacles.instances", instances.len());
        Ok(Self {
            meshes,
            instances,
            index,
            trees,
            foliage,
        })
    }

    fn intersections<H: RayHits>(
        &self,
        origin: Vec3,
        direction: Vec3,
        range: f32,
        kind: RayKind,
        destroyed: &impl Fn(Fragment) -> bool,
        mut hits: H,
    ) -> H {
        if let Some(index) = &self.index {
            index.intersect(
                &self.instances,
                (&self.meshes, destroyed, kind),
                origin,
                direction,
                range,
                &mut hits,
            );
        }
        hits
    }
}

impl Mesh {
    fn load(resources: &ResourceBundle, id: u32) -> Result<Self> {
        let path = format!("collision-models/{id:08x}.mesh");
        let (header, input) = record_input(resources, &path)?;
        let stride = match &header {
            b"WCM1" => 40,
            b"WCM2" => 48,
            b"WCM3" => 52,
            b"WCM4" | b"WCM5" => 56,
            b"WCM6" => 60,
            _ => anyhow::bail!("Invalid mesh format in {path}"),
        };
        let data = read_records(&path, input, stride, 1_000_000)?;
        let mut triangles = Vec::new();
        let mut bounds = Bounds::empty();
        for mut record in data.chunks_exact(stride) {
            let material = record.read_u32::<LE>()?;
            let impact_material = if stride == 60 {
                record.read_u32::<LE>()?
            } else {
                material
            };
            let pass_flags = if stride >= 56 {
                record.read_u32::<LE>()?
            } else {
                0
            };
            let known_flags = VEHICLES_PASS
                | SHELLS_PASS
                | match &header {
                    b"WCM6" => RETAIN_VEHICLE_WALL | DESTROYED_PROJECTILE_COLLISION,
                    b"WCM5" => RETAIN_VEHICLE_WALL,
                    _ => 0,
                };
            anyhow::ensure!(
                pass_flags & !known_flags == 0,
                "Invalid collision flags in {path}"
            );
            let fragment = if stride >= 48 {
                let id = record.read_u32::<LE>()?;
                let health = record.read_u32::<LE>()?;
                anyhow::ensure!((id == 0) == (health == 0), "Invalid mesh destructible");
                let cascade = if stride >= 52 {
                    record.read_u32::<LE>()?
                } else {
                    0
                };
                if stride >= 52 {
                    anyhow::ensure!(
                        (matches!(id, 0..=2) || (FIRST_MODULE..FIRST_MODULE + 13).contains(&id))
                            && cascade & !CASCADE_MASK == 0
                            && (id >= FIRST_MODULE || cascade == 0),
                        "Invalid scenery cascade"
                    );
                }
                (id != 0).then_some((id, health, cascade))
            } else {
                None
            };
            anyhow::ensure!(
                pass_flags & DESTROYED_PROJECTILE_COLLISION == 0
                    || fragment.is_some() && pass_flags & VEHICLES_PASS != 0,
                "Invalid damaged collision face in {path}"
            );
            let mut coordinates = [0.0; 9];
            record.read_f32_into::<LE>(&mut coordinates)?;
            let (vertices, _) = coordinates.as_chunks::<3>();
            let [a, b, c] = vertices else {
                anyhow::bail!("Invalid collision triangle")
            };
            let vertices = [*a, *b, *c].map(Vec3::from_array);
            anyhow::ensure!(
                vertices.iter().all(|point| point.is_finite()),
                "Invalid collision point"
            );
            for point in vertices {
                bounds.min = bounds.min.min(point);
                bounds.max = bounds.max.max(point);
            }
            triangles.push(Triangle {
                vertices,
                material,
                impact_material,
                pass_flags,
                fragment,
            });
        }
        anyhow::ensure!(!triangles.is_empty(), "Missing collision triangles");
        Ok(Self {
            bounds,
            has_fragments: triangles.iter().any(|triangle| triangle.fragment.is_some()),
            triangles,
        })
    }
}

impl CollisionIndex {
    fn visit(&self, instances: &[Instance], query: Bounds, visitor: &mut impl FnMut(&Instance)) {
        self.visit_indexed(instances, query, 0, &mut |_, instance| visitor(instance));
    }

    fn visit_indexed(
        &self,
        instances: &[Instance],
        query: Bounds,
        offset: usize,
        visitor: &mut impl FnMut(usize, &Instance),
    ) {
        if !self.bounds.overlaps(query) {
            return;
        }
        if let Some([left, right]) = &self.children {
            let (left_instances, right_instances) = instances.split_at(left.count);
            left.visit_indexed(left_instances, query, offset, visitor);
            right.visit_indexed(right_instances, query, offset + left.count, visitor);
        } else {
            for (i, instance) in instances.iter().enumerate() {
                if instance.bounds.overlaps(query) {
                    visitor(offset + i, instance);
                }
            }
        }
    }

    fn build(instances: &mut [Instance]) -> Self {
        let bounds = instances
            .iter()
            .fold(Bounds::empty(), |bounds, item| bounds.union(item.bounds));
        let count = instances.len();
        let children = (count > 8).then(|| {
            let extent = bounds.max - bounds.min;
            let axis = if extent.x >= extent.y && extent.x >= extent.z {
                0
            } else if extent.y >= extent.z {
                1
            } else {
                2
            };
            let middle = count / 2;
            instances.select_nth_unstable_by(middle, |a, b| {
                let center = |bounds: Bounds| (bounds.min * 0.5 + bounds.max * 0.5)[axis];
                center(a.bounds).total_cmp(&center(b.bounds))
            });
            let (left, right) = instances.split_at_mut(middle);
            [Box::new(Self::build(left)), Box::new(Self::build(right))]
        });
        Self {
            bounds,
            count,
            children,
        }
    }

    fn intersect(
        &self,
        instances: &[Instance],
        geometry: (&[Mesh], &impl Fn(Fragment) -> bool, RayKind),
        origin: Vec3,
        direction: Vec3,
        range: f32,
        hits: &mut impl RayHits,
    ) {
        let limit = hits.limit(range);
        if limit <= 0.0 || !self.bounds.intersects(origin, direction, limit) {
            return;
        }
        if let Some([left, right]) = &self.children {
            let (left_instances, right_instances) = instances.split_at(left.count);
            left.intersect(left_instances, geometry, origin, direction, range, hits);
            right.intersect(right_instances, geometry, origin, direction, range, hits);
            return;
        }

        for instance in instances {
            let limit = hits.limit(range);
            if (geometry.2 == RayKind::Projectile && instance.shells_pass)
                || !instance.bounds.intersects(origin, direction, limit)
            {
                continue;
            }
            let local_origin = instance.world_to_model.transform_point3(origin);
            let local_direction = instance.world_to_model.transform_vector3(direction);
            let (meshes, destroyed, kind) = geometry;
            for triangle in &meshes[instance.mesh].triangles {
                let pass_mask = kind.pass_mask();
                if triangle.pass_flags & pass_mask == pass_mask {
                    continue;
                }
                let Some(distance) = triangle
                    .intersect(local_origin, local_direction)
                    .filter(|&distance| hits.accepts_distance(distance, range, kind))
                else {
                    continue;
                };
                let mut fragment = triangle.fragment(instance);
                if triangle.pass_flags & DESTROYED_PROJECTILE_COLLISION != 0 {
                    if kind != RayKind::Projectile || !fragment.is_some_and(destroyed) {
                        continue;
                    }
                    fragment = None;
                } else if kind == RayKind::Vehicle && triangle.pass_flags & RETAIN_VEHICLE_WALL != 0
                {
                    fragment = None;
                } else if fragment
                    .is_some_and(|part| kind != RayKind::Vehicle && part.part == TREE_PART)
                    || fragment.is_some_and(destroyed)
                {
                    continue;
                }
                hits.record(ObstacleHit {
                    distance,
                    fragment,
                    material: triangle.material,
                    impact_material: triangle.impact_material,
                });
                if hits.limit(range) <= 0.0 {
                    return;
                }
            }
        }
    }
}

impl Triangle {
    pub fn fragment(&self, instance: &Instance) -> Option<Fragment> {
        self.fragment.map(|part| instance.fragment(part))
    }
}

impl Instance {
    pub fn fragment(&self, (part, health, cascade): (u32, u32, u32)) -> Fragment {
        Fragment {
            object: self
                .native
                .map_or(Object::Placement(self.id), Object::Native),
            part,
            health: ((health as f32 * self.health_scale - 0.001).ceil() as u32).max(1),
            cascade,
        }
    }
}

impl Triangle {
    pub fn intersect(&self, origin: Vec3, direction: Vec3) -> Option<f32> {
        let [a, b, c] = self.vertices;
        let ab = b - a;
        let ac = c - a;
        let cross = direction.cross(ac);
        let determinant = ab.dot(cross);
        if determinant.abs() < 1e-8 {
            return None;
        }
        let offset = origin - a;
        let u = offset.dot(cross) / determinant;
        let cross = offset.cross(ab);
        let v = direction.dot(cross) / determinant;
        let distance = ac.dot(cross) / determinant;
        (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && distance > 1e-4).then_some(distance)
    }
}

impl Bounds {
    fn overlaps(self, other: Self) -> bool {
        self.min.cmple(other.max).all() && other.min.cmple(self.max).all()
    }
    pub fn empty() -> Self {
        Self {
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
        }
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    pub fn transform(self, transform: Affine3A) -> Self {
        let center = transform.transform_point3(self.min + (self.max - self.min) * 0.5);
        let half = (self.max - self.min) * 0.5;
        let axes = transform.matrix3;
        let half = Vec3::from(
            axes.x_axis.abs() * half.x + axes.y_axis.abs() * half.y + axes.z_axis.abs() * half.z,
        );
        Self {
            min: center - half,
            max: center + half,
        }
    }

    pub fn intersects(self, origin: Vec3, direction: Vec3, range: f32) -> bool {
        let mut lo = 0.0f32;
        let mut hi = range;
        for axis in 0..3 {
            let start = origin[axis];
            let direction = direction[axis];
            let low = self.min[axis];
            let high = self.max[axis];
            if direction == 0.0 {
                if !(low..=high).contains(&start) {
                    return false;
                }
                continue;
            }
            let a = (low - start) / direction;
            let b = (high - start) / direction;
            lo = lo.max(a.min(b));
            hi = hi.min(a.max(b));
            if lo > hi {
                return false;
            }
        }
        true
    }
}

fn record_input(resources: &ResourceBundle, path: &str) -> Result<([u8; 4], impl Read)> {
    let mut input = BufReader::new(resources.read(path)?);
    let mut header = [0; 4];
    input.read_exact(&mut header)?;
    Ok((header, input))
}

fn read_records(path: &str, input: impl Read, stride: usize, limit: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    input
        .take((stride * limit + 1) as u64)
        .read_to_end(&mut data)?;
    anyhow::ensure!(
        data.len() <= stride * limit && data.len().is_multiple_of(stride),
        "Invalid collision records in {path}"
    );
    Ok(data)
}

fn visibility_mask(resources: &ResourceBundle, geometry: &str, arena_type: i32) -> Result<u32> {
    let gameplay = (arena_type >> 16) as u32;
    let tag = match gameplay {
        0 => "ctf",
        1 => "domination",
        2 => "assault",
        6 => "assault2",
        _ => anyhow::bail!("Unknown Training Room gameplay {gameplay}"),
    };
    let settings = pxml::from_reader(BufReader::new(
        resources.read(format!("{geometry}/space.settings"))?,
    ))?;
    let bit = if let Some(flags) = settings.get_child_element("spaceVisibilityFlags") {
        flags
            .iter_children("type")
            .filter_map(pxml::Value::as_element)
            .find(|flag| flag.get_child_string("tag") == Some(tag))
            .and_then(|flag| flag.get_child_integer("bitIndex"))
            .and_then(|bit| u32::try_from(bit).ok())
            .context("Missing gameplay collision visibility bit")?
    } else {
        gameplay
    };
    anyhow::ensure!(bit < 20, "Invalid gameplay collision visibility bit");
    Ok(1 << bit)
}

impl ObstacleGeometry {
    pub fn bounds(&self) -> Option<Bounds> {
        self.index.as_ref().map(|index| index.bounds)
    }

    pub fn meshes(&self) -> &[Mesh] {
        &self.meshes
    }
    pub fn instances(&self) -> &[Instance] {
        &self.instances
    }
    pub fn tree(&self, native: u32) -> Option<&Tree> {
        self.trees.0.get(&native)
    }
    pub fn foliage(&self) -> &Foliage {
        &self.foliage
    }
    pub fn visit(&self, bounds: Bounds, mut visitor: impl FnMut(&Instance)) {
        if let Some(index) = &self.index {
            index.visit(&self.instances, bounds, &mut visitor);
        }
    }
    pub fn visit_indexed(&self, bounds: Bounds, mut visitor: impl FnMut(usize, &Instance)) {
        if let Some(index) = &self.index {
            index.visit_indexed(&self.instances, bounds, 0, &mut visitor);
        }
    }
    pub fn projectile_intersection(
        &self,
        origin: Vec3,
        direction: Vec3,
        range: f32,
        destroyed: impl Fn(Fragment) -> bool,
    ) -> Option<ObstacleHit> {
        self.intersections(
            origin,
            direction,
            range,
            RayKind::Projectile,
            &destroyed,
            None,
        )
    }
    pub fn blocks_sight(
        &self,
        origin: Vec3,
        direction: Vec3,
        range: f32,
        destroyed: impl Fn(Fragment) -> bool,
    ) -> bool {
        self.intersections(origin, direction, range, RayKind::Sight, &destroyed, None)
            .is_some()
    }
}

#[cfg(feature = "map-test-support")]
impl ObstacleGeometry {
    pub fn with_meshes(meshes: Vec<Mesh>, mut instances: Vec<Instance>) -> Self {
        assert!(
            instances
                .iter()
                .all(|instance| instance.mesh < meshes.len())
        );
        let index =
            (!instances.is_empty()).then(|| Box::new(CollisionIndex::build(&mut instances)));
        Self {
            meshes,
            instances,
            index,
            ..Default::default()
        }
    }

    pub fn with_foliage(foliage: Foliage) -> Self {
        Self {
            foliage,
            ..Default::default()
        }
    }

    pub fn meshes_mut(&mut self) -> &mut [Mesh] {
        &mut self.meshes
    }
}
