//! Connector management contract shared by Player Sessions and external controllers.
#![forbid(unsafe_code)]

tonic::include_proto!("wot.bot.v1");

/// Maximum number of assigned seats on one connector stream.
pub const MAX_SEATS_PER_CONNECTOR: usize = 32;
