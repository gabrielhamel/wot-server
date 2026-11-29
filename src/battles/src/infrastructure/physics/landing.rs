use super::*;

#[derive(Clone, Copy)]
pub(in crate::infrastructure) struct Landing {
    pub descent_mps: f32,
    pub airtime_seconds: f64,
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
        let supported = self.motion.grounded
            || chassis.active_contacts(world).any(|(own, pair)| {
                let first = pair.collider1 == own;
                let other = if first {
                    pair.collider2
                } else {
                    pair.collider1
                };
                world.colliders.get(other).is_some_and(|part| {
                    contacts::vehicle_id(part).is_none()
                        && pair.solver_manifolds().iter().any(|manifold| {
                            let normal_y = if first {
                                -manifold.data.normal.y
                            } else {
                                manifold.data.normal.y
                            };
                            normal_y > 0.0
                                && manifold.points.iter().any(|point| point.data.impulse > 0.0)
                        })
                })
            });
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
            self.motion.landing = Some(Landing {
                descent_mps: self.descent_mps,
                airtime_seconds,
            });
        }
    }
}
