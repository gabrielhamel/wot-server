use super::ParticipantId;
use glam::Vec3;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub enum AvatarCommand {
    Ready,
    Leave,
}

pub struct VehicleControl {
    pub participant: ParticipantId,
    pub entity_id: u32,
    pub method: Arc<str>,
    pub argument_count: usize,
    pub command: VehicleCommand,
}

pub enum VehicleCommand {
    SetServerMarker(bool),
    Drive(u8),
    AimRelative(Vec3),
    AimWorld(Vec3),
    AimAngles { yaw: f32, pitch: f32 },
    AutoAim { target: u32, magnetic: bool },
    Shoot,
    Spectate { vehicle: u32, fixed_viewpoint: bool },
    ChangeSetting { setting: u8, value: i32 },
    Unsupported,
}
