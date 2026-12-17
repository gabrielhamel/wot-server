use super::*;
use rapier3d::parry::query::contact;
use rapier3d::prelude::{Aabb, Shape};

// Shared by all shapes on one chassis during a substep, including empty terrain cells.
const MAX_SURFACE_QUERIES: usize = 512;

fn visit_surfaces(
    obstacle: &dyn Shape,
    bounds: &Aabb,
    budget: &mut std::ops::Range<usize>,
    mut visit: impl FnMut(&dyn Shape),
) {
    if let Some(field) = obstacle.as_heightfield() {
        let (min_row, min_col) = field.closest_cell_at_point(bounds.mins);
        let (max_row, max_col) = field.closest_cell_at_point(bounds.maxs);
        for col in min_col..=max_col {
            for row in min_row..=max_row {
                if budget.next().is_none() {
                    return;
                }
                let (left, right) = field.triangles_at(row, col);
                for triangle in [left, right].into_iter().flatten() {
                    visit(&triangle);
                }
            }
        }
    } else if let Some(mesh) = obstacle.as_trimesh() {
        for index in mesh.bvh().leaves(|node| node.aabb().intersects(bounds)) {
            if budget.next().is_none() {
                return;
            }
            visit(&mesh.triangle(index));
        }
    } else {
        visit(obstacle);
    }
}

pub(super) fn fill_contacts(
    world: &PhysicsWorld,
    scenery: &SceneryColliders,
    chassis: &Chassis,
    body: &RigidBody,
    contacts: &mut [Option<Contact>; SUPPORT_POINTS],
    suspension_reach: f32,
) {
    let skin = chassis
        .contact_hull
        .border_radius
        .min(world.integration_parameters.prediction_distance());
    let mut budget = 0..MAX_SURFACE_QUERIES;
    let filter = QueryFilter::default().predicate(&support_surface);
    for (side, stations) in [-1.0, 1.0]
        .into_iter()
        .zip(contacts.as_chunks_mut::<CONTACTS_PER_TRACK>().0)
    {
        let loaded = stations.map(|c| c.is_some_and(|c| c.distance <= suspension_reach));
        if loaded.iter().all(|&station| station) {
            continue;
        }
        for section in chassis.running_gear.sections(side) {
            if budget.is_empty() {
                break;
            }
            if section.wheel_station.is_some_and(|slot| loaded[slot]) {
                continue;
            }
            let shape = &section.shape;
            let pose = *body.position() * section.pose;
            let bounds = shape.compute_aabb(&pose).loosened(skin);
            for (handle, collider) in world.intersect_aabb_conservative(bounds, filter) {
                if budget.next().is_none() {
                    break;
                }
                let local_bounds = bounds.transform_by(&collider.position().inverse());
                visit_surfaces(collider.shape(), &local_bounds, &mut budget, |part| {
                    let Ok(Some(surface)) =
                        contact(collider.position(), part, &pose, shape.as_ref(), skin)
                    else {
                        return;
                    };
                    // Any part of the belt or tire can bear weight. A vertical wall
                    // supplies no suspension load, even when it touches a sprocket.
                    if surface.normal1.y <= 0.0 {
                        return;
                    }
                    let longitudinal = body.position().inverse_transform_point(surface.point2).z;
                    let station = if let Some(slot) = section.wheel_station {
                        slot
                    } else if longitudinal < -0.5 * chassis.track_half_length {
                        0
                    } else if longitudinal > 0.5 * chassis.track_half_length {
                        2
                    } else {
                        1
                    };
                    if loaded[station] {
                        return;
                    }
                    let distance = (chassis.suspension_travel + surface.dist).max(0.0);
                    if stations[station].is_none_or(|other| distance < other.distance) {
                        stations[station] = Some(Contact {
                            collider: handle,
                            terrain_normal: surface.normal1,
                            position: surface.point1,
                            distance,
                            on_scenery: scenery.contains(handle),
                            side,
                            longitudinal,
                            from_perimeter: true,
                        });
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rapier3d::prelude::{Array2, HeightField};

    #[test]
    fn an_oversized_search_stops_inside_the_first_terrain_tile() {
        let field = HeightField::new(Array2::from_fn(65, 65, |_, _| 0.0), Vector::splat(100.0));
        let mut surveyor =
            wot_screenplay::Actor::named("Surface surveyor").who_can(0..MAX_SURFACE_QUERIES);
        let mut triangles = 0;
        surveyor.attempts_to(|budget| {
            visit_surfaces(&field, &field.compute_local_aabb(), budget, |_| {
                triangles += 1;
            })
        });
        assert!(surveyor.asks(|budget| budget.is_empty()));
        assert_eq!(triangles, MAX_SURFACE_QUERIES * 2);
    }
}
