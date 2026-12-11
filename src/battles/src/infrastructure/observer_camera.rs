use super::*;
use crate::application::RemoteCamera;
use wot_platform::mercury::{
    app::{
        client::element::{FixedEntityProperty, arena::AvatarPosition},
        entity::ScriptType,
    },
    net::codec::Codec,
    script::Ty,
};

wot_platform::script_dict! {
    pub(super) struct CameraData {
        time: f64,
        shotPoint: Vec3,
        zoom: u8,
        mode: u8,
    }
}

impl RemoteCamera {
    pub(super) fn strategic(time: f64, shot_point: Vec3, zoom: u8) -> Self {
        // CTRL_MODES.index(CTRL_MODE_NAME.STRATEGIC) in the client.
        Self {
            time,
            shot_point,
            zoom,
            mode: 1,
        }
    }
}

impl From<CameraData> for RemoteCamera {
    fn from(sample: CameraData) -> Self {
        Self {
            time: sample.time,
            shot_point: sample.shotPoint,
            zoom: sample.zoom,
            mode: sample.mode,
        }
    }
}

impl From<RemoteCamera> for CameraData {
    fn from(sample: RemoteCamera) -> Self {
        Self {
            time: sample.time,
            shotPoint: sample.shot_point,
            zoom: sample.zoom,
            mode: sample.mode,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum CameraRelay {
    Delivered,
    ObserverDeliveryFailed,
    InvalidCamera,
    VehicleUnavailable,
}

impl CameraRelay {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Delivered => "accepted",
            Self::ObserverDeliveryFailed => "delivery_failed",
            Self::InvalidCamera => "invalid_camera",
            Self::VehicleUnavailable => "vehicle_unavailable",
        }
    }
}

pub(super) struct CameraWire {
    first_person: u8,
    camera: u8,
    camera_type: Ty,
}

impl CameraWire {
    pub(super) fn bind(dispatch: &ScriptDispatch, avatar_type: u16) -> Result<Self> {
        let avatar = dispatch
            .entity_from_id(avatar_type)
            .context("Missing Avatar")?;
        let camera_type = avatar
            .properties
            .iter()
            .find(|property| property.name.as_ref() == "remoteCamera")
            .context("Missing Avatar.remoteCamera")?
            .ty
            .clone();
        anyhow::ensure!(
            CameraData::check(&camera_type),
            "Invalid Avatar.remoteCamera schema"
        );
        let sample = CameraData {
            time: 0.0,
            shotPoint: Vec3::ZERO,
            zoom: 0,
            mode: 0,
        };
        Ok(Self {
            first_person: ArenaWire::bind_fixed_property(
                dispatch,
                avatar_type,
                "isObserverFPV",
                &ScriptValue::UInt8(0),
                1,
            )?,
            camera: ArenaWire::bind_fixed_property(
                dispatch,
                avatar_type,
                "remoteCamera",
                &sample.into_value(&camera_type),
                22,
            )?,
            camera_type,
        })
    }

    fn set_first_person(
        &self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
        enabled: bool,
    ) -> Result<()> {
        delivery.send_arena_property(
            peer,
            None,
            self.first_person,
            FixedEntityProperty {
                element_id: self.first_person,
                bytes: [u8::from(enabled)],
            },
        )?;
        Ok(())
    }

    fn send_camera(
        &self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
        sample: RemoteCamera,
    ) -> Result<()> {
        let mut bytes = [0; 22];
        let mut dst = bytes.as_mut_slice();
        CameraData::from(sample)
            .into_value(&self.camera_type)
            .write(&mut dst, &self.camera_type)?;
        anyhow::ensure!(dst.is_empty(), "Invalid remote camera property size");
        delivery.send_arena_property(
            peer,
            None,
            self.camera,
            FixedEntityProperty {
                element_id: self.camera,
                bytes,
            },
        )?;
        Ok(())
    }
}

impl ArenaWire {
    pub(super) fn send_followed_camera(
        &self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
        target: &Participant,
    ) -> Result<()> {
        if let Some(sample) = target.remote_camera {
            self.observer_camera.send_camera(delivery, peer, sample)?;
        }
        Ok(())
    }

