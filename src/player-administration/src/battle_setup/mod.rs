pub(crate) mod application;
mod domain;
mod infrastructure;
pub(crate) mod presentation;

pub(crate) fn battle_library(pool: sqlx::PgPool) -> application::BattleLibrary {
    application::BattleLibrary::new(infrastructure::PostgresBattleLibrary::new(pool))
}
