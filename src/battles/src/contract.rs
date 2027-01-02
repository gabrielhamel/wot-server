//! Rosters, decoded commands and lifecycle operations for live battles.

pub use crate::application::{
    AvatarCommand, AvatarRequest, BattleEntityIds, BattleLaunch, BattleLaunchRejection, BattleMode,
    BattleParticipant, BattlePreparationId, ParticipantId, RANDOM_TEAM_SIZE, RemoteCamera,
    VehicleCommand, VehicleControl, VehicleLoadout,
};
pub use crate::chat::application::BattleChatRequest;
pub use crate::domain::parameters::{
    BattleParameterDefinition, BattleParameters, InvalidBattleParameters,
};
pub use crate::domain::score::{BattleResults, PlayerScore, TargetScore};
pub use crate::infrastructure::{
    BattleDelivery, BattleOutput, BattlePreparation, BattlePrepared, BattleQueueError,
    BattleRuntime, BattleStart, BattleWorker, ParticipantDeparture, PreparedBattle, TICK,
};
