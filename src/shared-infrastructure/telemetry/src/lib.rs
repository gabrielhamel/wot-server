#![forbid(unsafe_code)]

mod otlp;
mod trace_context;

pub use otlp::Otlp;
pub use trace_context::{set_remote_trace_parent, traceparent};
