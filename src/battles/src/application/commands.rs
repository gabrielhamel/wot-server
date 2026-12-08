use super::ParticipantId;
use crate::domain::chat::ChatChannel;
use glam::Vec3;
use std::sync::Arc;

#[derive(Clone)]
pub enum AvatarCommand {
    Ready,
    Leave,
    Messenger(BattleChatRequest),
}

#[derive(Clone)]
pub struct BattleChatRequest {
    pub(crate) action: i16,
    pub(crate) request: u16,
    pub(crate) command: BattleChatCommand,
}

#[derive(Clone)]
pub(crate) enum BattleChatCommand {
    Reinitialize,
    Broadcast { channel: ChatChannel, text: Vec<u8> },
    TacticalPing(TacticalPingInput),
    InvalidChannel { text_bytes: usize },
    PayloadTooLarge,
}

#[derive(Clone)]
pub(crate) struct TacticalPingInput {
    pub(crate) target: i32,
    pub(crate) marker: Vec<u8>,
    pub(crate) position: Option<Vec3>,
    pub(crate) seconds: f64,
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
    Drive(u8),
    AimRelative(Vec3),
    AimWorld(Vec3),
    AimStrategic { point: Vec3, zoom: u8 },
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
