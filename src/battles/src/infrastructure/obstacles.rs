use super::scenery::BreakageCause;
use super::*;
use glam::Affine3A;
pub(super) use wot_resources::maps::collision::Fragment;
use wot_resources::maps::collision::{
    Bounds, Mesh, Object, ObstacleGeometry, RETAIN_VEHICLE_WALL, VEHICLES_PASS,
};
pub(super) use wot_resources::maps::collision::{FIRST_MODULE, ObstacleHit, TREE_PART};
#[cfg(test)]
use wot_resources::maps::collision::{Instance, SHELLS_PASS, Triangle};

mod blast;
mod foliage;
mod physics;
mod trees;
pub(super) use physics::SceneryColliders;

#[derive(Default)]
pub(super) struct Obstacles {
    geometry: ObstacleGeometry,
    native_instances: HashMap<u32, Option<usize>>,
    physics: std::sync::OnceLock<Result<Arc<physics::PhysicsGeometry>, String>>,
}
impl Obstacles {
    fn new(geometry: ObstacleGeometry) -> Self {
        let mut native_instances = HashMap::new();
        for (index, instance) in geometry.instances().iter().enumerate() {
            if let Some(native) = instance.native {
                native_instances
                    .entry(native)
                    .and_modify(|previous| *previous = None)
                    .or_insert(Some(index));
            }
        }
        Self {
            geometry,
            native_instances,
            physics: Default::default(),
        }
    }
    #[tracing::instrument(name = "battles.load_obstacles", skip_all, fields(
        ddd.bounded_context.name = "battles", input.geometry = geometry,
        input.arena_type_id = map_id, output.obstacles.instances = tracing::field::Empty,
        output.obstacles.trees = tracing::field::Empty,
        output.obstacles.trees.skipped_unverified = tracing::field::Empty,
        output.obstacles.foliage = tracing::field::Empty,
        output.obstacles.foliage.available = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    ), err)]
    pub(super) fn load(resources: &ResourceBundle, geometry: &str, map_id: i32) -> Result<Self> {
        Ok(Self::new(ObstacleGeometry::load(
            resources, geometry, map_id,
        )?))
    }
}
impl std::ops::Deref for Obstacles {
    type Target = ObstacleGeometry;
    fn deref(&self) -> &Self::Target {
        &self.geometry
    }
}
#[derive(Clone, Copy)]
pub(super) struct Breakage {
    pub native: Option<u32>,
    pub part: u32,
    pub cause: BreakageCause,
    shot_material: Option<u8>,
}

impl Breakage {
    pub(super) fn explosion_reference(self) -> Option<u32> {
        let native = self.native?;
        let index = u8::try_from(native as u16).ok()?;
        let material = self.shot_material?;
        Some((native & 0xffff_0000) | (u32::from(index) << 8) | u32::from(material))
    }
}

pub(super) const FRAGILE_PART: u32 = 1;
pub(super) const COLUMN_PART: u32 = 2;
type PartKey = (Object, u32);

#[derive(Default)]
struct Damage {
    parts: HashMap<PartKey, u32>,
}

impl Damage {
    fn destroyed(&self, fragment: Fragment) -> bool {
        self.parts.get(&(fragment.object, fragment.part)) == Some(&0)
    }

    fn set(&mut self, key: PartKey, health: u32) -> bool {
        self.parts.insert(key, health) != Some(health)
    }
}

#[derive(Default)]
pub(super) struct Scenery {
    geometry: Arc<Obstacles>,
    damage: Damage,
    fallen_crowns: HashMap<u32, glam::Quat>,
    broken_count: usize,
}

impl Scenery {
    pub fn new(geometry: Arc<Obstacles>) -> Self {
        Self {
            geometry,
            damage: Damage::default(),
            fallen_crowns: HashMap::new(),
            broken_count: 0,
        }
    }

