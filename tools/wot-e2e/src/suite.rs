mod build;

use anyhow::{Context, Result, bail, ensure};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    process::Stdio,
    time::Duration,
};
use tempfile::TempDir;
use tokio::process::Command;

const POSTGRES_IMAGE: &str = "docker.io/library/postgres:18@sha256:e3d24f6906d0760bf4da0dae872415391ededefad23fd471c47dc53b0ddf3c42";

#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
pub enum Suite {
    /// Run all native test groups, sharing build artifacts and PostgreSQL.
    All,
    /// Catalog, client, bot and battle integrations using the extracted bundle.
    Resources,
    /// Persistence, concurrency and database telemetry with PostgreSQL alone.
    Database,
    /// Authenticated HTTP and gateway integration with controlled failures.
    Services,
    /// Complete player, dashboard, Store and battle journeys.
    E2e,
}

impl Suite {
    fn includes(self, group: Self) -> bool {
        self == Self::All || self == group
    }

    fn needs_resources(self) -> bool {
        self != Self::Database
    }

    fn needs_database(self) -> bool {
        self != Self::Resources
    }
}

pub async fn run(workspace: &Path, selection: Suite, resources: Option<&Path>) -> Result<()> {
    if selection.needs_resources() {
        let path = resources.context("Provide --resources for this suite")?;
        wot_resources::ResourceBundle::open(path).context("Open test resource bundle")?;
    }
    let database = selection.needs_database().then(Database::new).transpose()?;
    let start = async {
        match &database {
            Some(database) => database
                .start(selection.includes(Suite::E2e))
                .await
                .map(Some),
            None => Ok(None),
        }
    };
    tokio::select! {
        interrupt = interrupted() => bail!("Tests interrupted by {}", interrupt?),
        result = async {
            let (binaries, address) = tokio::try_join!(build::binaries(workspace, selection), start)?;
            Runner { binaries, resources, address }.run_selected(selection).await
        } => result,
    }
}

const ENCRYPTED_GARAGE: &str = "postgres_to_encrypted_garage_with_isolated_clients";
const DATABASE_FILTERS: &[&str] = &[
    "social_flow::",
    "database_failure_records_sql_error_status_and_metrics",
];
const SESSION_FILTER: &str = "session_flow::";

fn remaining_journeys() -> Vec<&'static str> {
    [ENCRYPTED_GARAGE, SESSION_FILTER]
        .into_iter()
        .chain(DATABASE_FILTERS.iter().copied())
        .flat_map(|filter| ["--skip", filter])
        .collect()
}

struct Runner<'a> {
    binaries: build::Binaries,
    resources: Option<&'a Path>,
    address: Option<SocketAddrV4>,
}

impl Runner<'_> {
    async fn run_selected(&self, selection: Suite) -> Result<()> {
        if selection.includes(Suite::Resources) {
            eprintln!("Resource integration tests");
            const RAPIER: &str = "rapier_scenarios::acceptance";
            for (target, filters) in [
                ("wot_resources", &[][..]),
                ("wot_client", &[]),
                ("wot_player_sessions", &["battle_results::codec::"]),
                ("bot_quickybaby", &[]),
                ("wot_accounts", &["infrastructure::client::"]),
                ("catalog", &[]),
                ("wot_battles", &["--skip", "::measure_", "--skip", RAPIER]),
                ("wot_battles", &[RAPIER, "--test-threads=1"]),
            ] {
                self.run(Suite::Resources, target, filters).await?;
            }
        }
        if selection.includes(Suite::Database) {
            eprintln!("PostgreSQL integration tests");
            self.run(
                Suite::Database,
                "wot_accounts",
                &[
                    "grant_receipts_serialize_retries_and_roll_back_stale_operations",
                    "battle_reports_are_private_and_committed_once",
                ],
            )
            .await?;
            self.run(
                Suite::Database,
                "wot_server_runtime",
                &["initializes_context_storage"],
            )
            .await?;
            self.run(
                Suite::Database,
                "wot_player_administration",
                &["battle_history_preserves_launches_across_restarts"],
            )
            .await?;
            for filter in DATABASE_FILTERS {
                self.run(Suite::Database, "garage", &[filter]).await?;
            }
        }
        if selection.includes(Suite::Services) {
            eprintln!("HTTP and session integration tests");
            // The access lifecycle test installs a process-wide tracing subscriber.
            self.run(
                Suite::Services,
                "admin_traces",
                &["exports_admin_http_request_inputs"],
            )
            .await?;
            self.run(
                Suite::Services,
                "admin_traces",
                &["exports_admin_http_access_lifecycle"],
            )
            .await?;
            self.run(Suite::Services, "garage", &[SESSION_FILTER])
                .await?;
        }
        if selection.includes(Suite::E2e) {
            eprintln!("End-to-end journeys");
            let remaining = remaining_journeys();
            let (encrypted, others) = tokio::join!(
                self.run_in(
                    Suite::E2e,
                    "garage",
                    &["--exact", ENCRYPTED_GARAGE],
                    "wot_encrypted"
                ),
                self.run(Suite::E2e, "garage", &remaining),
            );
            encrypted.and(others)?;
        }
        Ok(())
    }

    async fn run(&self, group: Suite, target: &str, arguments: &[&str]) -> Result<()> {
        self.run_in(group, target, arguments, "wot_test").await
    }

    async fn run_in(
        &self,
        group: Suite,
        target: &str,
        arguments: &[&str],
        database: &str,
    ) -> Result<()> {
        let binary = self.binaries.get(target)?;
        let label = format!("{target} {}", arguments.join(" "));
        let command = || {
            let mut command = Command::new(&binary.path);
            command
                .kill_on_drop(true)
                .current_dir(&binary.directory)
                .arg("--ignored")
                .args(arguments);
            command
        };
        // libtest exits successfully even if a renamed filter no longer selects any tests.
        let listing = command()
            .arg("--list")
            .output()
            .await
            .with_context(|| format!("List {label}"))?;
        let count = String::from_utf8_lossy(&listing.stdout)
            .lines()
            .filter(|line| line.ends_with(": test"))
            .count();
        ensure!(
            listing.status.success() && count > 0,
            "No runnable tests for {label}: {}",
            String::from_utf8_lossy(&listing.stderr)
        );
        eprintln!("Running {count} in {}", label.trim());
        let mut test = command();
        test.env_remove("WOT_RESOURCE_DIR")
            .env_remove("WOT_TEST_DATABASE_URL")
            .env_remove("WOT_QUICKYBABY_BIN");
        if group.needs_resources() {
            test.env(
                "WOT_RESOURCE_DIR",
                self.resources.context("Missing test bundle")?,
            );
        }
        if group.needs_database() {
            let address = self.address.context("Missing PostgreSQL address")?;
            test.env(
                "WOT_TEST_DATABASE_URL",
                format!("postgresql://wot_test:ci-only@{address}/{database}"),
            );
        }
        if group == Suite::E2e {
            test.env(
                "WOT_QUICKYBABY_BIN",
                &self.binaries.get("bot-quickybaby")?.path,
            );
        }
        let status = test
            .status()
            .await
            .with_context(|| format!("Start {label}"))?;
        ensure!(status.success(), "{label} failed with {status}");
        Ok(())
    }
}

