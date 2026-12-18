#![forbid(unsafe_code)]

mod application;
pub mod domain;
pub mod infrastructure;
pub const SERVICE_NAME: &str = "wot-bot-skill4ltu";

pub use application::Policy;
