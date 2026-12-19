use super::connection::Connection;
use crate::{Action, Drive, DriveSpeed, MessengerArgs, Seat, Steering, Throttle};
use anyhow::{Context, Result};
use tracing::{Span, field::Empty};
use wot_mercury::mercury::{
    app::{
        base::element::ClientMethod,
        dispatch::{EntityDispatch, ScriptDispatch},
        entity::{EntityId, ScriptArgs},
    },
    net::bundle::Bundle,
};

mod engine;
mod messenger;
#[cfg(test)]
mod tests;

impl Action {
    pub fn set_autorotation(enabled: bool) -> Self {
        Self::ChangeSetting {
            setting: 2,
            value: i32::from(enabled),
        }
    }

    pub fn set_siege_mode(enabled: bool) -> Self {
        Self::ChangeSetting {
            setting: 3,
            value: i32::from(enabled),
        }
    }

    pub fn activate_consumable(item_id: u16) -> Self {
        Self::ChangeSetting {
            setting: 16,
            value: i32::from(item_id),
        }
    }
}

pub(crate) struct Input {
    pub action: Action,
    pub avatar: u32,
    pub seat: Seat,
    pub tick: u32,
}

impl Input {
    #[tracing::instrument(name = "client.command", parent = parent, skip_all, fields(
        ddd.bounded_context.name = "bot_controller", input.battle.id = self.seat.battle_id,
        input.entity_id = self.seat.bot_id, input.avatar.id = self.avatar, input.arena.tick = self.tick,
        input.method = Empty, input.vehicle.setting = Empty,
        input.messenger.action = Empty, input.request_id = Empty,
        output.outcome = Empty, otel.status_code = Empty,
    ))]
    pub(crate) async fn send(
        &self,
        parent: &Span,
        dispatch: &ScriptDispatch,
        connection: &mut Connection,
    ) -> Result<()> {
        let span = Span::current();
        if let Action::Messenger {
            action,
            request,
            args,
        } = &self.action
        {
            span.record("input.messenger.action", *action);
            span.record("input.request_id", *request);
            if !messenger::fits(args) {
                span.record("input.method", messenger::METHOD);
                span.record("output.outcome", "payload_too_large");
                tracing::warn!("Rejected oversized battle message");
                return Ok(());
            }
        }
        let reliable = if let Action::Engine { element, reliable } = &self.action {
            span.record("input.method", element.name());
            if !element.fits() {
                span.record("output.outcome", "payload_too_large");
                tracing::warn!("Rejected oversized engine element");
                return Ok(());
            }
            *reliable
        } else {
            true
        };
        let result = async {
            let mut packet = connection.authenticated()?;
            self.encode(dispatch, &mut packet, &span)?;
            connection.send(packet, reliable).await
        }
        .await;
        if let Err(error) = &result {
            span.record("output.outcome", "failed");
            span.record("otel.status_code", "ERROR");
            tracing::error!(%error,"Could not send native command");
        } else {
            span.record("output.outcome", "sent");
        }
        result
    }

    fn encode(&self, dispatch: &ScriptDispatch, bundle: &mut Bundle, span: &Span) -> Result<()> {
        let avatar = Proxy::new(dispatch, "Avatar", Some(0))?;
        let vehicle = Proxy::new(dispatch, "Vehicle", Some(self.seat.bot_id))?;
        let tick_time = f64::from(self.tick) / 10.0;
        let camera = |time, point, zoom, mode| {
            vehicle.call(
                "setRemoteCamera",
                (CameraData {
                    time,
                    shotPoint: point,
                    zoom,
                    mode,
                },),
            )
        };
        let change_setting = |setting: u8, value: i32| {
            span.record("input.vehicle.setting", setting);
            avatar.call("vehicle_changeSetting", (setting, value))
        };
        let command = match self.action {
            Action::Engine { ref element, .. } => return Ok(element.write(bundle)?),
            Action::Drive(drive) => avatar.call("vehicle_moveWith", (drive_flags(drive),)),
            Action::DriveFlags(flags) => avatar.call("vehicle_moveWith", (flags.bits(),)),
            Action::SelectShell(shell) => change_setting(0, shell),
            Action::QueueShell(shell) => change_setting(1, shell),
            Action::Reload => change_setting(17, 0),
            Action::ChangeSetting { setting, value } => change_setting(setting, value),
            Action::ServerMarker(value) => avatar.call("setServerMarker", (u8::from(value),)),
            Action::Fire => avatar.call("vehicle_shoot", ()),
            Action::AutoAim { target, magnetic } => {
                avatar.call("autoAim", (EntityId(target), magnetic))
            }
            Action::AimWorld(point) | Action::AimStrategic { point, .. } => {
                avatar.call("vehicle_trackWorldPointWithGun", (point,))
            }
            Action::AimRelative(point) => {
                avatar.call("vehicle_trackRelativePointWithGun", (point,))
            }
            Action::AimAngles { yaw, pitch } => {
                avatar.call("vehicle_stopTrackingWithGun", (yaw, pitch))
            }
            Action::AimVehicleRelative(point) => {
                vehicle.call("trackRelativePointWithGun", (point,))
            }
            Action::AimVehicleAngles { yaw, pitch } => {
                vehicle.call("stopTrackingWithGun", (yaw, pitch))
            }
            Action::RemoteCamera { point, zoom, mode } => camera(tick_time, point, zoom, mode),
            Action::RemoteCameraAt {
                time,
                point,
                zoom,
                mode,
            } => camera(time, point, zoom, mode),
            Action::Spectate {
                vehicle,
                fixed_viewpoint,
            } => avatar.call(
                "switchViewPointOrBindToVehicle",
                (u8::from(fixed_viewpoint), EntityId(vehicle)),
            ),
            Action::BindVehicle(target) => {
                avatar.call("bindToVehicle", (EntityId(target.unwrap_or(u32::MAX)),))
            }
            Action::MoveObserverCamera(point) => avatar.call("moveTo", (point,)),
            Action::ObserverFirstPerson { vehicle, enabled } => {
                avatar.call("switchObserverFPV", (u8::from(enabled), EntityId(vehicle)))
            }
            Action::Messenger {
                action,
                request,
                ref args,
            } => Proxy::new(dispatch, "Avatar", None)?
                .call(messenger::METHOD, (action, request, args.as_ref().clone())),
            Action::Leave => Proxy::new(dispatch, "Avatar", None)?.call("leaveArena", ()),
        }?;
        span.record("input.method", command.name());
        bundle.element_writer().write_simple(command)?;
        if let Action::AimStrategic { point, zoom } = self.action {
            bundle
                .element_writer()
                .write_simple(camera(tick_time, point, zoom, 1)?)?;
        }
        Ok(())
    }
}

