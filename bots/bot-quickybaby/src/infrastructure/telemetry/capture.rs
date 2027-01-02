use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider, SpanData};
use tracing::{Dispatch, subscriber::DefaultGuard};
use tracing_subscriber::prelude::*;

pub(crate) struct TraceCapture {
    _subscription: DefaultGuard,
    _untraced: Dispatch,
    _provider: SdkTracerProvider,
    exporter: InMemorySpanExporter,
}

impl TraceCapture {
    pub(crate) fn finished_spans(&self) -> Vec<SpanData> {
        self.exporter.get_finished_spans().unwrap()
    }
}

pub(crate) fn trace_capture() -> TraceCapture {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("bot-quickybaby")));
    // Keep both dispatchers registered so an untraced thread cannot disable a shared callsite.
    let untraced = Dispatch::new(tracing::subscriber::NoSubscriber::default());
    TraceCapture {
        _subscription: tracing::subscriber::set_default(subscriber),
        _untraced: untraced,
        _provider: provider,
        exporter,
    }
}

pub(crate) fn attribute(span: &SpanData, name: &str) -> Option<String> {
    span.attributes
        .iter()
        .find(|kv| kv.key.as_str() == name)
        .map(|kv| kv.value.to_string())
}

#[test]
fn captures_a_shared_callsite_first_used_on_an_untraced_thread() {
    fn decide(entity: u32) {
        let _span = tracing::debug_span!("test.decide", input.entity_id = entity);
    }

    let capture = trace_capture();
    std::thread::spawn(|| decide(11)).join().unwrap();
    decide(13);

    let decisions: Vec<_> = capture
        .finished_spans()
        .iter()
        .filter(|span| span.name == "test.decide")
        .map(|span| attribute(span, "input.entity_id"))
        .collect();
    assert_eq!(decisions, [Some("13".to_owned())]);
}