    pub(super) fn reset_observer_camera(
        &self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
        viewer: &Participant,
    ) -> Result<()> {
        if viewer.observer_fpv {
            self.observer_camera
                .set_first_person(delivery, peer, false)?;
        }
        Ok(())
    }
}

impl Participant {
    pub(super) fn draw_origin(&self, viewpoint: &Participant) -> Vec3 {
        if self.observer
            && let Some(position) = self.detached_camera
        {
            return position;
        }
        if (self.spectating.is_none() || self.observer_fpv) && viewpoint.is_live_artillery_driver()
        {
            if let Some(position) = viewpoint.detached_camera {
                return position;
            }
            if let Some(camera) = viewpoint
                .remote_camera
                .filter(|sample| matches!(sample.mode, 1 | 2))
            {
                return camera.shot_point;
            }
        }
        viewpoint.tank.position
    }

    pub(super) fn is_live_artillery_driver(&self) -> bool {
        self.entered
            && self.ready
            && !self.observer
            && self.tank.health > 0
            && self
                .tank
                .performance
                .as_ref()
                .is_some_and(|profile| profile.artillery)
    }
}

impl Battle {
    pub(super) fn reattach_artillery_camera(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
    ) -> &'static str {
        let Some(player) = self.players.get_mut(&peer) else {
            return "vehicle_unavailable";
        };
        if player.detached_camera.is_none() {
            return "unchanged";
        }
        if let Err(error) = wire::place_avatar(
            delivery,
            peer,
            player.avatar_id,
            player.vehicle.entity_id,
            Vec3::ZERO,
        ) {
            tracing::Span::current().record("otel.status_code", "ERROR");
            error!(%error, "Could not reattach artillery camera");
            delivery.disconnect(peer);
            return "delivery_failed";
        }
        player.spotting_parent = Some(tracing::Span::current());
        player.detached_camera = None;
        player.remote_camera = None;
        "accepted"
    }