wot_mercury::script_dict! {
    struct CameraData {
        time: f64,
        shotPoint: glam::Vec3,
        zoom: u8,
        mode: u8,
    }
}

struct Proxy<'a> {
    entity: &'a EntityDispatch,
    target: Option<u32>,
}

impl<'a> Proxy<'a> {
    fn new(dispatch: &'a ScriptDispatch, name: &str, target: Option<u32>) -> Result<Self> {
        let (_, entity) = dispatch
            .entity_from_name(name)
            .with_context(|| format!("Missing {name}"))?;
        Ok(Self { entity, target })
    }

    fn call(&self, name: &str, args: impl ScriptArgs) -> Result<ClientMethod<'a>> {
        ClientMethod::bind(self.entity, name, self.target, args)
            .with_context(|| format!("Encode {name}"))
    }
}

pub(crate) fn ready(dispatch: &ScriptDispatch, bundle: &mut Bundle) -> Result<()> {
    let avatar = Proxy::new(dispatch, "Avatar", None)?;
    bundle
        .element_writer()
        .write_simple(avatar.call("setClientReady", ())?)?;
    Ok(())
}

pub(crate) fn validate(dispatch: &ScriptDispatch) -> Result<()> {
    let mut bundle = Bundle::new();
    ready(dispatch, &mut bundle)?;
    for action in [
        Action::messenger(20, 1, MessengerArgs::default()),
        Action::Drive(Drive::default()),
        Action::AutoAim {
            target: 3,
            magnetic: false,
        },
        Action::Spectate {
            vehicle: 3,
            fixed_viewpoint: false,
        },
        Action::BindVehicle(None),
        Action::MoveObserverCamera(glam::Vec3::ZERO),
        Action::ObserverFirstPerson {
            vehicle: 3,
            enabled: true,
        },
        Action::AimVehicleRelative(glam::Vec3::ZERO),
        Action::AimVehicleAngles { yaw: 0., pitch: 0. },
        Action::AimStrategic {
            point: glam::Vec3::ZERO,
            zoom: 0,
        },
        Action::AimRelative(glam::Vec3::ZERO),
        Action::AimAngles {
            yaw: 0.0,
            pitch: 0.0,
        },
        Action::Fire,
        Action::SelectShell(0),
        Action::ServerMarker(true),
        Action::Leave,
    ] {
        Input {
            action,
            avatar: 1,
            seat: Seat {
                battle_id: 1,
                bot_id: 2,
            },
            tick: 0,
        }
        .encode(dispatch, &mut bundle, &Span::none())?;
    }
    Ok(())
}

fn drive_flags(drive: Drive) -> u8 {
    let throttle = match drive.throttle {
        Throttle::Neutral => 0,
        Throttle::Forward => 1,
        Throttle::Reverse => 2,
    };
    let steering = match drive.steering {
        Steering::Straight => 0,
        Steering::Left => 4,
        Steering::Right => 8,
    };
    let speed = match drive.speed {
        DriveSpeed::Full => 0,
        DriveSpeed::Half => 16,
        DriveSpeed::Quarter => 32,
    };
    throttle | steering | speed | if drive.brake { 64 } else { 0 }
}
