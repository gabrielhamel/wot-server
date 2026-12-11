use super::{AdminState, RequestSpan, access::lookup_session, players::ApiError};
use axum::{
    Extension, Json,
    extract::{Path, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use wot_accounts::contract::{
    AccountNotFound, AccountView, CosmeticGrantEntry, GarageInspection, GrantCurrency, GrantError,
    GrantOperationId, PlayerGarage, PlayerGrant, ProgressionError, SpecialRecruitGrantEntry,
    VehicleCatalogEntry,
};
use wot_player_sessions::contract::{GrantDelivery, GrantRequestError};
use wot_shared_kernel::AccountId;

#[derive(Serialize)]
pub(super) struct CosmeticGrantRecord {
    id: u16,
    name: String,
    max_owned: Option<u32>,
}

#[derive(Serialize)]
pub(super) struct DepotGrantRecord {
    id: i32,
    name: String,
}

#[derive(Serialize)]
pub(crate) struct VehicleRecord {
    id: i32,
    key: String,
    name: String,
    tier: Option<i64>,
}

impl From<VehicleCatalogEntry<'_>> for VehicleRecord {
    fn from(entry: VehicleCatalogEntry<'_>) -> Self {
        Self {
            id: entry.id,
            key: entry.key.to_owned(),
            name: entry.name.to_owned(),
            tier: entry.tier,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum GrantBody {
    Currency { currency: Currency, amount: i64 },
    Vehicle { vehicle: i32 },
    CrewBook { id: i32, count: u32 },
    ImprovedEquipment { id: i32, count: u32 },
    BountyEquipment { id: i32, count: u32 },
    ExperimentalEquipment { id: i32, count: u32 },
    Attachment { id: u16, count: u32 },
    Style2d { id: u16, count: u32 },
    Style3d { id: u16, count: u32 },
    CrewSkin { id: u16, count: u32 },
    SpecialRecruit { id: i32 },
    StatTracker { vehicle: i64, id: u16, count: u32 },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Currency {
    Credits,
    Gold,
    Bonds,
    FreeXp,
    EquipmentComponents,
}

#[derive(Serialize)]
pub(super) struct GrantResponse {
    garage: GarageInspection,
    delivery: &'static str,
    committed_revision: String,
}

fn player_id(id: &str) -> Result<i64, ApiError> {
    id.parse::<i64>()
        .ok()
        .and_then(AccountId::new)
        .map(AccountId::get)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "Player not found."))
}

#[tracing::instrument(name = "admin.garage.show", skip_all, fields(ddd.bounded_context.name = "player_administration", input.id.bytes = id.len()), err)]
pub(super) async fn show(
    State(state): State<AdminState>,
    Extension(RequestSpan(request_span)): Extension<RequestSpan>,
    Path(id): Path<String>,
) -> Result<Json<GarageInspection>, ApiError> {
    let id = player_id(&id)?;
    request_span.record("input.account_id", id);
    let snapshot = read_garage(&state, id).await?;
    Ok(Json(state.catalog.inspect(snapshot)))
}

async fn read_garage(state: &AdminState, id: i64) -> Result<AccountView, ApiError> {
    state.garage_accounts.snapshot(id).await.map_err(|error| {
        if error.is::<AccountNotFound>() {
            ApiError::new(StatusCode::NOT_FOUND, "Player not found.")
        } else {
            ApiError::internal(error)
        }
    })
}

#[tracing::instrument(name = "web_panel.garage.show_own", skip_all, fields(ddd.bounded_context.name = "player_administration", input.operation = "read_own_garage", user.id = tracing::field::Empty, output.vehicle_count = tracing::field::Empty), err)]
pub(super) async fn show_own(
    State(state): State<AdminState>,
    headers: HeaderMap,
) -> Result<Json<PlayerGarage>, ApiError> {
    let player = lookup_session(&state, &headers)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "Sign in to view your garage."))?;
    let span = tracing::Span::current();
    span.record("user.id", player.id);
    let snapshot = read_garage(&state, player.id).await?;
    let garage = state.catalog.player_garage(snapshot);
    span.record("output.vehicle_count", garage.vehicle_count());
    Ok(Json(garage))
}

#[tracing::instrument(name = "admin.garage.catalog", skip_all, fields(ddd.bounded_context.name = "player_administration", input.collection = "vehicles"))]
pub(super) async fn catalog(State(state): State<AdminState>) -> Json<Vec<VehicleRecord>> {
    let mut vehicles: Vec<_> = state
        .catalog
        .grantable_vehicles()
        .map(VehicleRecord::from)
        .collect();
    vehicles.sort_unstable_by(|a, b| a.name.cmp(&b.name).then_with(|| a.key.cmp(&b.key)));
    Json(vehicles)
}

#[tracing::instrument(name = "admin.garage.catalog", skip_all, fields(ddd.bounded_context.name = "player_administration", input.collection = "styles_2d", output.items.count = tracing::field::Empty))]
pub(super) async fn style_2d_catalog(
    State(state): State<AdminState>,
) -> Json<Vec<CosmeticGrantRecord>> {
    cosmetic_grant_catalog(state.catalog.grantable_styles_2d())
}

#[tracing::instrument(name = "admin.garage.catalog", skip_all, fields(ddd.bounded_context.name = "player_administration", input.collection = "styles_3d", output.items.count = tracing::field::Empty))]
pub(super) async fn style_3d_catalog(
    State(state): State<AdminState>,
) -> Json<Vec<CosmeticGrantRecord>> {
    cosmetic_grant_catalog(state.catalog.grantable_styles_3d())
}

#[tracing::instrument(name = "admin.garage.catalog", skip_all, fields(ddd.bounded_context.name = "player_administration", input.collection = "crew_skins", output.items.count = tracing::field::Empty))]
pub(super) async fn crew_skin_catalog(
    State(state): State<AdminState>,
) -> Json<Vec<CosmeticGrantRecord>> {
    cosmetic_grant_catalog(state.catalog.grantable_crew_skins())
}

#[tracing::instrument(name = "admin.garage.catalog", skip_all, fields(ddd.bounded_context.name = "player_administration", input.collection = "special_recruits", output.items.count = tracing::field::Empty))]
pub(super) async fn special_recruit_catalog(
    State(state): State<AdminState>,
) -> Json<Vec<SpecialRecruitGrantEntry>> {
    let recruits = state.catalog.grantable_special_recruits();
    tracing::Span::current().record("output.items.count", recruits.len());
    Json(recruits)
}

#[tracing::instrument(
    name = "admin.garage.catalog",
    skip_all,
    fields(ddd.bounded_context.name = "player_administration", input.collection = "attachments", output.items.count = tracing::field::Empty)
)]
pub(super) async fn attachment_catalog(
    State(state): State<AdminState>,
) -> Json<Vec<CosmeticGrantRecord>> {
    cosmetic_grant_catalog(state.catalog.grantable_attachments())
}

