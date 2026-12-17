use super::*;
use rapier3d::parry::{query::PointQuery, shape::Triangle};
use rapier3d::prelude::Vector;
use wot_resources::maps::collision::DESTROYED_PROJECTILE_COLLISION;

impl Scenery {
    pub(in crate::infrastructure) fn blast_scenery(
        &mut self,
        center: Vec3,
        radius: f32,
        damage: f32,
    ) -> Vec<Breakage> {
        if radius <= 0.0 || damage <= 0.0 {
            return Vec::new();
        }
        let bounds = Bounds {
            min: center - Vec3::splat(radius),
            max: center + Vec3::splat(radius),
        };
        let mut hits = BTreeMap::new();
        let geometry = &self.geometry;
        let origin = Vector::from_array(center.to_array());
        let mut record = |fragment: Fragment, distance: f32, material: u32, pivot: Vec3| {
            if distance < radius && !self.damage.destroyed(fragment) {
                let hit = hits
                    .entry((fragment.object, fragment.part))
                    .or_insert((distance, fragment, material, pivot));
                if (distance, material) < (hit.0, hit.2) {
                    *hit = (distance, fragment, material, pivot);
                }
            }
        };
        geometry.visit(bounds, |instance| {
            let mesh = &geometry.meshes()[instance.mesh];
            if !mesh.has_fragments {
                return;
            }
            if instance.shells_pass
                && let Some(tree) = instance.native.and_then(|id| geometry.tree(id))
            {
                let closest = tree
                    .foot
                    .with_y(center.y.clamp(tree.foot.y, tree.foot.y + tree.height));
                if let Some(face) = mesh.triangles.first()
                    && let Some(fragment) = face.fragment(instance)
                {
                    record(fragment, center.distance(closest), face.material, tree.foot);
                }
                return;
            }
            let transform = instance.world_to_model.inverse();
            for face in &mesh.triangles {
                let Some(fragment) = face.fragment(instance) else {
                    continue;
                };
                if face.pass_flags & DESTROYED_PROJECTILE_COLLISION != 0
                    || self.damage.destroyed(fragment)
                {
                    continue;
                }
                let [a, b, c] = face
                    .vertices
                    .map(|point| Vector::from_array(transform.transform_point3(point).to_array()));
                let distance = Triangle::new(a, b, c).distance_to_local_point(origin, false);
                record(
                    fragment,
                    distance,
                    face.material,
                    transform.translation.into(),
                );
            }
        });
        let mut hits: Vec<_> = hits.into_values().collect();
        hits.sort_by(|(a, ..), (b, ..)| a.total_cmp(b));
        hits.into_iter()
            .take(64)
            .flat_map(|(distance, fragment, material, pivot)| {
                let outward = pivot - center;
                self.damage_by_shell(
                    fragment,
                    (damage * (1.0 - distance / radius)).round() as u32,
                    material,
                    outward.x.atan2(outward.z),
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blast_damages_each_intact_part_once_at_its_closest_face() {
        let part = |part| Fragment {
            object: Object::Placement(0),
            part,
            health: 20,
            cascade: 0,
        };
        let face =
            |distance, id| test_wall_faces([-10.0, 10.0], [distance; 2], 10.0, Some((id, 20)));
        let mut intact = face(1.0, 73);
        intact.extend(face(0.5, 73));
        intact.extend(face(3.0, 74));
        let mut gunner = wot_screenplay::Actor::named("Gunner")
            .who_can(Scenery::test_damaged_mesh(intact, face(0.1, 74)));
        let center = Vec3::Y * 3.0;
        assert!(
            gunner
                .attempts_to(|scene| scene.blast_scenery(center, 2.0, 20.0))
                .is_empty()
        );
        assert_eq!(gunner.asks(|scene| scene.remaining_health(part(73))), 5);
        assert_eq!(gunner.asks(|scene| scene.remaining_health(part(74))), 20);
        let breaks = gunner.attempts_to(|scene| scene.blast_scenery(center, 2.0, 20.0));
        assert!(matches!(breaks.as_slice(), [part] if part.part == 73));
        assert!(
            gunner
                .attempts_to(|scene| scene.blast_scenery(center, 2.0, 20.0))
                .is_empty()
        );
        assert_eq!(gunner.asks(|scene| scene.remaining_health(part(74))), 20);
    }
}
