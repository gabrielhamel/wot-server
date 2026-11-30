use super::*;
use rapier3d::{parry::query::ShapeCastOptions, prelude::Collider};

impl ArenaPhysics {
    pub(in crate::infrastructure) fn bot_motion(&self, id: ParticipantId) -> Option<(f32, f32)> {
        let body = self.world.bodies.get(self.chassis.get(&id.0)?.body)?;
        Some((body.linvel().length(), body.angvel().length()))
    }

    pub(in crate::infrastructure) fn bot_path_clear(
        &self,
        id: ParticipantId,
        tank: &Tank,
        heading: f32,
        travel: Vec3,
    ) -> bool {
        let Some(chassis) = self.chassis.get(&id.0) else {
            return false;
        };
        let filter = QueryFilter::default()
            .exclude_sensors()
            .exclude_rigid_body(chassis.body)
            .predicate(&|_, collider: &Collider| {
                collider.is_enabled() && collider.shape().as_heightfield().is_none()
            });
        let rotation = Rotation::from_rotation_y(heading);
        let pose = Pose::from_parts(
            physics_vec(tank.position) + rotation * chassis.hull_center,
            rotation,
        );
        self.world
            .cast_shape(
                &pose,
                physics_vec(travel),
                &chassis.contact_hull,
                ShapeCastOptions {
                    stop_at_penetration: false,
                    ..ShapeCastOptions::with_max_time_of_impact(1.0)
                },
                filter,
            )
            .is_none()
    }
}
