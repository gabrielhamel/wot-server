use super::*;
use rapier3d::prelude::{Collider, ContactManifold};

#[derive(Clone, Copy, Debug)]
pub(in crate::infrastructure) struct VehicleImpact {
    pub participants: [ParticipantId; 2],
    pub closing_speed_mps: f32,
    pub approach_mps: [f32; 2],
    pub world_point: Vec3,
    pub local_points: [Vec3; 2],
    pub local_normals: [Vec3; 2],
    pub turret_contacts: [bool; 2],
    pub turret_yaw: [f32; 2],
    pub substep: u32,
}

impl ArenaPhysics {
    pub(super) fn record_vehicle_impacts(
        &mut self,
        states: &mut [StepState],
        substep: u32,
        battle_active: bool,
    ) {
        let mut touching = HashSet::new();
        let mut impacts = BTreeMap::<(usize, u64), VehicleImpact>::new();
        for (index, state) in states.iter().enumerate() {
            let id = state.motion.client.0;
            let Some(chassis) = self.chassis.get(&id) else {
                continue;
            };
            for (own, pair) in chassis.active_contacts(&self.world) {
                let first = own == pair.collider1;
                let other = if first {
                    pair.collider2
                } else {
                    pair.collider1
                };
                let Some(peer_part) = self.world.colliders.get(other) else {
                    continue;
                };
                let Some(peer) = contacts::vehicle_id(peer_part).filter(|peer| peer.0 > id) else {
                    continue;
                };
                let key = (id, peer.0);
                if self.touching_vehicles.contains(&key) {
                    touching.insert(key);
                    continue;
                }
                let Some(own_part) = self.world.colliders.get(own) else {
                    continue;
                };
                let skin = own_part.contact_skin() + peer_part.contact_skin();
                // Rapier also reports speculative contacts that never transfer momentum.
                if pair.total_impulse_magnitude() <= 0.0
                    && pair
                        .find_deepest_contact()
                        .is_none_or(|(_, point)| point.dist > skin)
                {
                    continue;
                }
                touching.insert(key);
                if !battle_active {
                    continue;
                }
                let Ok(peer_index) = states.binary_search_by_key(&peer.0, |s| s.motion.client.0)
                else {
                    continue;
                };
                let (Some(peer_state), Some(peer_chassis)) =
                    (states.get(peer_index), self.chassis.get(&peer.0))
                else {
                    continue;
                };
                for manifold in pair.solver_manifolds() {
                    let Some(impact) = VehicleImpact::from_manifold(
                        manifold,
                        first,
                        [state, peer_state],
                        [own_part, peer_part],
                        [own != chassis.collider, other != peer_chassis.collider],
                        substep,
                    ) else {
                        continue;
                    };
                    let strongest = impacts.entry((index, peer.0)).or_insert(impact);
                    if impact.closing_speed_mps > strongest.closing_speed_mps {
                        *strongest = impact;
                    }
                }
            }
        }
        self.touching_vehicles = touching;
        for ((index, _), impact) in impacts {
            if let Some(state) = states.get_mut(index) {
                state.motion.impacts.push(impact);
            }
        }
    }
}

impl VehicleImpact {
    fn from_manifold(
        manifold: &ContactManifold,
        first: bool,
        states: [&StepState; 2],
        parts: [&Collider; 2],
        turret_contacts: [bool; 2],
        substep: u32,
    ) -> Option<Self> {
        let skin = parts[0].contact_skin() + parts[1].contact_skin();
        let mut points = [Vector::ZERO; 2];
        let mut count = 0;
        for contact in &manifold.points {
            if contact.data.impulse > 0.0 || contact.dist <= skin {
                points[0] += contact.local_p1;
                points[1] += contact.local_p2;
                count += 1;
            }
        }
        if count == 0 {
            return None;
        }
        let mut normal = manifold.data.normal;
        if !first {
            points.swap(0, 1);
            normal = -normal;
        }
        let mut contact_center = Vector::ZERO;
        let mut approach_mps = [0.0; 2];
        let mut local_points = [Vec3::ZERO; 2];
        let mut turret_yaw = [0.0; 2];
        let mut local_normals = [Vec3::ZERO; 2];
        for i in 0..2 {
            let state = states[i];
            let part_pose = parts[i].position_wrt_parent()?;
            let point = part_pose.transform_point(points[i] / count as f32);
            if turret_contacts[i] {
                let forward = part_pose.rotation * Vector::Z;
                turret_yaw[i] = forward.x.atan2(forward.z);
            }
            let world_point = state.pose.transform_point(point);
            contact_center += world_point * 0.5;
            let arm = world_point - state.mass_center;
            let velocity = state.velocity + state.angular_velocity.cross(arm);
            let outward = if i == 0 { normal } else { -normal };
            approach_mps[i] = velocity.dot(outward);
            local_normals[i] = game_vec(state.pose.inverse_transform_vector(outward));
            local_points[i] = game_vec(point);
        }
        let closing_speed_mps = approach_mps[0] + approach_mps[1];
        (closing_speed_mps.is_finite() && closing_speed_mps > 0.0 && contact_center.is_finite())
            .then_some(Self {
                participants: states.map(|s| s.motion.client),
                closing_speed_mps,
                approach_mps,
                world_point: game_vec(contact_center),
                local_points,
                local_normals,
                turret_contacts,
                turret_yaw,
                substep,
            })
    }
}
