use crate::contract::VehicleCommand;
use crate::infrastructure::observer_camera::CameraData;
use glam::Vec3;
use wot_platform::mercury::{
    app::{
        base,
        entity::{BindError, EntityId, MethodDecl, ScriptArgs, ScriptType, TypeDecl},
    },
    script::Value,
};

#[derive(Clone, Copy)]
enum Control {
    ServerMarker,
    KillCamSimulationData,
    Drive,
    AimRelative,
    AimWorld,
    AimAngles,
    AutoAim,
    Shoot,
    Spectate,
    BindVehicle,
    MoveCamera,
    ObserverFirstPerson,
    RemoteCamera,
    ChangeSetting,
}

const AVATAR: &[(&str, Control)] = &[
    ("setServerMarker", Control::ServerMarker),
    (
        "setSendKillCamSimulationData",
        Control::KillCamSimulationData,
    ),
    ("vehicle_moveWith", Control::Drive),
    ("vehicle_trackRelativePointWithGun", Control::AimRelative),
    ("vehicle_trackWorldPointWithGun", Control::AimWorld),
    ("vehicle_stopTrackingWithGun", Control::AimAngles),
    ("autoAim", Control::AutoAim),
    ("vehicle_shoot", Control::Shoot),
    ("switchViewPointOrBindToVehicle", Control::Spectate),
    ("bindToVehicle", Control::BindVehicle),
    ("moveTo", Control::MoveCamera),
    ("switchObserverFPV", Control::ObserverFirstPerson),
    ("vehicle_changeSetting", Control::ChangeSetting),
];

const VEHICLE: &[(&str, Control)] = &[
    ("setRemoteCamera", Control::RemoteCamera),
    ("trackRelativePointWithGun", Control::AimRelative),
    ("stopTrackingWithGun", Control::AimAngles),
];

impl Control {
    fn arguments(self) -> &'static [TypeDecl] {
        match self {
            Self::ServerMarker | Self::Drive => <(u8,)>::TYPES,
            Self::KillCamSimulationData => <(bool,)>::TYPES,
            Self::AimRelative | Self::AimWorld | Self::MoveCamera => <(Vec3,)>::TYPES,
            Self::AimAngles => <(f32, f32)>::TYPES,
            Self::AutoAim => <(EntityId, bool)>::TYPES,
            Self::Shoot => <()>::TYPES,
            Self::Spectate | Self::ObserverFirstPerson => <(u8, EntityId)>::TYPES,
            Self::RemoteCamera => <(CameraData,)>::TYPES,
            Self::BindVehicle => <(EntityId,)>::TYPES,
            Self::ChangeSetting => <(u8, i32)>::TYPES,
        }
    }
}

pub(super) fn bind(base: &mut base::App) -> Result<(), BindError> {
    for (entity, bindings) in [("Avatar", AVATAR), ("Vehicle", VEHICLE)] {
        let declarations: Vec<_> = bindings
            .iter()
            .map(|(name, control)| MethodDecl {
                name,
                args: control.arguments(),
            })
            .collect();
        base.register_cell_methods(entity, &declarations)?;
    }
    Ok(())
}

