use super::*;
use crate::domain::spotting::Combatant;
use glam::Quat;

use wot_resources::maps::collision::foliage_cell as cell;
impl Scenery {
    pub(in crate::infrastructure) fn record_fallen_crown(
        &mut self,
        native: u32,
        yaw: f32,
        pitch: f32,
    ) {
        let (sin, cos) = yaw.sin_cos();
        let (horizontal, vertical) = pitch.sin_cos();
        let axis = Vec3::new(sin * horizontal, vertical, cos * horizontal);
        self.fallen_crowns
            .insert(native, Quat::from_rotation_arc(Vec3::Y, axis));
    }

    pub(in crate::infrastructure) fn foliage_cover(
        &self,
        parameters: &BattleParameters,
        observer: &Combatant,
        target: &Combatant,
        origin: Vec3,
        direction: Vec3,
        range: f32,
    ) -> f32 {
        let end = origin + direction * range;
        let (left, bottom) = cell(origin.min(end));
        let (right, top) = cell(origin.max(end));
        let mut tested = HashSet::new();
        let mut ordinary = 0.0;
        let mut strongest_nearby: f32 = 0.0;
        let nearby = parameters.spotting_foliage_near_metres.powi(2);
        let foliage = self.geometry.foliage();
        for x in left..=right {
            for z in bottom..=top {
                let Some(indices) = foliage.cells.get(&(x, z)) else {
                    continue;
                };
                for &index in indices {
                    let Some(plant) = tested
                        .insert(index)
                        .then(|| foliage.plants.get(index))
                        .flatten()
                    else {
                        continue;
                    };
                    let foot = Vec3::from(plant.model_to_world.translation);
                    if observer.position.distance_squared(foot) <= nearby {
                        continue;
                    }
                    let mut bounds = plant.bounds;
                    if !plant.low_crown {
                        let base = bounds.min.y.max(0.0);
                        bounds.min.y = base
                            + (bounds.max.y - base).max(0.0)
                                * parameters.spotting_crown_base_fraction;
                    }
                    let rotation = plant
                        .native
                        .and_then(|native| self.fallen_crowns.get(&native));
                    let (start, ray) = rotation.map_or((origin, direction), |rotation| {
                        let inverse = rotation.conjugate();
                        (foot + inverse * (origin - foot), inverse * direction)
                    });
                    if !bounds.intersects(
                        plant.world_to_model.transform_point3(start),
                        plant.world_to_model.transform_vector3(ray),
                        range,
                    ) {
                        continue;
                    }
                    let factor = if plant.bare {
                        parameters.spotting_leafless_cover
                    } else {
                        parameters.spotting_leafy_cover
                    };
                    if target.firing && target.position.distance_squared(foot) <= nearby {
                        strongest_nearby = strongest_nearby.max(factor);
                    } else {
                        ordinary += factor;
                    }
                    if ordinary >= parameters.spotting_foliage_cap {
                        return parameters.spotting_foliage_cap;
                    }
                }
            }
        }
        (ordinary + strongest_nearby * parameters.spotting_foliage_shot_fraction)
            .min(parameters.spotting_foliage_cap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_resources::maps::collision::{Foliage, Plant};

    #[test]
    fn a_fallen_crown_adds_cover_at_its_new_position() {
        let native = 0x7c7a0019;
        let transform = Affine3A::from_translation(Vec3::new(94.0, 0.0, -8.0));
        let foliage = Foliage {
            plants: vec![Plant {
                native: Some(native),
                bounds: Bounds {
                    min: Vec3::new(-2.0, 0.0, -2.0),
                    max: Vec3::new(2.0, 12.0, 2.0),
                },
                model_to_world: transform,
                world_to_model: transform.inverse(),
                bare: false,
                low_crown: false,
            }],
            cells: HashMap::from([(cell(Vec3::X * 94.0), vec![0])]),
        };
        let mut scene = Scenery::new(Arc::new(Obstacles::new(ObstacleGeometry::with_foliage(
            foliage,
        ))));
        let combatant = |position| Combatant {
            entity: 0,
            team: 0,
            position,
            geometry: None,
            view_range: 0.0,
            radio_range: 0.0,
            concealment: 0.0,
            firing: false,
        };
        let observer = combatant(Vec3::ZERO);
        let mut target = combatant(Vec3::X * 100.0);
        let parameters = BattleParameters::default();
        let cover = |scene: &Scenery, target: &Combatant| {
            scene.foliage_cover(&parameters, &observer, target, Vec3::Y, Vec3::X, 100.0)
        };
        assert_eq!(cover(&scene, &target), 0.0);
        scene.record_fallen_crown(native, 0.0, std::f32::consts::FRAC_PI_2);
        assert_eq!(cover(&scene, &target), 0.5);
        target.firing = true;
        assert_eq!(cover(&scene, &target), 0.15);
    }

    #[test]
    fn firing_uses_only_the_strongest_nearby_plant_and_preserves_distant_cover() {
        let mut foliage = Foliage::default();
        for (x, bare) in [(10.0, false), (50.0, false), (89.0, false), (95.0, true)] {
            let transform = Affine3A::from_translation(Vec3::X * x);
            foliage
                .cells
                .entry(cell(Vec3::X * x))
                .or_default()
                .push(foliage.plants.len());
            foliage.plants.push(Plant {
                native: None,
                bounds: Bounds {
                    min: Vec3::splat(-1.0),
                    max: Vec3::ONE,
                },
                model_to_world: transform,
                world_to_model: transform.inverse(),
                bare,
                low_crown: true,
            });
        }
        let scene = Scenery::new(Arc::new(Obstacles::new(ObstacleGeometry::with_foliage(
            foliage,
        ))));
        let vehicle = |position, firing| Combatant {
            entity: 0,
            team: 0,
            position,
            firing,
            geometry: None,
            view_range: 0.0,
            radio_range: 0.0,
            concealment: 0.0,
        };
        let parameters = BattleParameters::default();
        let observer = vehicle(Vec3::ZERO, false);
        let standing = vehicle(Vec3::X * 100.0, false);
        let firing = vehicle(Vec3::X * 100.0, true);
        let cover = |target| {
            scene.foliage_cover(&parameters, &observer, target, Vec3::ZERO, Vec3::X, 100.0)
        };
        assert_eq!(cover(&standing), 0.8);
        assert!((cover(&firing) - 0.65).abs() < 0.0001);
    }
}
