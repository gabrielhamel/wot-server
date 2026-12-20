use super::{ApiError, BattleSetupState};
use crate::battle_setup::{
    application::SaveResult,
    domain::{BattleSetup, Collection, Page},
};
use axum::{
    Extension, Json, Router,
    extract::{
        DefaultBodyLimit, Path, Query, State, rejection::JsonRejection, rejection::QueryRejection,
    },
    http::StatusCode,
    routing::get,
};
use serde::{Deserialize, Serialize};
use wot_accounts::contract::PlayerAccount;

pub(crate) fn routes() -> Router<BattleSetupState> {
    Router::new()
        .route(
            "/battles/saved",
            get(list).post(save).layer(Extension(Collection::Saved)),
        )
        .route(
            "/battles/saved/{id}",
            get(load).layer(Extension(Collection::Saved)),
        )
        .route(
            "/battles/history",
            get(list).layer(Extension(Collection::History)),
        )
        .route(
            "/battles/history/{id}",
            get(load).layer(Extension(Collection::History)),
        )
        .layer(DefaultBodyLimit::max(64 * 1024))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    name: String,
    map_name: String,
    setup: BattleSetup,
}

#[derive(Serialize)]
struct Created {
    id: String,
}

fn library_error(_: anyhow::Error) -> ApiError {
    let span = tracing::Span::current();
    span.record("output.outcome", "failed");
    span.record("otel.status_code", "ERROR");
    tracing::error!("Battle library operation failed");
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The battle library is unavailable.",
    )
}

#[tracing::instrument(name = "admin.save_battle_setup", skip_all, fields(
    ddd.bounded_context.name = "player_administration", user.id = admin.id,
    input.arena_type_id = tracing::field::Empty, input.players.count = tracing::field::Empty,
    input.bots.count = tracing::field::Empty, output.setup.id = tracing::field::Empty,
    output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
))]
async fn save(
    State(state): State<BattleSetupState>,
    Extension(admin): Extension<PlayerAccount>,
    body: Result<Json<Save>, JsonRejection>,
) -> Result<(StatusCode, Json<Created>), ApiError> {
    let span = tracing::Span::current();
    let Json(save) = body.map_err(|error| {
        span.record("output.outcome", "invalid_payload");
        ApiError::new(error.status(), "Send a valid named setup as JSON.")
    })?;
    span.record("input.arena_type_id", save.setup.arena_type);
    span.record("input.players.count", save.setup.players.len());
    span.record("input.bots.count", save.setup.bots.len());
    match state
        .library
        .save(admin.id, &save.name, &save.map_name, save.setup)
        .await
        .map_err(library_error)?
    {
        SaveResult::Saved(id) => {
            span.record("output.setup.id", id);
            span.record("output.outcome", "saved");
            Ok((StatusCode::CREATED, Json(Created { id: id.to_string() })))
        }
        SaveResult::Conflict => {
            span.record("output.outcome", "conflict");
            Err(ApiError::new(
                StatusCode::CONFLICT,
                "A setup with this name already exists. Choose another name.",
            ))
        }
        SaveResult::Invalid(message) => {
            span.record("output.outcome", "invalid_setup");
            Err(ApiError::new(StatusCode::BAD_REQUEST, message))
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pagination {
    page: Option<std::num::NonZeroU32>,
}

#[tracing::instrument(name = "admin.list_battle_setups", skip_all, fields(
    ddd.bounded_context.name = "player_administration", user.id = admin.id,
    input.collection = collection.label(), input.page = tracing::field::Empty,
    output.setups.count = tracing::field::Empty, output.setups.total = tracing::field::Empty,
    output.outcome = tracing::field::Empty,
    otel.status_code = tracing::field::Empty,
))]
async fn list(
    State(state): State<BattleSetupState>,
    Extension(admin): Extension<PlayerAccount>,
    Extension(collection): Extension<Collection>,
    query: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Page>, ApiError> {
    let span = tracing::Span::current();
    let Query(query) = query.map_err(|_| {
        span.record("output.outcome", "invalid_page");
        ApiError::new(StatusCode::BAD_REQUEST, "Use a positive page number.")
    })?;
    let page = query.page.map_or(1, |number| number.get());
    span.record("input.page", page);
    let result = state
        .library
        .list(admin.id, collection, page)
        .await
        .map_err(library_error)?;
    span.record("output.setups.count", result.data.len());
    span.record("output.setups.total", result.total);
    span.record("output.outcome", "listed");
    Ok(Json(result))
}

#[tracing::instrument(name = "admin.load_battle_setup", skip_all, fields(
    ddd.bounded_context.name = "player_administration", user.id = admin.id,
    input.collection = collection.label(), input.setup.id = id,
    output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
))]
async fn load(
    State(state): State<BattleSetupState>,
    Extension(admin): Extension<PlayerAccount>,
    Extension(collection): Extension<Collection>,
    Path(id): Path<i64>,
) -> Result<Json<BattleSetup>, ApiError> {
    let span = tracing::Span::current();
    let setup = state
        .library
        .load(admin.id, collection, id)
        .await
        .map_err(library_error)?
        .ok_or_else(|| {
            span.record("output.outcome", "not_found");
            ApiError::new(StatusCode::NOT_FOUND, "This battle setup is unavailable.")
        })?;
    span.record("output.outcome", "loaded");
    Ok(Json(setup))
}