    pub(super) fn position_avatar_camera(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
        position: Option<Vec3>,
    ) -> &'static str {
        let Some(viewer) = self
            .players
            .get(&peer)
            .filter(|p| (p.entered && p.observer) || p.is_live_artillery_driver())
        else {
            return "spectator_unavailable";
        };
        let Some(target_id) = viewer.spectating.or_else(|| {
            viewer
                .is_live_artillery_driver()
                .then_some(viewer.vehicle.entity_id)
        }) else {
            return "spectator_target_unavailable";
        };
        tracing::Span::current().record("input.spectator.target_id", target_id);
        let location = if let Some(position) = position {
            if viewer.detached_camera.is_none() && viewer.observer {
                return "camera_attached";
            }
            if !position.length_squared().is_finite() {
                return "invalid_camera";
            }
            position
        } else {
            if viewer.detached_camera.is_some() {
                return "unchanged";
            }
            let Some(target) = self
                .players
                .values()
                .find(|p| p.vehicle.entity_id == target_id)
            else {
                return "spectator_target_unavailable";
            };
            target.vehicle.position
        };
        let result = if position.is_some() && viewer.detached_camera.is_some() {
            delivery
                .send_arena_element(
                    peer,
                    AvatarPosition {
                        reference: 0,
                        position: location,
                        direction: Vec3::ZERO,
                    },
                )
                .map_err(anyhow::Error::from)
        } else {
            wire::place_avatar(delivery, peer, viewer.avatar_id, 0, location)
        };
        if let Err(error) = result {
            tracing::Span::current().record("otel.status_code", "ERROR");
            error!(%error, "Could not move detached arena camera");
            delivery.disconnect(peer);
            return "delivery_failed";
        }
        if let Some(viewer) = self.players.get_mut(&peer) {
            if viewer.detached_camera != Some(location) {
                viewer.spotting_parent = Some(tracing::Span::current());
            }
            viewer.detached_camera = Some(location);
        }
        "accepted"
    }

    pub(super) fn set_observer_fpv(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        target: u32,
        enabled: bool,
    ) -> &'static str {
        let Some(viewer) = self.players.get(&peer) else {
            return "spectator_unavailable";
        };
        if !enabled && !viewer.observer_fpv {
            return "unchanged";
        }
        if !viewer.entered || !viewer.observer {
            return "spectator_unavailable";
        }
        let result = if enabled {
            if viewer.spectating != Some(target) {
                return "spectator_target_unavailable";
            }
            let Some(sample) = self
                .players
                .values()
                .find(|driver| {
                    driver.vehicle.entity_id == target
                        && driver.entered
                        && !driver.observer
                        && driver.tank.health > 0
                })
                .and_then(|driver| driver.remote_camera)
            else {
                return "camera_unavailable";
            };
            if viewer.observer_fpv {
                return "unchanged";
            }
            wire.observer_camera
                .send_camera(delivery, peer, sample)
                .and_then(|()| wire.observer_camera.set_first_person(delivery, peer, true))
        } else {
            wire.observer_camera
                .set_first_person(delivery, peer, false)
                .and_then(|()| {
                    if let Some(vehicle) = viewer
                        .spectating
                        .filter(|_| viewer.detached_camera.is_some())
                    {
                        wire::place_avatar(delivery, peer, viewer.avatar_id, vehicle, Vec3::ZERO)?;
                    }
                    Ok(())
                })
        };
        if let Err(error) = result {
            error!(%error, "Could not set first-person observer view");
            delivery.disconnect(peer);
            return "delivery_failed";
        }
        if let Some(viewer) = self.players.get_mut(&peer) {
            viewer.observer_fpv = enabled;
            if !enabled {
                viewer.detached_camera = None;
            }
        }
        "accepted"
    }

    pub(super) fn end_driver_camera(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        vehicle: u32,
    ) {
        let followers: Vec<_> = self
            .players
            .iter()
            .filter(|(_, viewer)| {
                viewer.entered && viewer.spectating == Some(vehicle) && viewer.observer_fpv
            })
            .map(|(&peer, _)| peer)
            .collect();
        let mut resets = 0;
        for peer in followers {
            if self.set_observer_fpv(delivery, wire, peer, vehicle, false) == "accepted" {
                resets += 1;
            } else {
                tracing::Span::current().record("otel.status_code", "ERROR");
            }
        }
        tracing::Span::current().record("output.camera_resets.count", resets);
    }

    pub(super) fn relay_remote_camera(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        sample: RemoteCamera,
    ) -> CameraRelay {
        // Indices into the client's CTRL_MODES used by AvatarObserver's observable views.
        let last_clock = f64::from(u32::MAX) * TICK.as_secs_f64();
        if !(0.0..=last_clock).contains(&sample.time)
            || !sample.shot_point.length_squared().is_finite()
            || !matches!(sample.mode, 0..=3 | 7 | 8 | 12 | 16)
        {
            return CameraRelay::InvalidCamera;
        }
        let Some(driver) = self.players.get_mut(&peer) else {
            return CameraRelay::VehicleUnavailable;
        };
        let previous = driver.draw_origin(driver);
        driver.remote_camera = Some(sample);
        if driver.draw_origin(driver) != previous {
            driver.spotting_parent = Some(tracing::Span::current());
        }
        let target = driver.vehicle.entity_id;
        let mut delivered = 0;
        let mut outcome = CameraRelay::Delivered;
        for (&recipient, viewer) in &self.players {
            if viewer.entered && viewer.spectating == Some(target) {
                match wire
                    .observer_camera
                    .send_camera(delivery, recipient, sample)
                {
                    Ok(()) => delivered += 1,
                    Err(error) => {
                        error!(%error, "Could not relay first-person camera");
                        delivery.disconnect(recipient);
                        outcome = CameraRelay::ObserverDeliveryFailed;
                    }
                }
            }
        }
        tracing::Span::current().record("output.recipients.count", delivered);
        outcome
    }
}
