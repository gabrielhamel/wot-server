#![forbid(unsafe_code)]

mod application;
mod battle_setup;
mod presentation;

pub mod contract;

pub mod postgres {
    pub fn battle_library(pool: sqlx::PgPool) -> super::contract::BattleLibrary {
        super::battle_setup::battle_library(pool)
    }

    pub fn migrations() -> &'static sqlx::migrate::Migrator {
        &sqlx::migrate!("./src/infrastructure/migrations")
    }
}