    pub fn intersect(&self, origin: Vec3, direction: Vec3, range: f32) -> Option<ObstacleHit> {
        self.geometry
            .projectile_intersection(origin, direction, range, |fragment| {
                self.damage.destroyed(fragment)
            })
    }

    pub fn blocks_sight(&self, origin: Vec3, direction: Vec3, range: f32) -> bool {
        self.geometry
            .blocks_sight(origin, direction, range, |fragment| {
                self.damage.destroyed(fragment)
            })
    }

    pub fn chunks(&self) -> impl Iterator<Item = u16> + '_ {
        self.geometry.instances().iter().filter_map(|instance| {
            instance
                .native
                .filter(|_| self.geometry.meshes()[instance.mesh].has_fragments)
                .map(|number| (number >> 16) as u16)
        })
    }

    pub(super) fn fragment_point(&self, native: u32, part: u32) -> Option<Vec3> {
        let index = (*self.geometry.native_instances.get(&native)?)?;
        let instance = self.geometry.instances().get(index)?;
        let mesh = self.geometry.meshes().get(instance.mesh)?;
        let face = mesh
            .triangles
            .iter()
            .find(|triangle| triangle.fragment.is_some_and(|(id, _, _)| id == part))?;
        let [a, b, c] = face.vertices;
        let point = instance
            .world_to_model
            .inverse()
            .transform_point3((a + b + c) / 3.0);
        point.is_finite().then_some(point)
    }

    pub fn remaining_health(&self, fragment: Fragment) -> u32 {
        self.damage
            .parts
            .get(&(fragment.object, fragment.part))
            .copied()
            .unwrap_or(fragment.health)
    }

    pub(super) fn damage_by_shell(
        &mut self,
        fragment: Fragment,
        amount: u32,
        material: u32,
        yaw: f32,
    ) -> Vec<Breakage> {
        let mut broken = self.damage(fragment, amount, BreakageCause::Shot { yaw });
        if let Some(first) = broken.first_mut() {
            first.shot_material = u8::try_from(material).ok();
        }
        broken
    }

    pub fn damage(
        &mut self,
        fragment: Fragment,
        amount: u32,
        cause: BreakageCause,
    ) -> Vec<Breakage> {
        if amount == 0 {
            return Vec::new();
        }
        let health = self.remaining_health(fragment);
        if health == 0 {
            return Vec::new();
        }
        let remaining = health.saturating_sub(amount);
        self.damage.set((fragment.object, fragment.part), remaining);
        if remaining > 0 {
            return Vec::new();
        }

        let native = match fragment.object {
            Object::Placement(_) => None,
            Object::Native(number) => Some(number),
        };
        let mut broken = vec![Breakage {
            native,
            part: fragment.part,
            cause,
            shot_material: None,
        }];
        let mut cascade = fragment.cascade;
        while cascade != 0 {
            let offset = cascade.trailing_zeros();
            cascade &= cascade - 1;
            let part = FIRST_MODULE + offset;
            if self.damage.set((fragment.object, part), 0) {
                broken.push(Breakage {
                    native,
                    part,
                    cause,
                    shot_material: u8::try_from(part).ok(),
                });
            }
        }
        self.broken_count += broken.len();
        broken
    }

    #[cfg(test)]
    pub fn support_height(&self, point: Vec2, low: f32, high: f32) -> Option<f32> {
        if low >= high {
            return None;
        }
        let query = Bounds {
            min: Vec3::new(point.x, low, point.y),
            max: Vec3::new(point.x, high, point.y),
        };
        let origin = query.max + Vec3::Y * 0.001;
        let mut closest = high - low + 0.001;
        let mut found = false;
        self.geometry.visit(query, |instance| {
            let local_origin = instance.world_to_model.transform_point3(origin);
            let local_direction = instance.world_to_model.transform_vector3(-Vec3::Y);
            let normal_transform = instance.world_to_model.matrix3.transpose();
            for triangle in &self.geometry.meshes()[instance.mesh].triangles {
                if triangle.pass_flags & VEHICLES_PASS != 0 || triangle.fragment.is_some() {
                    continue;
                }
                let [a, b, c] = triangle.vertices;
                let normal = (normal_transform * (b - a).cross(c - a)).normalize_or_zero();
                if normal.y >= 0.65
                    && let Some(distance) = triangle.intersect(local_origin, local_direction)
                    && distance < closest
                {
                    closest = distance;
                    found = true;
                }
            }
        });
        found.then_some(origin.y - closest)
    }
}

