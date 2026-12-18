use anyhow::{Context, Result};
use tracing::level_filters::LevelFilter;
use tracing_subscriber::{filter::Targets, prelude::*};
use wot_telemetry::Otlp;

pub fn initialize() -> Result<Option<Otlp>> {
    let (telemetry, error) = match Otlp::from_environment(
        crate::SERVICE_NAME,
        option_env!("WOT_SERVER_VERSION")
            .filter(|value| !value.is_empty())
            .unwrap_or(env!("CARGO_PKG_VERSION")),
        option_env!("WOT_GAME_VERSION"),
        || None,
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
            .with_filter(export_targets(LevelFilter::DEBUG))
    });
    let logs = telemetry.as_ref().map(|telemetry| {
        opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge::new(telemetry.logger())
            .with_filter(export_targets(LevelFilter::INFO))
    });
    tracing_subscriber::registry()
        .with(console)
        .with(traces)
        .with(logs)
        .try_init()
        .context("Initialize Skill4ltu logging")?;
    if let Some(error) = error {
        tracing::warn!(%error, "OpenTelemetry export disabled");
    }
    Ok(telemetry)
}

fn export_targets(bot_level: LevelFilter) -> Targets {
    Targets::new()
        .with_target("bot_skill4ltu", bot_level)
        .with_target("wot_telemetry", LevelFilter::INFO)
}
