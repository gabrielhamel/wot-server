use super::*;
use rapier3d::prelude::{Collider, RigidBodySet};

#[derive(Default)]
struct ContactBody {
    participant: Option<(usize, RigidBodyHandle)>,
    incoming: f32,
    solved: f32,
    inverse_mass: f32,
    grounded: bool,
}

impl ContactBody {
    fn along(
        normal: Vector,
        collider: &Collider,
        bodies: &RigidBodySet,
        states: &[StepState],
    ) -> Self {
        let (Some(handle), Some(id)) = (collider.parent(), contacts::vehicle_id(collider)) else {
            return Self::default();
        };
        let Some(body) = bodies
            .get(handle)
            .filter(|b| b.is_dynamic() && b.is_enabled())
        else {
            return Self::default();
        };
        let Ok(index) = states.binary_search_by_key(&id.0, |s| s.motion.client.0) else {
            return Self::default();
        };
        let Some(state) = states.get(index) else {
            return Self::default();
        };
        Self {
            participant: Some((index, handle)),
            incoming: state.velocity.dot(normal),
            solved: body.linvel().dot(normal),
            inverse_mass: body.mass().recip(),
            grounded: state.motion.grounded,
        }
    }

    fn excess_rebound_impulse(&self, peer: &Self) -> f32 {
        if !self.grounded || self.incoming <= 0.0 {
            return 0.0;
        }
        // A moving peer, including one pushed by a third vehicle this step, may
        // legitimately drive us backwards. A stationary blocker cannot.
        let minimum = -peer.incoming.max(peer.solved).max(0.0);
        (minimum - self.solved).max(0.0) / self.inverse_mass
    }
}

pub(super) fn damp_rebounds(
    world: &mut PhysicsWorld,
    scenery: &SceneryColliders,
    states: &mut [StepState],
) {
    for pair in world.narrow_phase.contact_pairs() {
        if !pair.has_any_active_contact()
            || scenery.fragment(pair.collider1).is_some()
            || scenery.fragment(pair.collider2).is_some()
        {
            continue;
        }
        let (Some(first), Some(second)) = (
            world.colliders.get(pair.collider1),
            world.colliders.get(pair.collider2),
        ) else {
            continue;
        };
        if first.shape().as_heightfield().is_some() || second.shape().as_heightfield().is_some() {
            continue;
        }
        let reaction = pair.total_impulse();
        let horizontal = Vector::new(reaction.x, 0.0, reaction.z);
        let Some(normal) = horizontal.try_normalize() else {
            continue;
        };
        let a = ContactBody::along(normal, first, &world.bodies, states);
        let b = ContactBody::along(-normal, second, &world.bodies, states);
        let closing = a.incoming + b.incoming;
        let separation = -(a.solved + b.solved);
        if closing <= 0.0 || separation <= 0.0 {
            continue;
        }
        let excess = a
            .excess_rebound_impulse(&b)
            .max(b.excess_rebound_impulse(&a));
        // Undo only the surplus separating impulse. Equal and opposite impulses
        // conserve momentum, and the inelastic limit keeps the pair from closing again.
        let inelastic_limit = separation / (a.inverse_mass + b.inverse_mass);
        let impulse = excess.min(inelastic_limit).min(horizontal.length());
        if impulse > 0.0 && impulse.is_finite() {
            for (side, direction) in [(a, normal), (b, -normal)] {
                if let Some((index, handle)) = side.participant
                    && let Some(body) = world.bodies.get_mut(handle)
                    && let Some(state) = states.get_mut(index)
                {
                    body.apply_impulse(direction * impulse, false);
                    state.motion.rebound_corrections =
                        state.motion.rebound_corrections.saturating_add(1);
                }
            }
        }
    }
}