#[cfg(test)]
pub(super) type TestTriangle = ([Vec3; 3], Option<(u32, u32)>);

#[cfg(test)]
pub(super) fn test_wall_faces(
    [left, right]: [f32; 2],
    [near, far]: [f32; 2],
    height: f32,
    fragment: Option<(u32, u32)>,
) -> Vec<TestTriangle> {
    let corners = |z| {
        [
            Vec3::new(left, 0.0, z),
            Vec3::new(left, height, z),
            Vec3::new(right, height, z),
            Vec3::new(right, 0.0, z),
        ]
    };
    let [a, b, c, d] = corners(near);
    let [e, f, g, h] = corners(far);
    let mut faces = vec![[a, b, c], [c, d, a]];
    if far > near {
        faces.extend([[c, b, f], [c, f, g], [h, g, f], [h, f, e]]);
    }
    faces
        .into_iter()
        .map(|vertices| (vertices, fragment))
        .collect()
}

#[cfg(test)]
impl Scenery {
    pub(super) fn test_mesh(triangles: Vec<TestTriangle>) -> Self {
        Self::test_numbered_mesh(None, triangles)
    }

    pub(super) fn test_damaged_mesh(
        mut intact: Vec<TestTriangle>,
        damaged: Vec<TestTriangle>,
    ) -> Self {
        let first_damaged_face = intact.len();
        intact.extend(damaged);
        let mut scene = Self::test_mesh(intact);
        let geometry = &mut Arc::get_mut(&mut scene.geometry).unwrap().geometry;
        for face in &mut geometry.meshes_mut()[0].triangles[first_damaged_face..] {
            face.pass_flags |= wot_resources::maps::collision::DESTROYED_PROJECTILE_COLLISION;
        }
        scene
    }

    pub(super) fn test_numbered_mesh(native: Option<u32>, triangles: Vec<TestTriangle>) -> Self {
        let bounds = triangles
            .iter()
            .flat_map(|(vertices, _)| vertices)
            .fold(Bounds::empty(), |bounds, &v| {
                bounds.union(Bounds { min: v, max: v })
            });
        let mesh = Mesh {
            bounds,
            has_fragments: triangles.iter().any(|(_, fragment)| fragment.is_some()),
            triangles: triangles
                .into_iter()
                .map(|(vertices, fragment)| Triangle {
                    vertices,
                    material: 1,
                    impact_material: 1,
                    pass_flags: 0,
                    fragment: fragment.map(|(part, health)| (part, health, 0)),
                })
                .collect(),
        };
        let instances = vec![Instance {
            id: 0,
            native,
            health_scale: 1.0,
            shells_pass: false,
            world_to_model: Affine3A::IDENTITY,
            bounds,
            mesh: 0,
        }];
        Self::new(Arc::new(Obstacles::new(ObstacleGeometry::with_meshes(
            vec![mesh],
            instances,
        ))))
    }

