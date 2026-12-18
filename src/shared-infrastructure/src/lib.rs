#![forbid(unsafe_code)]

mod infrastructure;

pub use infrastructure::{http, observability, work};
pub use wot_mercury::*;
