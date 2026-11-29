use super::*;

#[derive(Clone, Copy)]
pub(in crate::infrastructure) struct Landing {
    pub descent_mps: f32,
    pub airtime_seconds: f64,
    pub point: Vec3,
    pub outward: Vec3,
    pub turret: bool,
}

impl StepState {
    pub(super) fn record_landing(
        &mut self,
        world: &PhysicsWorld,
        chassis: &mut Chassis,
        parameters: &BattleParameters,
        active: bool,
    ) {
        if !active
            || world
                .bodies
                .get(chassis.body)
                .is_none_or(|body| !body.is_dynamic() || !body.is_enabled())
        {
            chassis.airborne_steps = 0;
            self.motion.airborne = false;
            return;
        }
        let body_contact = (!self.motion.grounded)
            .then(|| self.supporting_body_contact(world, chassis))
            .flatten();
        let supported = self.motion.grounded || body_contact.is_some();
        self.motion.airborne = !supported;
        if !supported {
            chassis.airborne_steps = chassis.airborne_steps.saturating_add(1);
            return;
        }
        let steps = std::mem::take(&mut chassis.airborne_steps);
        let airtime_seconds = steps as f64 / f64::from(PHYSICS_HZ);
        if steps > 0
            && airtime_seconds >= f64::from(parameters.fall_minimum_airtime_seconds)
            && self.descent_mps > parameters.fall_safe_speed_mps
            && self
                .motion
                .landing
                .is_none_or(|landing| self.descent_mps > landing.descent_mps)
        {
            let (point, outward, turret) = body_contact.unwrap_or((
                self.track_landing_point.unwrap_or_default(),
                Vec3::NEG_Y,
                false,
            ));
            self.motion.landing = Some(Landing {
                descent_mps: self.descent_mps,
                airtime_seconds,
                point,
                outward,
                turret,
            });
        }
    }

    fn supporting_body_contact(
        &self,
        world: &PhysicsWorld,
        chassis: &Chassis,
    ) -> Option<(Vec3, Vec3, bool)> {
        let mut strongest = None;
        let mut maximum_load = 0.0;
        for (own, pair) in chassis.active_contacts(world) {
            let first = pair.collider1 == own;
            let other = if first {
                pair.collider2
            } else {
                pair.collider1
            };
            if world
                .colliders
                .get(other)
                .is_none_or(|part| contacts::vehicle_id(part).is_some())
            {
                continue;
            }
            let Some(pose) = world
                .colliders
                .get(own)
                .and_then(|part| part.position_wrt_parent())
            else {
                continue;
            };
            for manifold in pair.solver_manifolds() {
                let outward = if first {
                    manifold.data.normal
                } else {
                    -manifold.data.normal
                };
                if outward.y >= 0.0 {
                    continue;
                }
                for point in &manifold.points {
                    let load = -outward.y * point.data.impulse;
                    if load > maximum_load {
                        maximum_load = load;
                        let local = if first {
                            point.local_p1
                        } else {
                            point.local_p2
                        };
                        strongest = Some((
                            game_vec(pose.transform_point(local)),
                            game_vec(self.pose.inverse_transform_vector(outward)),
                            own != chassis.collider,
                        ));
                    }
                }
            }
        }
        strongest
    }
}
