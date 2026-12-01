use anyhow::{Context, Result};
use opentelemetry::{KeyValue, metrics::MeterProvider, trace::TracerProvider};
use opentelemetry_sdk::{
    Resource, logs::SdkLoggerProvider, metrics::SdkMeterProvider, trace::SdkTracerProvider,
};
use std::env;

pub struct Otlp {
    service: &'static str,
    logger: SdkLoggerProvider,
    tracer: SdkTracerProvider,
    meter: SdkMeterProvider,
}

impl Otlp {
    pub fn from_environment(
        service: &'static str,
        version: &str,
        build_version: Option<&str>,
        game_version: impl FnOnce() -> Option<String>,
    ) -> Result<Option<Self>> {
        match env::var("OTEL_EXPORTER_OTLP_ENDPOINT") {
            Ok(endpoint) if !endpoint.is_empty() => {
                Self::new(service, version, build_version, game_version()).map(Some)
            }
            Ok(_) | Err(env::VarError::NotPresent) => Ok(None),
            Err(error) => Err(error).context("Read OTEL_EXPORTER_OTLP_ENDPOINT"),
        }
    }

    fn new(
        service: &'static str,
        version: &str,
        build_version: Option<&str>,
        game_version: Option<String>,
    ) -> Result<Self> {
        // Let the SDK resolve the common endpoint, per-signal paths, headers, and timeouts.
        let logs = opentelemetry_otlp::LogExporter::builder()
            .with_http()
            .build()
            .context("Configure OTLP logs")?;
        let traces = opentelemetry_otlp::SpanExporter::builder()
            .with_http()
            .build()
            .context("Configure OTLP traces")?;
        let metrics = opentelemetry_otlp::MetricExporter::builder()
            .with_http()
            .build()
            .context("Configure OTLP metrics")?;

        let name = env::var("OTEL_SERVICE_NAME")
            .ok()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| service.into());
        let mut resource = Resource::builder()
            .with_service_name(name)
            .with_attribute(KeyValue::new("service.version", version.to_owned()));
        if let Some(version) = build_version.filter(|value| !value.is_empty()) {
            resource = resource
                .with_attribute(KeyValue::new("wot.game.build_version", version.to_owned()));
        }
        if let Some(version) = game_version {
            resource = resource.with_attribute(KeyValue::new("wot.game.version", version));
        }
        let resource = resource.build();
        let logger = SdkLoggerProvider::builder()
            .with_resource(resource.clone())
            .with_batch_exporter(logs)
            .build();
        let tracer = SdkTracerProvider::builder()
            .with_resource(resource.clone())
            .with_batch_exporter(traces)
            .build();
        let meter = SdkMeterProvider::builder()
            .with_resource(resource)
            .with_periodic_exporter(metrics)
            .build();

        Ok(Self {
            service,
            logger,
            tracer,
            meter,
        })
    }

    pub fn tracer(&self) -> opentelemetry_sdk::trace::SdkTracer {
        self.tracer.tracer(self.service)
    }

    pub fn logger(&self) -> &SdkLoggerProvider {
        &self.logger
    }

    pub fn meter(&self) -> opentelemetry::metrics::Meter {
        self.meter.meter(self.service)
    }

    pub fn shutdown(self) {
        for (signal, result) in [
            ("logs", self.logger.shutdown()),
            ("traces", self.tracer.shutdown()),
            ("metrics", self.meter.shutdown()),
        ] {
            if let Err(error) = result {
                tracing::warn!(signal, %error, "OpenTelemetry shutdown failed");
            }
        }
    }
}
