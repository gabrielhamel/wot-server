#![forbid(unsafe_code)]

mod resources;
mod suite;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use std::{env, path::PathBuf};

#[derive(Parser)]
#[command(about = "Prepare current EU game resources and run the native E2E suite")]
struct Options {
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
    #[command(subcommand)]
    command: Operation,
}

#[derive(Subcommand)]
enum Operation {
    /// Update the installed client and prepare its versioned resource bundle.
    Prepare {
        #[arg(long)]
        cache_root: PathBuf,
    },
    /// Run the native test suite with a temporary PostgreSQL container.
    Test {
        #[arg(long)]
        resources: PathBuf,
    },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let options = Options::parse();
    let workspace = options
        .workspace
        .canonicalize()
        .with_context(|| format!("Open server workspace {}", options.workspace.display()))?;
    ensure!(
        workspace.join("Cargo.toml").is_file(),
        "Missing Cargo.toml in {}",
        workspace.display()
    );
    match options.command {
        Operation::Prepare { cache_root } => {
            resources::prepare(&workspace, &env::current_dir()?.join(cache_root))
        }
        Operation::Test { resources } => {
            suite::run(&workspace, &env::current_dir()?.join(resources)).await
        }
    }
}
