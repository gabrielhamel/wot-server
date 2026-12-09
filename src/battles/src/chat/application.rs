use super::domain::ChatChannel;
use glam::Vec3;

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
