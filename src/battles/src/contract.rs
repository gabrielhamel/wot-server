//! Rosters, decoded commands and lifecycle operations for live battles.

pub use crate::application::bots::BotBehavior;
pub use crate::application::{
    AvatarCommand, BattleEntityIds, BattleLaunch, BattleLaunchRejection, BattleMode,
    BattleParticipant, BattlePreparationId, ParticipantId, RANDOM_TEAM_SIZE, RemoteCamera,
    VehicleCommand, VehicleControl, VehicleLoadout,
};
pub use crate::chat::application::BattleChatRequest;
pub use crate::domain::parameters::{
    BattleParameterDefinition, BattleParameters, InvalidBattleParameters,
};
pub use crate::infrastructure::{
    BattleDelivery, BattleOutput, BattlePreparation, BattlePrepared, BattleQueueError,
    BattleRuntime, BattleStart, BattleWorker, ParticipantDeparture, PreparedBattle, TICK,
};

/// Bidirectional player input and observations for an in-process bot controller.
pub mod bots {
    pub use crate::application::bots::*;
    pub use crate::infrastructure::{
        BotAssignment, BotConnectorChoice, BotConnectors, BotControl, BotControlError, BotMap,
        BotSession,
    };
}
