#![forbid(unsafe_code)]

//! A single native Mercury participant per client session. Events are local
//! observations derived from received packets. No controller protocol is used.
mod application;
mod domain;
mod infrastructure;
mod loadout;
mod native;
mod nrl;

pub use native::{MethodCall, NativeBundle, NativeElement, NativeProperty, Value};
pub use nrl::{NrlChange, NrlEvent};

pub use application::{Client, Login};
pub use domain::*;
