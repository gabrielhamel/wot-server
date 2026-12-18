#![forbid(unsafe_code)]

use bot_skill4ltu::{
    SERVICE_NAME,
    infrastructure::{model::Model, session, telemetry},
};
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Run the Skill4ltu driving connector")]
struct Options {
    #[arg(long, default_value = "http://127.0.0.1:20018")]
    endpoint: String,
    #[arg(long)]
    model: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Options::parse();
    let model = Model::load(&args.model)?;
    let telemetry = telemetry::initialize()?;
    let meter = telemetry
        .as_ref()
        .map_or_else(|| opentelemetry::global::meter(SERVICE_NAME), |t| t.meter());
    let result = tokio::select! {
        result = session::run(args.endpoint, model, meter) => result,
        signal = tokio::signal::ctrl_c() => signal.map_err(Into::into),
    };
    if let Some(t) = telemetry {
        t.shutdown();
    }
    result
}