    pub(super) fn test_new_round(&self) -> Self {
        Self::new(self.geometry.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_resources::pxml;

    #[test]
    fn arena_load_omits_unverified_tree_colliders_and_preserves_verified_falls() {
        use crate::infrastructure::test_telemetry::*;
        use rapier3d::prelude::PhysicsWorld;
        use std::fs;

        let root = std::env::temp_dir().join(format!("wot-trees-{:016x}", fastrand::u64(..)));
        let map = root.join("res/spaces/test");
        fs::create_dir_all(&map).unwrap();
        ResourceBundle::write_manifest(&root, Default::default()).unwrap();
        let resources = ResourceBundle::open(&root).unwrap();
        fs::write(map.join("collision.bin"), b"WCP2").unwrap();
        let settings = fs::File::create(map.join("space.settings")).unwrap();
        pxml::to_writer(settings, &pxml::Element::new()).unwrap();

        let mut analyst = telemetry_analyst();
        let subscriber = analyst.attempts_to(listen_for("tree-catalog-test"));

        tracing::dispatcher::with_default(&subscriber, || {
            let launch = tracing::info_span!("test_arena_launch");
            launch.in_scope(|| {
                for (header, expected_count) in [(b"WCT1", 0), (b"WCT2", 1)] {
                    let native = 0x8181_0024u32;
                    let mut data = header.to_vec();
                    data.extend(native.to_le_bytes());
                    data.extend(3u32.to_le_bytes());
                    for value in [0.0f32, 0.0, 0.0, 1.0, 12.0] {
                        data.extend(value.to_le_bytes());
                    }
                    fs::write(map.join("trees.bin"), data).unwrap();
                    let geometry = Obstacles::load(&resources, "spaces/test", 1).unwrap();
                    let mut scene = Scenery::new(Arc::new(geometry));
                    let mut world = PhysicsWorld::default();
                    scene.physics_colliders(0).unwrap().update_near(
                        &mut world,
                        &scene,
                        [(-Vec3::ONE, Vec3::ONE)],
                    );
                    assert_eq!(world.colliders.len(), expected_count);
                    assert!(scene.blast_scenery(Vec3::Y * 14.0, 1.0, 10.0).is_empty());
                    let breaks = scene.blast_scenery(Vec3::Y * 11.0, 1.0, 10.0);
                    assert_eq!(breaks.len(), expected_count);
                    if let Some(tree) = breaks.first() {
                        assert_eq!((tree.native, tree.part), (Some(native), TREE_PART));
                    }
                }
            });
        });
        fs::remove_dir_all(root).unwrap();

        let spans = analyst.asks(finished_spans);
        let launch = spans
            .iter()
            .find(|span| span.name == "test_arena_launch")
            .unwrap();
        let loads: Vec<_> = spans
            .iter()
            .filter(|span| span.name == "battles.load_obstacles")
            .collect();
        assert_eq!(loads.len(), 2);
        for (load, (skipped, count)) in loads.into_iter().zip([("true", "0"), ("false", "1")]) {
            assert_eq!(load.parent_span_id, launch.span_context.span_id());
            for (key, value) in [
                ("ddd.bounded_context.name", "battles"),
                ("input.geometry", "spaces/test"),
                ("output.obstacles.trees.skipped_unverified", skipped),
                ("output.obstacles.trees", count),
            ] {
                assert!(
                    load.attributes
                        .iter()
                        .any(|field| field.key.as_str() == key && field.value.to_string() == value)
                );
            }
        }
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn ensk_structure_breaks_its_numbered_dependants_once() {
        let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(std::path::Path::new(&path)).unwrap();
        let geometry = Arc::new(Obstacles::load(&resources, "spaces/06_ensk", 6).unwrap());
        let (origin, direction, fragment) = geometry
            .instances()
            .iter()
            .filter(|instance| instance.native.is_some())
            .find_map(|instance| {
                let transform = instance.world_to_model.inverse();
                geometry.meshes()[instance.mesh].triangles.iter().find_map(|triangle| {
                    let fragment = triangle.fragment(instance).filter(|part| part.cascade != 0)?;
                    let [a, b, c] = triangle.vertices.map(|point| transform.transform_point3(point));
                    let normal = (b - a).cross(c - a).try_normalize()?;
                    let origin = (a + b + c) / 3.0 + normal * 0.01;
                    let mut gunner = wot_screenplay::Actor::named("Gunner").who_can(Scenery::new(geometry.clone()));
                    let masked = (fragment.object, fragment.part);
                    let hits_fragment = |scene: &Scenery| {
                        scene.intersect(origin, -normal, 0.02).and_then(|hit| hit.fragment)
                            .is_some_and(|part| (part.object, part.part) == masked)
                    };
                    if !gunner.asks(hits_fragment) {
                        return None;
                    }
                    let broken = gunner.attempts_to(|scene| scene.damage(fragment, fragment.health, BreakageCause::Shot { yaw: 0.0 }));
                    assert!(!gunner.asks(hits_fragment));
                    assert_eq!(broken.len(), 1 + fragment.cascade.count_ones() as usize);
                    for broken in broken {
                        assert!(matches!(fragment.object, Object::Native(id) if Some(id) == broken.native));
                        assert!(gunner.asks(|scene| scene.damage.destroyed(Fragment { part: broken.part, ..fragment })));
                        assert!(gunner.attempts_to(|scene| scene.damage(Fragment { part: broken.part, ..fragment }, u32::MAX, BreakageCause::Shot { yaw: 0.0 })).is_empty());
                    }
                    Some((origin, -normal, fragment))
                })
            })
            .expect("EU Ensk has collision fragments with native IDs and dependencies");
        let another_round = Scenery::new(geometry);
        assert_eq!(
            another_round
                .intersect(origin, direction, 0.02)
                .unwrap()
                .fragment
                .unwrap()
                .part,
            fragment.part
        );
    }

    #[test]
    fn ray_selects_the_first_transformed_surface_within_its_range() {
        let vertices = [Vec3::ZERO, Vec3::X * 2.0, Vec3::Y * 2.0];
        let bounds = Bounds {
            min: Vec3::ZERO,
            max: Vec3::new(2.0, 2.0, 0.0),
        };
        let mesh = |material| Mesh {
            bounds,
            has_fragments: false,
            triangles: vec![Triangle {
                vertices,
                material,
                impact_material: material,
                pass_flags: 0,
                fragment: None,
            }],
        };
        let place = |x, z, mesh| {
            let transform = Affine3A::from_scale_rotation_translation(
                Vec3::new(2.0, 1.0, 0.5),
                glam::Quat::IDENTITY,
                Vec3::new(x, 0.0, z),
            );
            Instance {
                id: mesh as u32,
                native: None,
                health_scale: 1.0,
                shells_pass: false,
                world_to_model: transform.inverse(),
                bounds: bounds.transform(transform),
                mesh,
            }
        };
        let mut instances = vec![place(0.0, 20.0, 0), place(0.0, 5.0, 1)];
        instances.extend((0..8).map(|z| place(20.0, z as f32, 0)));
        let gunner =
            wot_screenplay::Actor::named("Gunner").who_can(Scenery::new(Arc::new(Obstacles::new(
                ObstacleGeometry::with_meshes(vec![mesh(40), mesh(111)], instances),
            ))));
        let origin = Vec3::new(2.5, 0.5, 0.0);
        let hit = gunner
            .asks(|obstacles| obstacles.intersect(origin, Vec3::Z, 30.0))
            .unwrap();
        assert_eq!(hit.distance, 5.0);
        assert_eq!(hit.material, 111);
        assert_eq!(
            gunner
                .asks(|obstacles| obstacles.intersect(origin, Vec3::Z, 5.0))
                .unwrap()
                .material,
            111
        );
        assert!(!gunner.asks(|obstacles| obstacles.blocks_sight(origin, Vec3::Z, 5.0)));
        assert!(
            gunner
                .asks(|obstacles| obstacles.intersect(origin, Vec3::Z, 4.0))
                .is_none()
        );
        assert!(
            gunner
                .asks(|obstacles| obstacles.intersect(origin + Vec3::Y * 3.0, Vec3::Z, 30.0))
                .is_none()
        );
    }
}
