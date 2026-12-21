use super::connectors::BotConnectors;
pub use super::connectors::{BotBehavior, BotConnectorChoice};
use serde::Serialize;
use std::collections::BTreeMap;
use tokio::sync::{mpsc, oneshot};
use wot_accounts::contract::{
    BattleVehicleChoice, BattleVehicleUnavailable, CustomBattleLoadout, CustomBattleLoadoutOptions,
};
use wot_battles::contract::{BattleParameterDefinition, BattleParameters, InvalidBattleParameters};
use wot_training_rooms::contract::TrainingRoomSettings;

#[derive(Clone)]
pub struct TrainingBattleLaunches {
    requests: mpsc::Sender<BattleRequest>,
    connectors: BotConnectors,
}

pub(crate) enum BattleRequest {
    Options(tracing::Span, oneshot::Sender<BattleOptions>),
    OwnedLoadout(
        tracing::Span,
        i64,
        i64,
        oneshot::Sender<Result<CustomBattleLoadoutOptions, TrainingBattleError>>,
    ),
    Launch(
        tracing::Span,
        TrainingBattleSetup,
        oneshot::Sender<Result<BattleLaunchReceipt, TrainingBattleError>>,
    ),
}

pub struct BattleLaunchReceipt {
    pub map_name: String,
    pub player_names: Vec<String>,
    pub connector_names: Vec<Option<String>>,
    pub battle_id: u32,
    pub players_handed_off: usize,
}

#[derive(Serialize)]
pub struct BattleOptions {
    pub maps: Vec<BattleChoice<i32>>,
    pub players: Vec<AvailablePlayer>,
    pub observer_available: bool,
    pub parameters: &'static [BattleParameterDefinition],
    pub limits: TrainingBattleLimits,
}

#[derive(Clone, Copy, Serialize)]
pub struct TrainingBattleLimits {
    pub max_entrants: usize,
    pub min_duration_seconds: i32,
    pub max_duration_seconds: i32,
    pub duration_step_seconds: i32,
    pub default_duration_seconds: i32,
}

pub(crate) const TRAINING_BATTLE_LIMITS: TrainingBattleLimits = TrainingBattleLimits {
    max_entrants: 30,
    min_duration_seconds: TrainingRoomSettings::MIN_DURATION_SECONDS,
    max_duration_seconds: TrainingRoomSettings::MAX_DURATION_SECONDS,
    duration_step_seconds: TrainingRoomSettings::DURATION_STEP_SECONDS,
    default_duration_seconds: 900,
};

#[derive(Serialize)]
pub struct BattleChoice<T> {
    pub id: T,
    pub name: String,
}

#[derive(Serialize)]
pub struct AvailablePlayer {
    pub id: i64,
    pub name: String,
    pub unavailable_reason: Option<&'static str>,
    pub vehicles: Vec<BattleVehicleChoice>,
}

#[derive(Debug)]
pub struct TrainingBattleSetup {
    pub arena_type: i32,
    pub duration_seconds: i32,
    pub players: Vec<TrainingBattlePlayer>,
    pub bots: Vec<TrainingBattleBot>,
    pub parameters: BTreeMap<String, f64>,
}

impl TrainingBattleSetup {
    pub fn validate_draft(
        duration_seconds: i32,
        entrants: usize,
        parameters: &BTreeMap<String, f64>,
    ) -> Result<(), TrainingBattleError> {
        if entrants > TRAINING_BATTLE_LIMITS.max_entrants
            || !TrainingRoomSettings::accepts_duration(duration_seconds)
        {
            return Err(TrainingBattleError::InvalidSetup);
        }
        BattleParameters::from_overrides(parameters)
            .map(|_| ())
            .map_err(TrainingBattleError::InvalidParameters)
    }

    pub fn fill_parameter_defaults(parameters: &mut BTreeMap<String, f64>) {
        for definition in BattleParameters::definitions() {
            if !parameters.contains_key(definition.key) {
                parameters.insert(definition.key.to_owned(), definition.default);
            }
        }
    }
}

#[derive(Debug)]
pub struct TrainingBattlePlayer {
    pub account_id: i64,
    pub team: u8,
    pub tactical_unit: Option<std::num::NonZeroU8>,
    pub seat: TrainingBattleSeat,
}

#[derive(Debug)]
pub enum TrainingBattleSeat {
    Observer,
    Owned {
        inventory_id: i64,
        overrides: Option<CustomBattleLoadout>,
    },
    Custom(CustomBattleLoadout),
}