struct Database {
    name: String,
    _reservation: TempDir,
}

impl Database {
    fn new() -> Result<Self> {
        let reservation = tempfile::Builder::new()
            .prefix("wot-e2e-")
            .tempdir()
            .context("Reserve a unique PostgreSQL container name")?;
        let name = reservation
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .context("Invalid PostgreSQL container name")?
            .to_owned();
        Ok(Self {
            name,
            _reservation: reservation,
        })
    }

    async fn start(&self, isolate_encrypted: bool) -> Result<SocketAddrV4> {
        let status = docker()
            .args([
                "run",
                "--detach",
                "--rm",
                "--publish",
                "127.0.0.1::5432",
                "--name",
            ])
            .arg(&self.name)
            .args([
                "-e",
                "POSTGRES_DB=wot_test",
                "-e",
                "POSTGRES_USER=wot_test",
                "-e",
                "POSTGRES_PASSWORD=ci-only",
                POSTGRES_IMAGE,
            ])
            .status()
            .await
            .context("Start PostgreSQL container")?;
        ensure!(
            status.success(),
            "PostgreSQL container failed to start with {status}"
        );

        for attempt in 1..=60 {
            let status = docker()
                .args([
                    "exec",
                    &self.name,
                    "pg_isready",
                    "-q",
                    "-h",
                    "127.0.0.1",
                    "-U",
                    "wot_test",
                    "-d",
                    "wot_test",
                ])
                .status()
                .await
                .context("Check PostgreSQL readiness")?;
            if status.success() {
                if isolate_encrypted {
                    let created = docker()
                        .args([
                            "exec",
                            &self.name,
                            "createdb",
                            "-U",
                            "wot_test",
                            "wot_encrypted",
                        ])
                        .status()
                        .await
                        .context("Create isolated garage database")?;
                    ensure!(
                        created.success(),
                        "Create garage database failed with {created}"
                    );
                }
                let output = docker()
                    .args(["port", &self.name, "5432/tcp"])
                    .output()
                    .await
                    .context("Read PostgreSQL published port")?;
                ensure!(
                    output.status.success(),
                    "docker port failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                );
                return loopback_address(std::str::from_utf8(&output.stdout)?.trim());
            }
            if attempt < 60 {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
        let _ = docker().args(["logs", &self.name]).status().await;
        bail!("PostgreSQL did not become ready")
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let _ = std::process::Command::new("docker")
            .args(["rm", "-fv", &self.name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn docker() -> Command {
    let mut command = Command::new("docker");
    command.kill_on_drop(true);
    command
}

fn loopback_address(address: &str) -> Result<SocketAddrV4> {
    let address: SocketAddrV4 = address.parse().context("Read PostgreSQL IPv4 address")?;
    ensure!(
        *address.ip() == Ipv4Addr::LOCALHOST && address.port() != 0,
        "PostgreSQL did not publish a usable IPv4 loopback port"
    );
    Ok(address)
}

async fn interrupted() -> Result<&'static str> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let mut terminate = signal(SignalKind::terminate()).context("Listen for SIGTERM")?;
        tokio::select! {
            _ = terminate.recv() => return Ok("SIGTERM"),
            result = tokio::signal::ctrl_c() => result?,
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok("Ctrl-C")
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn accepts_only_the_published_ipv4_loopback_port() {
        let runner = Actor::named("Test runner").who_can(loopback_address);
        let address = runner.reads("127.0.0.1:49153").unwrap();
        assert_eq!(address.port(), 49153);

        for invalid in [
            "0.0.0.0:49153",
            "[::1]:49153",
            "127.0.0.1:0",
            "127.0.0.1:1\n127.0.0.1:2",
        ] {
            assert!(runner.reads(invalid).is_err(), "{invalid}");
        }
    }
}
