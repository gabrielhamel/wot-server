use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider, SpanData};
use tracing_subscriber::prelude::*;
use wot_screenplay::Actor;

pub(super) struct TraceCapture {
    provider: SdkTracerProvider,
    exporter: InMemorySpanExporter,
}

pub(super) fn telemetry_analyst() -> Actor<TraceCapture> {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    Actor::named("Telemetry analyst").who_can(TraceCapture { provider, exporter })
}

pub(super) fn listen_for(
    scope: &'static str,
) -> impl FnOnce(&mut TraceCapture) -> tracing::Dispatch {
    move |capture| {
        let tracer = capture.provider.tracer(scope);
        tracing::Dispatch::new(
            tracing_subscriber::registry().with(tracing_opentelemetry::layer().with_tracer(tracer)),
        )
    }
}

pub(super) fn flush(capture: &mut TraceCapture) {
    capture.provider.force_flush().unwrap();
}

pub(super) fn finished_spans(capture: &TraceCapture) -> Vec<SpanData> {
    capture.exporter.get_finished_spans().unwrap()
}
