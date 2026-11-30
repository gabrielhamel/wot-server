#![forbid(unsafe_code)]

mod controller;
mod session;

use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use wot_resources::ResourceBundle;

#[derive(Parser)]
#[command(version, about = "Run the standalone QuickyBaby battle bot connector")]
struct Options {
    #[arg(long, default_value = "http://127.0.0.1:20018")]
    endpoint: String,

    #[arg(long, default_value = "QuickyBaby")]
    name: String,

    #[arg(long, default_value = "resources")]
    resource_dir: PathBuf,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let options = Options::parse();
    let resources = ResourceBundle::open(&options.resource_dir)?;
    tokio::select! {
        result = session::run(options.endpoint, options.name, resources) => result,
        result = tokio::signal::ctrl_c() => Ok(result?),
    }
}
