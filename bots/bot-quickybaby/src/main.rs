#![forbid(unsafe_code)]

use bot_quickybaby::Options;
use clap::Parser;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    Options::parse().run().await
}
