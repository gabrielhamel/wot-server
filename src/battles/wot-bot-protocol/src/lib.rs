//! Versioned wire contract shared by Battles and external bot clients.
#![forbid(unsafe_code)]

tonic::include_proto!("wot.bot.v1");

/// Maximum number of assigned seats on one connector stream.
pub const MAX_SEATS_PER_CONNECTOR: usize = 32;
