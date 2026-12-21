pub(crate) mod library;

use super::{
    application::BattleLibrary,
    domain::{BattleSetup, Bot, Player},
};
use crate::presentation::{ApiError, VehicleRecord};
use axum::{
    Extension, Json,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::Semaphore;
use wot_accounts::contract::{
    BattleVehicleUnavailable, CustomBattleLoadout, CustomBattleLoadoutOptions, PlayerAccount,
    garage::GarageQueries,
};
use wot_player_sessions::contract::{
    BattleLaunchReceipt, BattleOptions, BotBehavior, BotConnectorChoice, TrainingBattleBot,
    TrainingBattleError, TrainingBattleLaunches, TrainingBattlePlayer, TrainingBattleSeat,
    TrainingBattleSetup,
};

#[derive(Clone)]
pub(crate) struct BattleSetupState {
    battles: Option<TrainingBattleLaunches>,
    catalog: GarageQueries,
    library: BattleLibrary,
    battle_loadout_slots: Arc<Semaphore>,
}

impl BattleSetupState {
    pub(crate) fn new(
        battles: Option<TrainingBattleLaunches>,
        catalog: GarageQueries,
        library: BattleLibrary,
    ) -> Self {
        Self {
            battles,
            catalog,
            library,
            battle_loadout_slots: Arc::new(Semaphore::new(2)),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Options {
    #[serde(flatten)]
    arena: BattleOptions,
    custom_vehicles: Vec<VehicleRecord>,
    bot_connectors: Vec<BotConnectorChoice>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AdminBattleSetup {
    arena_type: i32,
    duration_seconds: i32,
    players: Vec<PlayerSetup>,
    bots: Vec<BotSetup>,
    #[serde(default)]
    parameters: BTreeMap<String, f64>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlayerSetup {
    account_id: i64,
    team: u8,
    tactical_unit: Option<std::num::NonZeroU8>,
    inventory_id: Option<i64>,
    loadout: Option<CustomBattleLoadout>,
    owned_overrides: Option<CustomBattleLoadout>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct BotSetup {
    #[serde(default)]
    behavior: BotBehavior,
    connector_id: Option<String>,
    team: u8,
    loadout: CustomBattleLoadout,
}

impl TryFrom<PlayerSetup> for TrainingBattlePlayer {
    type Error = TrainingBattleError;

    fn try_from(player: PlayerSetup) -> Result<Self, Self::Error> {
        let seat = match (player.inventory_id, player.loadout, player.owned_overrides) {
            (None, None, None) => TrainingBattleSeat::Observer,
            (Some(inventory_id), None, overrides) => TrainingBattleSeat::Owned {
                inventory_id,
                overrides,
            },
            (None, Some(loadout), None) => TrainingBattleSeat::Custom(loadout),
            _ => return Err(TrainingBattleError::InvalidPlayerLoadout),
        };
        Ok(Self {
            account_id: player.account_id,
            team: player.team,
            tactical_unit: player.tactical_unit,
            seat,
        })
    }
}

impl TryFrom<AdminBattleSetup> for TrainingBattleSetup {
    type Error = TrainingBattleError;

    fn try_from(setup: AdminBattleSetup) -> Result<Self, Self::Error> {
        Ok(Self {
            arena_type: setup.arena_type,
            duration_seconds: setup.duration_seconds,
            players: setup
                .players
                .into_iter()
                .map(TrainingBattlePlayer::try_from)
                .collect::<Result<_, _>>()?,
            bots: setup
                .bots
                .into_iter()
                .map(|bot| TrainingBattleBot {
                    team: bot.team,
                    behavior: bot.behavior,
                    connector_id: bot.connector_id,
                    loadout: bot.loadout,
                })
                .collect(),
            parameters: setup.parameters,
        })
    }
}

impl AdminBattleSetup {
    fn snapshot(
        mut self,
        player_names: Vec<String>,
        connector_names: Vec<Option<String>>,
    ) -> BattleSetup {
        TrainingBattleSetup::fill_parameter_defaults(&mut self.parameters);
        let players = self
            .players
            .into_iter()
            .zip(player_names)
            .map(|(seat, name)| Player {
                account_id: seat.account_id,
                name,
                team: seat.team,
                tactical_unit: seat.tactical_unit,
                unselected: false,
                inventory_id: seat.inventory_id,
                loadout: seat.loadout,
                owned_overrides: seat.owned_overrides,
            })
            .collect();
        let bots = self
            .bots
            .into_iter()
            .zip(connector_names)
            .map(|(bot, connector_name)| Bot {
                team: bot.team,
                behavior: bot.behavior,
                connector_name,
                loadout: bot.loadout,
            })
            .collect();
        BattleSetup {
            arena_type: self.arena_type,
            duration_seconds: self.duration_seconds,
            players,
            bots,
            parameters: self.parameters,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Started {
    battle_id: u32,
    players_handed_off: usize,
    history_saved: bool,
}

fn service(state: &BattleSetupState) -> Result<&TrainingBattleLaunches, ApiError> {
    state
        .battles
        .as_ref()
        .ok_or_else(|| battle_error(TrainingBattleError::Unavailable))
}

fn battle_error(error: TrainingBattleError) -> ApiError {
    let status = match error {
        TrainingBattleError::InvalidSetup
        | TrainingBattleError::InvalidParameters(_)
        | TrainingBattleError::InvalidPlayerLoadout
        | TrainingBattleError::InvalidBot
        | TrainingBattleError::VehicleUnavailable(BattleVehicleUnavailable::InvalidLoadout) => {
            StatusCode::BAD_REQUEST
        }
        TrainingBattleError::PlayerUnavailable
        | TrainingBattleError::VehicleUnavailable(_)
        | TrainingBattleError::BotConnectorUnavailable(_)
        | TrainingBattleError::BotAdmissionFailed(_) => StatusCode::CONFLICT,
        TrainingBattleError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        TrainingBattleError::PreparationFailed => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let span = tracing::Span::current();
    span.record("output.outcome", error.outcome());
    if status.is_server_error() {
        span.record("otel.status_code", "ERROR");
        tracing::error!(outcome = error.outcome(), "Admin battle request failed");
    }
    if let TrainingBattleError::InvalidParameters(issue) = error {
        span.record("output.battle.invalid_fields.count", issue.fields.len());
        return ApiError::fields(status, issue.fields, &issue.to_string());
    }
    ApiError::new(status, &error.to_string())
}

#[tracing::instrument(name = "admin.battle_options", skip_all, fields(
    ddd.bounded_context.name = "player_administration", input.operation = "options",
    output.maps.count = tracing::field::Empty, output.players.count = tracing::field::Empty,
    output.vehicles.count = tracing::field::Empty, output.outcome = tracing::field::Empty,
    otel.status_code = tracing::field::Empty,
), err)]
pub(crate) async fn options(
    State(state): State<BattleSetupState>,
) -> Result<Json<Options>, ApiError> {
    let battles = service(&state)?;
    let arena = battles.options().await.map_err(battle_error)?;
    let custom_vehicles: Vec<_> = state
        .catalog
        .grantable_vehicles()
        .map(VehicleRecord::from)
        .collect();
    let span = tracing::Span::current();
    span.record("output.maps.count", arena.maps.len());
    span.record("output.players.count", arena.players.len());
    span.record("output.vehicles.count", custom_vehicles.len());
    span.record("output.outcome", "loaded");
    Ok(Json(Options {
        arena,
        custom_vehicles,
        bot_connectors: battles.bot_connectors(),
    }))
}

#[tracing::instrument(name = "admin.bot_connectors", skip_all, fields(
    ddd.bounded_context.name = "player_administration", input.operation = "list_connectors",
    output.bots.connector_count = tracing::field::Empty, output.outcome = tracing::field::Empty,
), err)]
pub(crate) async fn connectors(
    State(state): State<BattleSetupState>,
) -> Result<Json<Vec<BotConnectorChoice>>, ApiError> {
    let choices = service(&state)?.bot_connectors();
    let span = tracing::Span::current();
    span.record("output.bots.connector_count", choices.len());
    span.record("output.outcome", "listed");
    Ok(Json(choices))
}

#[tracing::instrument(name = "admin.battle_loadout", skip_all, fields(
    ddd.bounded_context.name = "player_administration", input.vehicle_type = vehicle,
    output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
), err)]
pub(crate) async fn loadout(
    State(state): State<BattleSetupState>,
    Path(vehicle): Path<i32>,
) -> Result<Json<CustomBattleLoadoutOptions>, ApiError> {
    let span = tracing::Span::current();
    let permit = state
        .battle_loadout_slots
        .try_acquire_owned()
        .map_err(|_| battle_error(TrainingBattleError::Unavailable))?;
    let options =
        tokio::task::spawn_blocking(wot_platform::observability::in_current_span(move || {
            let _permit = permit;
            state.catalog.custom_battle_loadout_options(vehicle)
        }))
        .await
        .map_err(loadout_error)?
        .map_err(loadout_error)?;
    let Some(options) = options else {
        span.record("output.outcome", "vehicle_unavailable");
        return Err(ApiError::new(StatusCode::NOT_FOUND, "Vehicle unavailable."));
    };
    span.record("output.outcome", "loaded");
    Ok(Json(options))
}

#[tracing::instrument(name = "admin.owned_battle_loadout", skip_all, fields(
    ddd.bounded_context.name = "player_administration", user.id = account, input.inventory_id = inventory,
    output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
), err)]
pub(crate) async fn owned_loadout(
    State(state): State<BattleSetupState>,
    Path((account, inventory)): Path<(i64, i64)>,
) -> Result<Json<CustomBattleLoadoutOptions>, ApiError> {
    let options = service(&state)?
        .owned_loadout(account, inventory)
        .await
        .map_err(battle_error)?;
    tracing::Span::current().record("output.outcome", "loaded");
    Ok(Json(options))
}