pub(super) fn decode(name: &str, args: &[Value]) -> VehicleCommand {
    let Some((_, control)) = AVATAR
        .iter()
        .chain(VEHICLE)
        .find(|(method, _)| *method == name)
    else {
        return VehicleCommand::Unsupported;
    };
    match (control, args) {
        (Control::ServerMarker, [Value::UInt8(enabled @ (0 | 1))]) => {
            VehicleCommand::SetServerMarker(*enabled != 0)
        }
        (Control::KillCamSimulationData, [Value::UInt8(enabled)]) => match enabled {
            0 | 1 => VehicleCommand::SetKillCamSimulationData(*enabled != 0),
            _ => VehicleCommand::InvalidSettingValue,
        },
        (Control::Drive, [Value::UInt8(flags)]) => VehicleCommand::Drive(*flags),
        (Control::AimRelative, [Value::Vector3(offset)]) => VehicleCommand::AimRelative(*offset),
        (Control::AimWorld, [Value::Vector3(point)]) => VehicleCommand::AimWorld(*point),
        (Control::AimAngles, [Value::Float32(yaw), Value::Float32(pitch)]) => {
            VehicleCommand::AimAngles {
                yaw: *yaw,
                pitch: *pitch,
            }
        }
        (Control::AutoAim, [target, Value::UInt8(magnetic @ (0 | 1))]) => match target {
            Value::UInt32(id) => VehicleCommand::AutoAim {
                target: *id,
                magnetic: *magnetic != 0,
            },
            Value::Int32(id) => VehicleCommand::AutoAim {
                target: *id as u32,
                magnetic: *magnetic != 0,
            },
            _ => VehicleCommand::Unsupported,
        },
        (Control::Shoot, []) => VehicleCommand::Shoot,
        (Control::Spectate, [Value::UInt8(viewpoint @ (0 | 1)), vehicle]) => match vehicle {
            Value::UInt32(id) => VehicleCommand::Spectate {
                vehicle: *id,
                fixed_viewpoint: *viewpoint != 0,
            },
            Value::Int32(id) if *id >= 0 => VehicleCommand::Spectate {
                vehicle: *id as u32,
                fixed_viewpoint: *viewpoint != 0,
            },
            _ => VehicleCommand::Unsupported,
        },
        (Control::BindVehicle, [value]) => match value {
            Value::Int32(-1) | Value::UInt32(u32::MAX) => VehicleCommand::DetachObserverCamera,
            _ => EntityId::from_value(value.clone()).map_or(VehicleCommand::Unsupported, |id| {
                VehicleCommand::Spectate {
                    vehicle: id.0,
                    fixed_viewpoint: false,
                }
            }),
        },
        (Control::ObserverFirstPerson, [Value::UInt8(enabled @ (0 | 1)), vehicle]) => {
            EntityId::from_value(vehicle.clone()).map_or(VehicleCommand::Unsupported, |id| {
                VehicleCommand::ObserverFirstPerson {
                    enabled: *enabled != 0,
                    vehicle: id.0,
                }
            })
        }
        (Control::MoveCamera, [Value::Vector3(position)]) => {
            VehicleCommand::MoveObserverCamera(*position)
        }
        (Control::RemoteCamera, [value]) => CameraData::from_value(value.clone())
            .map_or(VehicleCommand::Unsupported, |sample| {
                VehicleCommand::RemoteCamera(sample.into())
            }),
        (Control::ChangeSetting, [Value::UInt8(setting), Value::Int32(value)]) => {
            VehicleCommand::ChangeSetting {
                setting: *setting,
                value: *value,
            }
        }
        _ => VehicleCommand::Unsupported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Decoder = fn(&str, &[Value]) -> VehicleCommand;

    fn arena_client() -> wot_screenplay::Actor<Decoder> {
        wot_screenplay::Actor::named("Arena client").who_can(decode)
    }

    fn command<'a>(
        name: &'a str,
        args: &'a [Value],
    ) -> impl FnOnce(&Decoder) -> VehicleCommand + 'a {
        move |decode| decode(name, args)
    }

    #[test]
    fn kill_cam_preference_only_accepts_native_boolean_values() {
        let client = arena_client();
        let method = "setSendKillCamSimulationData";
        for (byte, expected) in [(0, false), (1, true)] {
            assert!(matches!(
                client.asks(command(method, &[Value::UInt8(byte)])),
                VehicleCommand::SetKillCamSimulationData(enabled) if enabled == expected
            ));
        }
        assert!(matches!(
            client.asks(command(method, &[Value::UInt8(2)])),
            VehicleCommand::InvalidSettingValue
        ));
    }

    #[test]
    fn native_bind_and_first_person_requests_keep_their_target() {
        let client = arena_client();
        assert!(matches!(
            client.asks(command("bindToVehicle", &[Value::Int32(-1)])),
            VehicleCommand::DetachObserverCamera
        ));
        for (value, target) in [(Value::Int32(0), 0), (Value::Int32(23), 23)] {
            assert!(
                matches!(client.asks(command("bindToVehicle", &[value])), VehicleCommand::Spectate {
                vehicle, fixed_viewpoint: false,
            } if vehicle == target)
            );
        }
        assert!(matches!(
            client.asks(command(
                "switchObserverFPV",
                &[Value::UInt8(1), Value::Int32(42)]
            )),
            VehicleCommand::ObserverFirstPerson {
                enabled: true,
                vehicle: 42
            }
        ));
        assert!(matches!(
            client.asks(command(
                "switchObserverFPV",
                &[Value::UInt8(2), Value::Int32(42)]
            )),
            VehicleCommand::Unsupported
        ));

        let sample = Value::Dict(
            [
                ("time".into(), Value::Float64(4.5)),
                ("shotPoint".into(), Value::Vector3(Vec3::Y)),
                ("zoom".into(), Value::UInt8(4)),
                ("mode".into(), Value::UInt8(3)),
            ]
            .into(),
        );
        assert!(matches!(
            client.asks(command("setRemoteCamera", &[sample])),
            VehicleCommand::RemoteCamera(sample) if sample.time == 4.5 && sample.shot_point == Vec3::Y && sample.zoom == 4 && sample.mode == 3
        ));
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn auto_aim_binds_the_current_avatar_request_and_loss_callback() {
        let client = arena_client();
        let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = wot_resources::ResourceBundle::open(std::path::Path::new(&path)).unwrap();
        let scripts = wot_platform::mercury::script::load(&resources).unwrap();
        let mut base = base::App::new("127.0.0.1:0".parse().unwrap(), scripts).unwrap();
        super::bind(&mut base).unwrap();
        base.register::<super::super::super::avatar::Avatar>()
            .unwrap();
        assert!(matches!(
            client.asks(command("autoAim", &[Value::UInt32(123), Value::UInt8(1)])),
            VehicleCommand::AutoAim {
                target: 123,
                magnetic: true
            }
        ));
        assert!(matches!(
            client.asks(command("autoAim", &[Value::Int32(0), Value::UInt8(0)])),
            VehicleCommand::AutoAim {
                target: 0,
                magnetic: false
            }
        ));
        assert!(matches!(
            client.asks(command("autoAim", &[Value::UInt32(123), Value::UInt8(2)])),
            VehicleCommand::Unsupported
        ));
    }
}
