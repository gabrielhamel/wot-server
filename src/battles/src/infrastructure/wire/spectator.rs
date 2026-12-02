use super::*;

impl ArenaWire {
    pub(in super::super) fn bind_spectator(
        &self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
        viewer: &Participant,
        (driver, target): (ParticipantId, &Participant),
        started_at: Instant,
    ) -> Result<()> {
        let vehicle = target.vehicle.entity_id;
        let observed = (vehicle != viewer.vehicle.entity_id).then_some(vehicle);
        let changed = viewer.spectating != observed;
        if changed && viewer.spectating.is_some() {
            delivery.send_arena_element(
                peer,
                NrlData(controls::OBSERVED_ENTITY_NODE.to_be_bytes().to_vec()),
            )?;
            delivery.send_arena_element(peer, ApplyNrlUnlink {})?;
        }
        if changed {
            place_avatar(delivery, peer, viewer.avatar_id, 0, target.vehicle.position)?;
        }
        delivery.send_avatar(
            peer,
            AvatarUpdate::Viewpoint {
                vehicle,
                position: Vec3::ZERO,
            },
        )?;
        if changed && observed.is_some() {
            self.send_followed_camera(delivery, peer, target)?;
        }
        place_avatar(delivery, peer, viewer.avatar_id, vehicle, Vec3::ZERO)?;
        if changed && observed.is_some() {
            let now = Instant::now();
            let hud = self.vehicle_hud_component(
                vehicle,
                controls::OBSERVED_ENTITY_NODE,
                &target.tank,
                (now, now.saturating_duration_since(started_at).as_secs_f32()),
                target.drowning.as_ref().map(|state| state.deadline),
            )?;
            delivery.send_arena_element(peer, hud)?;
        }
        delivery
            .observer_huds()
            .follow(peer, observed.filter(|_| !target.departed).map(|_| driver));
        Ok(())
    }
}

pub(in super::super) fn place_avatar(
    delivery: &mut impl ArenaDelivery,
    peer: ParticipantId,
    avatar: u32,
    parent: u32,
    position: Vec3,
) -> Result<()> {
    delivery.send_arena_element(
        peer,
        SetVehicle {
            passenger_id: avatar,
            vehicle_id: parent,
        },
    )?;
    delivery.send_arena_element(
        peer,
        AvatarPosition {
            reference: 0,
            position,
            direction: Vec3::ZERO,
        },
    )?;
    Ok(())
}