fn loadout_error(error: impl std::fmt::Display) -> ApiError {
    let span = tracing::Span::current();
    span.record("output.outcome", "loadout_failed");
    span.record("otel.status_code", "ERROR");
    tracing::error!(%error, "Could not load battle vehicle options");
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Could not load battle vehicle options.",
    )
}

#[tracing::instrument(name = "admin.start_battle", skip_all, fields(
    user.id = admin.id, output.history_saved = tracing::field::Empty,
    ddd.bounded_context.name = "player_administration", input.arena_type_id = tracing::field::Empty,
    input.round_length.seconds = tracing::field::Empty, input.players.count = tracing::field::Empty,
    input.bots.count = tracing::field::Empty, input.bots.connector_count = tracing::field::Empty,
    input.players.custom_loadout_count = tracing::field::Empty, input.players.tactical_unit_member_count = tracing::field::Empty,
    input.players.owned_override_count = tracing::field::Empty, input.battle.parameters.count = tracing::field::Empty, output.battle.id = tracing::field::Empty,
    output.players.handoff_count = tracing::field::Empty, output.battle.invalid_fields.count = tracing::field::Empty,
    output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
), err)]
pub(crate) async fn start(
    Extension(admin): Extension<PlayerAccount>,
    State(state): State<BattleSetupState>,
    budget: Option<axum::Extension<wot_platform::http::ResponseBudget>>,
    body: Result<Json<AdminBattleSetup>, JsonRejection>,
) -> Result<Json<Started>, ApiError> {
    let span = tracing::Span::current();
    let Json(setup) = body.map_err(|error| {
        span.record("output.outcome", "invalid_payload");
        ApiError::new(error.status(), "Send a valid battle setup as JSON.")
    })?;
    span.record("input.arena_type_id", setup.arena_type);
    span.record("input.round_length.seconds", setup.duration_seconds);
    span.record("input.players.count", setup.players.len());
    span.record("input.bots.count", setup.bots.len());
    span.record(
        "input.bots.connector_count",
        setup
            .bots
            .iter()
            .filter(|bot| bot.behavior == BotBehavior::Connector)
            .count(),
    );
    span.record(
        "input.players.custom_loadout_count",
        setup
            .players
            .iter()
            .filter(|player| player.loadout.is_some())
            .count(),
    );
    span.record(
        "input.players.tactical_unit_member_count",
        setup
            .players
            .iter()
            .filter(|player| player.tactical_unit.is_some())
            .count(),
    );
    span.record(
        "input.players.owned_override_count",
        setup
            .players
            .iter()
            .filter(|p| p.owned_overrides.is_some())
            .count(),
    );
    span.record("input.battle.parameters.count", setup.parameters.len());
    let requested = setup.players.len();
    let command = TrainingBattleSetup::try_from(setup.clone()).map_err(battle_error)?;
    if !setup.bots.is_empty()
        && let Some(budget) = budget
    {
        budget.extend();
    }
    let receipt = service(&state)?
        .start(command)
        .await
        .map_err(battle_error)?;
    span.record("output.battle.id", receipt.battle_id);
    span.record("output.players.handoff_count", receipt.players_handed_off);
    span.record(
        "output.outcome",
        if receipt.players_handed_off == requested {
            "launched"
        } else {
            "launched_partial"
        },
    );
    let BattleLaunchReceipt {
        battle_id,
        players_handed_off,
        map_name,
        player_names,
        connector_names,
    } = receipt;
    let snapshot = setup.snapshot(player_names, connector_names);
    let history_saved = state
        .library
        .record_start(admin.id, battle_id, map_name, snapshot)
        .await;
    span.record("output.history_saved", history_saved);
    Ok(Json(Started {
        battle_id,
        players_handed_off,
        history_saved,
    }))
}
