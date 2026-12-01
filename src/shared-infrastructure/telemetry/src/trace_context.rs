use std::collections::HashMap;

use opentelemetry::{propagation::TextMapPropagator, trace::TraceContextExt};
use opentelemetry_sdk::propagation::TraceContextPropagator;
use tracing::Span;
use tracing_opentelemetry::OpenTelemetrySpanExt;

pub fn traceparent(span: &Span) -> Option<String> {
    let mut headers = HashMap::new();
    TraceContextPropagator::new().inject_context(&span.context(), &mut headers);
    headers.remove("traceparent")
}

pub fn set_remote_trace_parent(span: &Span, value: &str) {
    if value.len() != 55 {
        return;
    }
    let parent = TraceContextPropagator::new().extract(&HashMap::from([(
        "traceparent".to_owned(),
        value.to_owned(),
    )]));
    let context = parent.span();
    if context.span_context().is_valid() && context.span_context().is_sampled() {
        let _ = span.set_parent(parent.clone());
    }
}
