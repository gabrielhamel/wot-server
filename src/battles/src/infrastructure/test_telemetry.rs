use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider, SpanData};
use tracing::{Dispatch, subscriber::DefaultGuard};
use tracing_subscriber::prelude::*;
use wot_screenplay::Actor;

pub(super) struct TraceCapture {
    _subscription: DefaultGuard,
    _untraced: Dispatch,
    provider: SdkTracerProvider,
    exporter: InMemorySpanExporter,
}

pub(super) fn telemetry_analyst(scope: &'static str) -> Actor<TraceCapture> {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer(scope)));
    // Shared callsites must check the current thread even if an untraced test runs first.
    let untraced = Dispatch::new(tracing::subscriber::NoSubscriber::default());
    Actor::named("Telemetry analyst").who_can(TraceCapture {
        _subscription: tracing::subscriber::set_default(subscriber),
        _untraced: untraced,
        provider,
        exporter,
    })
}

pub(super) fn finished_spans(capture: &TraceCapture) -> Vec<SpanData> {
    capture.provider.force_flush().unwrap();
    capture.exporter.get_finished_spans().unwrap()
}

#[test]
fn releasing_pending_delivery_exports_its_command_parent() {
    let analyst = telemetry_analyst("queued-delivery");
    let pending =
        tracing::info_span!("game.command").in_scope(|| tracing::info_span!("battle.delivery"));
    assert!(analyst.asks(finished_spans).is_empty());

    drop(pending);
    let spans = analyst.asks(finished_spans);
    let command = spans
        .iter()
        .find(|span| span.name == "game.command")
        .unwrap();
    let delivery = spans
        .iter()
        .find(|span| span.name == "battle.delivery")
        .unwrap();
    assert_eq!(delivery.parent_span_id, command.span_context.span_id());
    assert_eq!(
        delivery.span_context.trace_id(),
        command.span_context.trace_id()
    );
}
