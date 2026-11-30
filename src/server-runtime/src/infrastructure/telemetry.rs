use anyhow::Result;
use std::{path::Path, time::Instant};

pub(crate) use wot_platform::observability::Otlp as Telemetry;

pub(super) fn from_environment(resource_dir: &Path) -> Result<Option<Telemetry>> {
    let telemetry = Telemetry::from_environment(
        "wot-server",
        option_env!("WOT_SERVER_VERSION")
            .filter(|value| !value.is_empty())
            .unwrap_or(env!("CARGO_PKG_VERSION")),
        option_env!("WOT_GAME_VERSION"),
        || {
            wot_resources::ResourceBundle::open(resource_dir)
                .ok()
                .and_then(|bundle| bundle.game_version().map(str::to_owned))
        },
    )?;
    if let Some(telemetry) = &telemetry {
        let started = Instant::now();
        telemetry
            .meter()
            .f64_observable_gauge("wot.server.uptime")
            .with_unit("s")
            .with_description("Seconds since the server started")
            .with_callback(move |gauge| gauge.observe(started.elapsed().as_secs_f64(), &[]))
            .build();
    }
    Ok(telemetry)
}
