use super::*;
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
        observer: Vec3,
        firing_target: Option<(Vec3, f32)>,
        origin: Vec3,
        direction: Vec3,
        range: f32,
    ) -> f32 {
        let end = origin + direction * range;
        let (left, bottom) = cell(origin.min(end));
        let (right, top) = cell(origin.max(end));
        let mut ordinary = 0.0;
        let mut strongest_nearby: f32 = 0.0;
        let nearby = parameters.spotting_foliage_near_metres.powi(2);
        let foliage = self.geometry.foliage();
        let add_cover = |plant: &wot_resources::maps::collision::Plant| {
            let foot = Vec3::from(plant.model_to_world.translation);
            if observer.distance_squared(foot) <= nearby {
                return false;
            }
            let mut bounds = plant.bounds;
            if !plant.low_crown {
                let base = bounds.min.y.max(0.0);
                bounds.min.y =
                    base + (bounds.max.y - base).max(0.0) * parameters.spotting_crown_base_fraction;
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
                return false;
            }
            let factor = if plant.bare {
                parameters.spotting_leafless_cover
            } else {
                parameters.spotting_leafy_cover
            };
            if firing_target.is_some_and(|(position, _)| position.distance_squared(foot) <= nearby)
            {
                strongest_nearby = strongest_nearby.max(factor);
            } else {
                ordinary += factor;
            }
            ordinary >= parameters.spotting_foliage_cap
        };
        let width = i64::from(right) - i64::from(left) + 1;
        let depth = i64::from(top) - i64::from(bottom) + 1;
        let cells = width.saturating_mul(depth);
        let saturated = if cells as u64 > foliage.plants.len() as u64 {
            foliage.plants.iter().any(add_cover)
        } else {
            let mut tested = HashSet::new();
            (left..=right)
                .flat_map(|x| (bottom..=top).filter_map(move |z| foliage.cells.get(&(x, z))))
                .flatten()
                .filter(|&&index| tested.insert(index))
                .filter_map(|&index| foliage.plants.get(index))
                .any(add_cover)
        };
        if saturated {
            return parameters.spotting_foliage_cap;
        }
        let retained = match firing_target {
            Some((_, gun_factor)) if parameters.spotting_foliage_shot_fraction < 0.0 => gun_factor,
            _ => parameters.spotting_foliage_shot_fraction.max(0.0),
        };
        (ordinary + strongest_nearby * retained).min(parameters.spotting_foliage_cap)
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
        let mut scout = wot_screenplay::Actor::named("Scout").who_can(Scenery::new(Arc::new(
            Obstacles::new(ObstacleGeometry::with_foliage(foliage)),
        )));
        let parameters = BattleParameters::default();
        let cover = |scene: &Scenery, firing_target| {
            scene.foliage_cover(
                &parameters,
                Vec3::ZERO,
                firing_target,
                Vec3::Y,
                Vec3::X,
                100.0,
            )
        };
        assert_eq!(scout.asks(|scene| cover(scene, None)), 0.0);
        scout.attempts_to(|scene| {
            scene.record_fallen_crown(native, 0.0, std::f32::consts::FRAC_PI_2)
        });
        assert_eq!(scout.asks(|scene| cover(scene, None)), 0.5);
        assert_eq!(
            scout.asks(|scene| cover(scene, Some((Vec3::X * 100.0, 0.3)))),
            0.15
        );
    }

    #[test]
    fn firing_elc_behind_three_bare_trees_matches_the_382_metre_spotting_test() {
        use crate::domain::spotting::{Combatant, SightGeometry, Spotting};
        use wot_shared_kernel::SpottingModifiers;

        let mut foliage = Foliage::default();
        for x in [374.0, 377.0, 380.0] {
            let foot = Vec3::X * x;
            let transform = Affine3A::from_translation(foot);
            foliage
                .cells
                .entry(cell(foot))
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
                bare: true,
                low_crown: true,
            });
        }
        let scout = wot_screenplay::Actor::named("Scout").who_can(Scenery::new(Arc::new(
            Obstacles::new(ObstacleGeometry::with_foliage(foliage)),
        )));
        let parameters = BattleParameters::default();
        for (distance, expected) in [(384.0, false), (382.0, true)] {
            let combatant =
                |entity: u32, position, concealment, foliage_after_shot: Option<f32>| Combatant {
                    entity,
                    team: entity as u8,
                    position,
                    geometry: Some(SightGeometry {
                        checkpoints: [position; 6],
                        ports: [position; 2],
                    }),
                    view_range: 431.0,
                    radio_range: 0.0,
                    concealment,
                    modifiers: SpottingModifiers {
                        foliage_factor: 0.8,
                        ..Default::default()
                    },
                    gun_direction: None,
                    moving: false,
                    sixth_sense_available: true,
                    fresh_shot: foliage_after_shot.is_some(),
                    foliage_after_shot,
                };
            let vehicles = [
                combatant(1, Vec3::ZERO, 0.0, None),
                combatant(2, Vec3::X * distance, 0.3112 * 0.25, Some(0.25)),
            ];
            let mut state = Spotting::default();
            state.update(&parameters, 0, &vehicles, |observer, target, start, end| {
                let ray = end - start;
                Some(scout.asks(|scene| {
                    scene.foliage_cover(
                        &parameters,
                        observer.position,
                        target
                            .foliage_after_shot
                            .map(|factor| (target.position, factor)),
                        start,
                        ray.normalize(),
                        ray.length(),
                    )
                }))
            });
            assert_eq!(state.knows_vehicle(1, 2), expected);
        }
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
        let scout = wot_screenplay::Actor::named("Scout").who_can(Scenery::new(Arc::new(
            Obstacles::new(ObstacleGeometry::with_foliage(foliage)),
        )));
        let parameters = BattleParameters::default();
        let cover = |firing_target| {
            scout.asks(|scene| {
                scene.foliage_cover(
                    &parameters,
                    Vec3::ZERO,
                    firing_target,
                    Vec3::ZERO,
                    Vec3::X,
                    100.0,
                )
            })
        };
        let across_map = scout.asks(|scene| {
            scene.foliage_cover(&parameters, Vec3::ZERO, None, Vec3::ZERO, Vec3::X, 1.0e18)
        });
        assert_eq!(across_map, 0.8);
        assert_eq!(cover(None), 0.8);
        assert!((cover(Some((Vec3::X * 100.0, 0.3))) - 0.65).abs() < 0.0001);
    }
}
