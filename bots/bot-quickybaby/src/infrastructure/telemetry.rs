use anyhow::{Context, Result};
use tracing::level_filters::LevelFilter;
use tracing_subscriber::{filter::Targets, prelude::*};
use wot_platform::observability::Otlp;
use wot_resources::ResourceBundle;

pub(crate) fn initialize(resources: &ResourceBundle) -> Result<Option<Otlp>> {
    let (telemetry, error) = match Otlp::from_environment(
        crate::SERVICE_NAME,
        option_env!("WOT_SERVER_VERSION")
            .filter(|value| !value.is_empty())
            .unwrap_or(env!("CARGO_PKG_VERSION")),
        option_env!("WOT_GAME_VERSION"),
        || resources.game_version().map(str::to_owned),
    ) {
        Ok(telemetry) => (telemetry, None),
        Err(error) => (None, Some(error)),
    };
    let console = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_filter(LevelFilter::INFO);
    let traces = telemetry.as_ref().map(|telemetry| {
        tracing_opentelemetry::layer()
            .with_tracer(telemetry.tracer())
            .with_filter(Targets::new().with_target("bot_quickybaby", LevelFilter::DEBUG))
    });
    let logs = telemetry.as_ref().map(|telemetry| {
        opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge::new(telemetry.logger())
            .with_filter(Targets::new().with_target("bot_quickybaby", LevelFilter::INFO))
    });
    tracing_subscriber::registry()
        .with(console)
        .with(traces)
        .with(logs)
        .try_init()
        .context("Initialize QuickyBaby logging")?;
    if let Some(error) = error {
        tracing::warn!(%error, "OpenTelemetry export disabled");
    }
    Ok(telemetry)
}
