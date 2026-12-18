//! Binary formats shared by the Player Sessions and Accounts infrastructure.

pub use wot_resources::{gettext, pxml};
pub mod pickle;
pub(crate) mod util;

pub use util::io::{WgReadExt, WgWriteExt};