#[tracing::instrument(
    name = "admin.garage.catalog",
    skip_all,
    fields(ddd.bounded_context.name = "player_administration", input.collection = "stat_trackers", output.items.count = tracing::field::Empty)
)]
pub(super) async fn stat_tracker_catalog(
    State(state): State<AdminState>,
) -> Json<Vec<CosmeticGrantRecord>> {
    cosmetic_grant_catalog(state.catalog.grantable_stat_trackers())
}

#[tracing::instrument(
    name = "admin.garage.catalog",
    skip_all,
    fields(ddd.bounded_context.name = "player_administration", input.collection = "crew_books", output.items.count = tracing::field::Empty)
)]
pub(super) async fn crew_book_catalog(
    State(state): State<AdminState>,
) -> Json<Vec<DepotGrantRecord>> {
    depot_grant_catalog(state.catalog.grantable_crew_books())
}

#[tracing::instrument(
    name = "admin.garage.catalog",
    skip_all,
    fields(ddd.bounded_context.name = "player_administration", input.collection = "experimental_equipment", output.items.count = tracing::field::Empty)
)]
pub(super) async fn experimental_equipment_catalog(
    State(state): State<AdminState>,
) -> Json<Vec<DepotGrantRecord>> {
    depot_grant_catalog(state.catalog.grantable_experimental_equipment())
}

#[tracing::instrument(
    name = "admin.garage.catalog",
    skip_all,
    fields(ddd.bounded_context.name = "player_administration", input.collection = "bounty_equipment", output.items.count = tracing::field::Empty)
)]
pub(super) async fn bounty_equipment_catalog(
    State(state): State<AdminState>,
) -> Json<Vec<DepotGrantRecord>> {
    depot_grant_catalog(state.catalog.grantable_bounty_equipment())
}

