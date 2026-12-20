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

pub async fn run(workspace: &Path, resources: &Path) -> Result<()> {
    wot_resources::ResourceBundle::open(resources).context("Open E2E resource bundle")?;

    let database = Database::new()?;
    tokio::select! {
        interrupt = interrupted() => {
            bail!("E2E interrupted by {}", interrupt?);
        }
        result = run_tests(workspace, resources, &database) => result,
    }
}

const ENCRYPTED_GARAGE: &str = "postgres_to_encrypted_garage_with_isolated_clients";

async fn run_tests(workspace: &Path, resources: &Path, database: &Database) -> Result<()> {
    let (binaries, address) = tokio::try_join!(build::binaries(workspace), database.start())?;
    let suite = Suite {
        binaries,
        resources,
        address,
    };
    for (target, arguments) in [
        (
            "wot_resources",
            &["m3_light_hull_keeps_authored_crew_surfaces"][..],
        ),
        ("wot_client", &[]),
        ("bot_quickybaby", &[]),
        (
            "wot_accounts",
            &[
                "grant_receipts_serialize_retries_and_roll_back_stale_operations",
                "launch_applies_optics_binoculars_net_crew_and_seasonal_hull_camouflage",
                "archive_reconnaissance_loadout_uses_current_eu_factors",
                "training_loadout_applies_mobility_equipment_fuel_and_driver_perks",
                "reads_equipped_battle_performance_from_the_client_bundle",
            ],
        ),
        (
            "modules",
            &[
                "--exact",
                "fitting_a_gun_conserves_shells_and_only_revises_real_changes",
            ],
        ),
        ("wot_battles", &["projectile_tests"]),
        (
            "wot_battles",
            &["rapier_scenarios::acceptance", "--test-threads=1"],
        ),
        ("wot_battles", &["munich_replay_obstacles"]),
        ("wot_server_runtime", &["initializes_context_storage"]),
        // The access lifecycle test installs a process-wide tracing subscriber.
        ("admin_traces", &["exports_admin_http_request_inputs"]),
        ("admin_traces", &["exports_admin_http_access_lifecycle"]),
    ] {
        suite.run(target, arguments, "wot_test").await?;
    }

    // Both login journeys look up the same player names and collect process-wide spans.
    let (encrypted, remaining) = tokio::join!(
        suite.run("garage", &["--exact", ENCRYPTED_GARAGE], "wot_encrypted"),
        suite.run(
            "garage",
            &["--exact", "--skip", ENCRYPTED_GARAGE],
            "wot_test"
        ),
    );
    encrypted.and(remaining)
}

struct Suite<'a> {
    binaries: build::Binaries,
    resources: &'a Path,
    address: SocketAddrV4,
}

impl Suite<'_> {
    async fn run(&self, target: &str, arguments: &[&str], database: &str) -> Result<()> {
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
        ensure!(
            listing.status.success()
                && String::from_utf8_lossy(&listing.stdout)
                    .lines()
                    .any(|line| line.ends_with(": test")),
            "No runnable tests for {label}: {}",
            String::from_utf8_lossy(&listing.stderr)
        );
        eprintln!("Running {label}");
        let status = command()
            .env(
                "WOT_QUICKYBABY_BIN",
                &self.binaries.get("bot-quickybaby")?.path,
            )
            .env("WOT_RESOURCE_DIR", self.resources)
            .env(
                "WOT_TEST_DATABASE_URL",
                format!("postgresql://wot_test:ci-only@{}/{database}", self.address),
            )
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

    async fn start(&self) -> Result<SocketAddrV4> {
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
