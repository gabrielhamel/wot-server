#![forbid(unsafe_code)]

mod application;
mod domain;
mod infrastructure;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;
use opentelemetry::metrics::Meter;
use wot_resources::ResourceBundle;

use application::Metrics;
use infrastructure::{session, telemetry};

const SERVICE_NAME: &str = "wot-bot-quickybaby";

#[derive(Parser)]
#[command(version, about = "Run the standalone QuickyBaby battle bot connector")]
pub struct Options {
    #[arg(long, default_value = "http://127.0.0.1:20018")]
    endpoint: String,

    #[arg(long, default_value = "QuickyBaby")]
    name: String,

    /// Extracted resource bundle (defaults to resources/ beside the executable).
    #[arg(long)]
    resource_dir: Option<PathBuf>,

    #[command(flatten)]
    settings: infrastructure::configuration::SettingsArgs,
}

impl Options {
    async fn connect(self, resources: ResourceBundle, meter: Meter) -> Result<()> {
        session::run(
            self.endpoint,
            self.name,
            resources,
            self.settings.into(),
            Metrics::new(&meter),
        )
        .await
    }

    pub async fn run(self) -> Result<()> {
        let shutdown = shutdown_signal()?;
        let directory = match &self.resource_dir {
            Some(directory) => directory.clone(),
            None => std::env::current_exe()
                .context("Locate the QuickyBaby executable")?
                .with_file_name("resources"),
        };
        let resources = ResourceBundle::open(&directory)?;
        let telemetry = telemetry::initialize(&resources)?;
        let meter = telemetry.as_ref().map_or_else(
            || opentelemetry::global::meter(SERVICE_NAME),
            |telemetry| telemetry.meter(),
        );
        let result = tokio::select! {
            result = self.connect(resources, meter) => result,
            result = shutdown => result.map_err(Into::into),
        };
        if let Some(telemetry) = telemetry {
            telemetry.shutdown();
        }
        result
    }
}

#[cfg(unix)]
fn shutdown_signal() -> std::io::Result<impl Future<Output = std::io::Result<()>>> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => Ok(()),
            _ = terminate.recv() => Ok(()),
        }
    })
}

#[cfg(not(unix))]
fn shutdown_signal() -> std::io::Result<impl Future<Output = std::io::Result<()>>> {
    Ok(tokio::signal::ctrl_c())
}
