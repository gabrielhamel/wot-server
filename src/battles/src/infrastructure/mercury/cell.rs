use crate::contract::VehicleCommand;
use glam::Vec3;
use wot_platform::mercury::{
    app::{
        base,
        entity::{BindError, EntityId, MethodDecl, ScriptArgs, TypeDecl},
    },
    script::Value,
};

#[derive(Clone, Copy)]
enum Control {
    ServerMarker,
    Drive,
    AimRelative,
    AimWorld,
    AimAngles,
    AutoAim,
    Shoot,
    Spectate,
    ReturnViewpoint,
    ChangeSetting,
}

const AVATAR: &[(&str, Control)] = &[
    ("setServerMarker", Control::ServerMarker),
    ("vehicle_moveWith", Control::Drive),
    ("vehicle_trackRelativePointWithGun", Control::AimRelative),
    ("vehicle_trackWorldPointWithGun", Control::AimWorld),
    ("vehicle_stopTrackingWithGun", Control::AimAngles),
    ("autoAim", Control::AutoAim),
    ("vehicle_shoot", Control::Shoot),
    ("switchViewPointOrBindToVehicle", Control::Spectate),
    ("bindToVehicle", Control::ReturnViewpoint),
    ("vehicle_changeSetting", Control::ChangeSetting),
];

const VEHICLE: &[(&str, Control)] = &[
    ("trackRelativePointWithGun", Control::AimRelative),
    ("stopTrackingWithGun", Control::AimAngles),
];

impl Control {
    fn arguments(self) -> &'static [TypeDecl] {
        match self {
            Self::ServerMarker | Self::Drive => <(u8,)>::TYPES,
            Self::AimRelative | Self::AimWorld => <(Vec3,)>::TYPES,
            Self::AimAngles => <(f32, f32)>::TYPES,
            Self::AutoAim => <(EntityId, bool)>::TYPES,
            Self::Shoot => <()>::TYPES,
            Self::Spectate => <(u8, EntityId)>::TYPES,
            Self::ReturnViewpoint => <(EntityId,)>::TYPES,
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
        (Control::ReturnViewpoint, [Value::UInt32(0) | Value::Int32(0)]) => {
            VehicleCommand::Spectate {
                vehicle: 0,
                fixed_viewpoint: false,
            }
        }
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

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn auto_aim_binds_the_current_avatar_request_and_loss_callback() {
        let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = wot_resources::ResourceBundle::open(std::path::Path::new(&path)).unwrap();
        let scripts = wot_platform::mercury::script::load(&resources).unwrap();
        let mut base = base::App::new("127.0.0.1:0".parse().unwrap(), scripts).unwrap();
        super::bind(&mut base).unwrap();
        base.register::<super::super::super::avatar::Avatar>()
            .unwrap();
        assert!(matches!(
            decode("autoAim", &[Value::UInt32(123), Value::UInt8(1)]),
            VehicleCommand::AutoAim {
                target: 123,
                magnetic: true
            }
        ));
        assert!(matches!(
            decode("autoAim", &[Value::Int32(0), Value::UInt8(0)]),
            VehicleCommand::AutoAim {
                target: 0,
                magnetic: false
            }
        ));
        assert!(matches!(
            decode("autoAim", &[Value::UInt32(123), Value::UInt8(2)]),
            VehicleCommand::Unsupported
        ));
    }
}
