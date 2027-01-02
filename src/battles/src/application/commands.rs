use super::ParticipantId;
use crate::chat::application::BattleChatRequest;
use glam::Vec3;
use std::sync::Arc;

#[derive(Clone)]
pub enum AvatarCommand {
    Ready,
    Leave,
    Messenger(BattleChatRequest),
    Request(AvatarRequest),
}

#[derive(Clone)]
pub struct AvatarRequest {
    pub(crate) request_id: i16,
    pub(crate) command_id: i16,
    pub(crate) operation: AvatarOperation,
}

#[derive(Clone)]
pub(crate) enum AvatarOperation {
    ConfirmVehicleSeason { vehicle_type_id: i64, season: i64 },
    Unsupported,
}

pub struct VehicleControl {
    pub participant: ParticipantId,
    pub entity_id: u32,
    pub method: Arc<str>,
    pub argument_count: usize,
    pub command: VehicleCommand,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RemoteCamera {
    pub time: f64,
    pub shot_point: Vec3,
    pub zoom: u8,
    pub mode: u8,
}

pub enum VehicleCommand {
    SetServerMarker(bool),
    SetKillCamSimulationData(bool),
    InvalidSettingValue,
    Drive(u8),
    AimRelative(Vec3),
    AimWorld(Vec3),
    AimAngles { yaw: f32, pitch: f32 },
    AutoAim { target: u32, magnetic: bool },
    Shoot,
    Spectate { vehicle: u32, fixed_viewpoint: bool },
    ObserverFirstPerson { enabled: bool, vehicle: u32 },
    RemoteCamera(RemoteCamera),
    DetachObserverCamera,
    MoveObserverCamera(Vec3),
    ChangeSetting { setting: u8, value: i32 },
    Unsupported,
}