#[tracing::instrument(
    name = "admin.garage.catalog",
    skip_all,
    fields(ddd.bounded_context.name = "player_administration", input.collection = "improved_equipment", output.items.count = tracing::field::Empty)
)]
pub(super) async fn improved_equipment_catalog(
    State(state): State<AdminState>,
) -> Json<Vec<DepotGrantRecord>> {
    depot_grant_catalog(state.catalog.grantable_improved_equipment())
}

fn depot_grant_catalog<'a>(
    entries: impl Iterator<Item = (i32, &'a str)>,
) -> Json<Vec<DepotGrantRecord>> {
    let mut items: Vec<_> = entries
        .map(|(id, name)| DepotGrantRecord {
            id,
            name: name.to_owned(),
        })
        .collect();
    items.sort_unstable_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    tracing::Span::current().record("output.items.count", items.len());
    Json(items)
}

fn cosmetic_grant_catalog<'a>(
    entries: impl Iterator<Item = CosmeticGrantEntry<'a>>,
) -> Json<Vec<CosmeticGrantRecord>> {
    let mut items: Vec<_> = entries
        .map(|entry| CosmeticGrantRecord {
            id: entry.id,
            name: entry.name.to_owned(),
            max_owned: entry.max_owned,
        })
        .collect();
    items.sort_unstable_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    tracing::Span::current().record("output.items.count", items.len());
    Json(items)
}

#[tracing::instrument(name = "admin.garage.grant", skip_all, fields(ddd.bounded_context.name = "player_administration", input.id.bytes = id.len(), input.grant = tracing::field::Empty, output.delivery = tracing::field::Empty, output.revision = tracing::field::Empty), err)]
pub(super) async fn grant(
    State(state): State<AdminState>,
    Extension(RequestSpan(request_span)): Extension<RequestSpan>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Json<GrantBody>, JsonRejection>,
) -> Result<Json<GrantResponse>, ApiError> {
    let id = player_id(&id)?;
    let mut keys = headers.get_all("Idempotency-Key").iter();
    let operation = keys
        .next()
        .map(|key| {
            key.to_str()
                .ok()
                .and_then(GrantOperationId::parse)
                .filter(|_| keys.next().is_none())
                .ok_or_else(|| {
                    ApiError::new(
                        StatusCode::BAD_REQUEST,
                        "Send one valid Idempotency-Key for the grant.",
                    )
                })
        })
        .transpose()?;
    request_span.record("input.account_id", id);
    let Json(body) = body.map_err(|error| {
        ApiError::new(
            error.status(),
            match error.status() {
                StatusCode::PAYLOAD_TOO_LARGE => "The grant request exceeds 8 KiB.",
                StatusCode::UNSUPPORTED_MEDIA_TYPE => "Send the grant request as application/json.",
                _ => "Send a valid grant request.",
            },
        )
    })?;
    let grant = match body {
        GrantBody::Currency { currency, amount } => {
            let (currency, name) = match currency {
                Currency::Credits => (GrantCurrency::Credits, "credits"),
                Currency::Gold => (GrantCurrency::Gold, "gold"),
                Currency::Bonds => (GrantCurrency::Bonds, "bonds"),
                Currency::FreeXp => (GrantCurrency::FreeXp, "free_xp"),
                Currency::EquipmentComponents => {
                    (GrantCurrency::EquipmentComponents, "equipment_components")
                }
            };
            request_span.record("input.grant.kind", "currency");
            request_span.record("input.grant.currency", name);
            request_span.record("input.amount", amount);
            PlayerGrant::Currency { currency, amount }
        }
        GrantBody::CrewBook { id, count } => {
            request_span.record("input.grant.kind", "crew_book");
            request_span.record("input.item", id);
            request_span.record("input.count", count);
            PlayerGrant::CrewBook { id, count }
        }
        GrantBody::BountyEquipment { id, count } => {
            request_span.record("input.grant.kind", "bounty_equipment");
            request_span.record("input.item", id);
            request_span.record("input.count", count);
            PlayerGrant::BountyEquipment { id, count }
        }
        GrantBody::ImprovedEquipment { id, count } => {
            request_span.record("input.grant.kind", "improved_equipment");
            request_span.record("input.item", id);
            request_span.record("input.count", count);
            PlayerGrant::ImprovedEquipment { id, count }
        }
        GrantBody::ExperimentalEquipment { id, count } => {
            request_span.record("input.grant.kind", "experimental_equipment");
            request_span.record("input.item", id);
            request_span.record("input.count", count);
            PlayerGrant::ExperimentalEquipment { id, count }
        }
        GrantBody::Style2d { id, count } => {
            request_span.record("input.grant.kind", "style2d");
            request_span.record("input.item", id);
            request_span.record("input.count", count);
            PlayerGrant::Style2d { id, count }
        }
        GrantBody::Style3d { id, count } => {
            request_span.record("input.grant.kind", "style3d");
            request_span.record("input.item", id);
            request_span.record("input.count", count);
            PlayerGrant::Style3d { id, count }
        }
        GrantBody::CrewSkin { id, count } => {
            request_span.record("input.grant.kind", "crew_skin");
            request_span.record("input.item", id);
            request_span.record("input.count", count);
            PlayerGrant::CrewSkin { id, count }
        }
        GrantBody::SpecialRecruit { id } => {
            request_span.record("input.grant.kind", "special_recruit");
            request_span.record("input.item", id);
            PlayerGrant::SpecialRecruit { id }
        }
        GrantBody::Attachment { id, count } => {
            request_span.record("input.grant.kind", "attachment");
            request_span.record("input.attachment_id", id);
            request_span.record("input.amount", count);
            PlayerGrant::Attachment { id, count }
        }
        GrantBody::StatTracker { vehicle, id, count } => {
            request_span.record("input.grant.kind", "stat_tracker");
            request_span.record("input.inventory_id", vehicle);
            request_span.record("input.stat_tracker_id", id);
            request_span.record("input.amount", count);
            PlayerGrant::StatTracker { vehicle, id, count }
        }
        GrantBody::Vehicle { vehicle } => {
            request_span.record("input.grant.kind", "vehicle");
            request_span.record("input.vehicle_type", vehicle);
            PlayerGrant::Vehicle { vehicle }
        }
    };
    tracing::Span::current().record("input.grant", tracing::field::debug(grant));
    let (snapshot, delivery) = match operation {
        Some(operation) => state.grants.grant_once(id, operation, grant).await,
        None => state.grants.grant(id, grant).await,
    }
    .map_err(grant_error)?;
    let (delivery, revision) = match delivery {
        GrantDelivery::QueuedForGarage => ("queued_for_garage", snapshot.revision()),
        GrantDelivery::OnNextSync => ("on_next_sync", snapshot.revision()),
        GrantDelivery::AlreadyApplied { committed_revision } => {
            ("already_applied", committed_revision)
        }
    };
    let span = tracing::Span::current();
    span.record("output.delivery", delivery);
    span.record("output.revision", revision);
    Ok(Json(GrantResponse {
        garage: state.catalog.inspect(snapshot),
        delivery,
        committed_revision: revision.to_string(),
    }))
}

