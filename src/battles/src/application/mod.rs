use std::{collections::HashSet, time::Duration};

pub(crate) mod bots;
mod commands;
pub(crate) mod feedback;

pub use commands::{AvatarCommand, RemoteCamera, VehicleCommand, VehicleControl};

/// Identifies a live admission generation or a bot in the battle worker.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ParticipantId(pub u64);

impl ParticipantId {
    pub fn bot(vehicle_entity: u32) -> Self {
        Self(u64::MAX - u64::from(vehicle_entity))
    }
}

pub const RANDOM_TEAM_SIZE: usize = 15;

#[derive(Clone, Copy)]
pub enum BattleMode {
    Random { battle_level: u8 },
    Training,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BattlePreparationId(pub(crate) u64);

/// Native entity IDs reserved by the gateway for one entrant, in roster order.
pub struct BattleEntityIds {
    pub avatar: u32,
    pub vehicle: u32,
    pub info: u32,
}

pub struct BattleLaunch {
    pub arena_type: i32,
    pub duration: Duration,
    pub parameters: crate::domain::parameters::BattleParameters,
    pub mode: BattleMode,
    pub participants: Vec<BattleParticipant>,
}

pub struct BattleParticipant {
    pub id: ParticipantId,
    pub account_id: i64,
    pub name: String,
    pub team: u8,
    pub tactical_unit: Option<std::num::NonZeroU8>,
    pub is_host: bool,
    pub observer: bool,
    pub bot_behavior: Option<bots::BotBehavior>,
    pub customization_display_type: u8,
    pub vehicle: VehicleLoadout,
}

pub struct VehicleLoadout {
    pub vehicle_type_id: Option<i64>,
    pub descriptor: Vec<u8>,
    pub fittings: wot_shared_kernel::BattleFittings,
    pub outfits: wot_shared_kernel::BattleOutfits,
    pub health: i16,
    pub crew_size: usize,
    pub performance: Option<wot_shared_kernel::VehiclePerformance>,
    pub ammunition: Vec<(i32, u16)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BattleLaunchRejection {
    InvalidRoundLength,
    InvalidRoster,
    ArenaUnavailable,
}

impl BattleLaunchRejection {
    pub(crate) fn outcome(self) -> &'static str {
        match self {
            Self::InvalidRoundLength => "invalid_round_length",
            Self::InvalidRoster => "invalid_roster",
            Self::ArenaUnavailable => "arena_unavailable",
        }
    }
}

impl BattleLaunch {
    pub(crate) fn validate(&self, reserved: usize) -> Result<(), BattleLaunchRejection> {
        if self.duration.is_zero()
            || self
                .parameters
                .validate_round_length(self.duration)
                .is_err()
        {
            return Err(BattleLaunchRejection::InvalidRoundLength);
        }
        let mut ids = HashSet::new();
        let valid = self.participants.len() == reserved
            && self.participants.len() <= 256
            && self
                .participants
                .iter()
                .any(|player| player.bot_behavior.is_none())
            && self.participants.iter().all(|player| {
                ids.insert(player.id)
                    && matches!(player.team, 1 | 2)
                    && (player.observer || player.vehicle.performance.is_some())
            })
            && [1, 2].into_iter().all(|team| {
                self.participants
                    .iter()
                    .any(|player| player.team == team && !player.observer)
            });
        let valid_mode = match self.mode {
            BattleMode::Training => true,
            BattleMode::Random { battle_level } => {
                battle_level > 0
                    && self.participants.len() == 2 * RANDOM_TEAM_SIZE
                    && self.participants.iter().all(|player| !player.observer)
                    && self
                        .participants
                        .iter()
                        .filter(|player| player.team == 1)
                        .count()
                        == RANDOM_TEAM_SIZE
            }
        };
        if valid && valid_mode {
            Ok(())
        } else {
            Err(BattleLaunchRejection::InvalidRoster)
        }
    }
}