#[derive(Debug)]
pub struct TrainingBattleBot {
    pub behavior: BotBehavior,
    pub connector_id: Option<String>,
    pub team: u8,
    pub loadout: CustomBattleLoadout,
}

#[derive(Clone, Copy, Debug, thiserror::Error)]
pub enum TrainingBattleError {
    #[error(
        "Select a map and a duration from {} to {} minutes. Assign a combat vehicle to each team and include no more than {} entrants.",
        TRAINING_BATTLE_LIMITS.min_duration_seconds / 60,
        TRAINING_BATTLE_LIMITS.max_duration_seconds / 60,
        TRAINING_BATTLE_LIMITS.max_entrants
    )]
    InvalidSetup,
    #[error(transparent)]
    InvalidParameters(InvalidBattleParameters),
    #[error(
        "A selected player or vehicle is no longer available. Refresh the player list and try again."
    )]
    PlayerUnavailable,
    #[error(
        "Select an owned vehicle with compatible edits, a custom tank, or Observer for each player."
    )]
    InvalidPlayerLoadout,
    #[error("{0}. Refresh the player list and try again.")]
    VehicleUnavailable(BattleVehicleUnavailable),
    #[error("A bot has an unavailable vehicle or incompatible loadout.")]
    InvalidBot,
    #[error(
        "Bot {0}'s connector is disconnected or at capacity. Select an available behavior and try again."
    )]
    BotConnectorUnavailable(usize),
    #[error("Bot {0} could not join the battle. Check its game server connection and try again.")]
    BotAdmissionFailed(usize),
    #[error("The battle server is busy or unavailable. Try again shortly.")]
    Unavailable,
    #[error("The arena could not be prepared.")]
    PreparationFailed,
}

impl TrainingBattleError {
    pub fn outcome(self) -> &'static str {
        match self {
            Self::InvalidSetup => "invalid_setup",
            Self::InvalidParameters(_) => "invalid_parameters",
            Self::PlayerUnavailable => "player_unavailable",
            Self::InvalidPlayerLoadout => "invalid_player_loadout",
            Self::VehicleUnavailable(reason) => reason.outcome(),
            Self::InvalidBot => "invalid_bot",
            Self::BotConnectorUnavailable(_) => "bot_connector_unavailable",
            Self::BotAdmissionFailed(_) => "bot_admission_failed",
            Self::Unavailable => "unavailable",
            Self::PreparationFailed => "preparation_failed",
        }
    }
}

impl TrainingBattleLaunches {
    pub(crate) fn channel(connectors: BotConnectors) -> (Self, mpsc::Receiver<BattleRequest>) {
        let (requests, receiver) = mpsc::channel(4);
        (
            Self {
                requests,
                connectors,
            },
            receiver,
        )
    }

    pub fn bot_connectors(&self) -> Vec<BotConnectorChoice> {
        self.connectors.choices()
    }

    pub async fn options(&self) -> Result<BattleOptions, TrainingBattleError> {
        let (reply, response) = oneshot::channel();
        self.requests
            .try_send(BattleRequest::Options(tracing::Span::current(), reply))
            .map_err(|_| TrainingBattleError::Unavailable)?;
        response.await.map_err(|_| TrainingBattleError::Unavailable)
    }

    pub async fn owned_loadout(
        &self,
        account_id: i64,
        inventory_id: i64,
    ) -> Result<CustomBattleLoadoutOptions, TrainingBattleError> {
        let (reply, response) = oneshot::channel();
        self.requests
            .try_send(BattleRequest::OwnedLoadout(
                tracing::Span::current(),
                account_id,
                inventory_id,
                reply,
            ))
            .map_err(|_| TrainingBattleError::Unavailable)?;
        response
            .await
            .map_err(|_| TrainingBattleError::Unavailable)?
    }

    pub async fn start(
        &self,
        setup: TrainingBattleSetup,
    ) -> Result<BattleLaunchReceipt, TrainingBattleError> {
        let (reply, response) = oneshot::channel();
        self.requests
            .try_send(BattleRequest::Launch(
                tracing::Span::current(),
                setup,
                reply,
            ))
            .map_err(|_| TrainingBattleError::Unavailable)?;
        response
            .await
            .map_err(|_| TrainingBattleError::Unavailable)?
    }
}
