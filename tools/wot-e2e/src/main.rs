#![forbid(unsafe_code)]

mod resources;
mod suite;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use std::{env, path::PathBuf};

#[derive(Parser)]
#[command(
    about = "Prepare current EU game resources and run native integration and end-to-end tests"
)]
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
    /// Run the selected tests with a temporary PostgreSQL container when needed.
    Test {
        #[arg(long, value_enum, default_value = "all")]
        suite: suite::Suite,
        /// Extracted EU bundle. Optional for the database suite.
        #[arg(long)]
        resources: Option<PathBuf>,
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
        Operation::Test { suite, resources } => {
            let cwd = env::current_dir()?;
            let resources = resources.map(|path| cwd.join(path));
            suite::run(&workspace, suite, resources.as_deref()).await
        }
    }
}