fn grant_error(error: GrantRequestError) -> ApiError {
    let message = error.to_string();
    let (status, message) = match error {
        GrantRequestError::NotFound => (StatusCode::NOT_FOUND, message.as_str()),
        GrantRequestError::Busy | GrantRequestError::OperationConflict => {
            (StatusCode::CONFLICT, message.as_str())
        }
        GrantRequestError::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, message.as_str()),
        GrantRequestError::Internal(error) => return ApiError::internal(error),
        GrantRequestError::Rejected(GrantError::Vehicle(vehicle)) => match vehicle {
            ProgressionError::VehicleNotFound => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "Select a tank eligible for Random Battles.",
            ),
            ProgressionError::VehicleAlreadyOwned => {
                (StatusCode::CONFLICT, "The player already owns this tank.")
            }
            ProgressionError::NoFreeSlot => (
                StatusCode::CONFLICT,
                "The player's garage has no free slot.",
            ),
            ProgressionError::NoFreeBerth => (
                StatusCode::CONFLICT,
                "The account has reached its crew capacity.",
            ),
            ProgressionError::CatalogUnavailable => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "The installed catalog cannot provision this tank.",
            ),
            _ => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "This grant could not be applied to the player.",
            ),
        },
        GrantRequestError::Rejected(GrantError::SpecialRecruitOwned) => {
            (StatusCode::CONFLICT, message.as_str())
        }
        GrantRequestError::Rejected(_) => (StatusCode::UNPROCESSABLE_ENTITY, message.as_str()),
    };
    ApiError::new(status, message)
}
