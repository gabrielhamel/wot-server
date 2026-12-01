use super::*;
use glam::Vec3Swizzles;
use std::f32::consts::PI;
const LIMIT_STEP: f32 = PI / 90.0;
const MAX_LIMIT: f32 = PI * 0.75;

impl Scenery {
    pub(in crate::infrastructure) fn tree_fall_pitch(
        &self,
        ground: &terrain::Terrain,
        native: u32,
        yaw: f32,
    ) -> Option<f32> {
        let tree = self.geometry.tree(native)?;
        let (sin, cos) = yaw.sin_cos();
        Some(fall_limit(|pitch| {
            let (horizontal, vertical) = pitch.sin_cos();
            let direction = Vec3::new(sin * horizontal, vertical, cos * horizontal);
            let top = tree.foot + direction * tree.height;
            let ground_y = ground.height_at(top.xz()).unwrap_or(tree.foot.y);
            if top.y <= ground_y {
                return true;
            }
            let clearance = tree.height.min(1.0);
            self.intersect(
                tree.foot + direction * clearance,
                direction,
                tree.height - clearance,
            )
            .is_some()
        }))
    }
}

fn fall_limit(mut blocked: impl FnMut(f32) -> bool) -> f32 {
    let mut clear = 0.0;
    let mut pitch = LIMIT_STEP;
    while pitch <= MAX_LIMIT {
        if blocked(pitch) {
            for _ in 0..6 {
                let mid = (clear + pitch) * 0.5;
                if blocked(mid) {
                    pitch = mid;
                } else {
                    clear = mid;
                }
            }
            return pitch;
        }
        clear = pitch;
        pitch = (pitch + LIMIT_STEP).min(MAX_LIMIT);
        if pitch == clear {
            break;
        }
    }
    MAX_LIMIT
}

impl Scenery {
    pub(in crate::infrastructure) fn blast_trees(
        &mut self,
        center: Vec3,
        radius: f32,
        damage: f32,
    ) -> Vec<Breakage> {
        let mut hits = Vec::new();
        if radius <= 0.0 || damage <= 0.0 {
            return Vec::new();
        }
        let geometry = &self.geometry;
        let bounds = Bounds {
            min: center - Vec3::splat(radius),
            max: center + Vec3::splat(radius),
        };
        geometry.visit(bounds, |instance| {
            let Some(native) = instance.native else {
                return;
            };
            let Some(tree) = geometry.tree(native) else {
                return;
            };
            let closest = tree
                .foot
                .with_y(center.y.clamp(tree.foot.y, tree.foot.y + tree.height));
            let distance = center.distance(closest);
            if distance < radius {
                let fragment = Fragment {
                    object: Object::Native(native),
                    part: TREE_PART,
                    health: instance.health_scale as u32,
                    cascade: 0,
                };
                hits.push((distance, native, fragment));
            }
        });
        hits.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        hits.into_iter()
            .take(64)
            .flat_map(|(distance, _, fragment)| {
                self.damage(
                    fragment,
                    (damage * (1.0 - distance / radius)).round() as u32,
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pitch_stops_at_first_obstruction_and_allows_downhill_falls() {
        use std::f32::consts::FRAC_PI_2;
        for boundary in [0.5_f32, FRAC_PI_2, 2.0] {
            let pitch = fall_limit(|pitch| pitch >= boundary);
            assert!((boundary..boundary + 0.001).contains(&pitch));
        }
        assert_eq!(fall_limit(|_| false), MAX_LIMIT);
    }
}
