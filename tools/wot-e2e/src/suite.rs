use anyhow::{Context, Result, bail, ensure};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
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

async fn run_tests(workspace: &Path, resources: &Path, database: &Database) -> Result<()> {
    let connector = build_quickybaby(workspace).await?;
    let address = database.start().await?;
    let url = format!("postgresql://wot_test:ci-only@{address}/wot_test");
    for arguments in [
        &[
            "-p",
            "wot-resources",
            "--features",
            "catalog",
            "m3_light_hull_keeps_authored_crew_surfaces",
            "--",
            "--ignored",
        ][..],
        &["-p", "bot-quickybaby", "--lib", "--", "--ignored"][..],
        &[
            "-p",
            "wot-accounts",
            "--",
            "--ignored",
            "grant_receipts_serialize_retries_and_roll_back_stale_operations",
            "launch_applies_optics_binoculars_net_crew_and_seasonal_hull_camouflage",
            "archive_reconnaissance_loadout_uses_current_eu_factors",
            "training_loadout_applies_mobility_equipment_fuel_and_driver_perks",
            "reads_equipped_battle_performance_from_the_client_bundle",
        ],
        &[
            "--features",
            "integration-test-support",
            "--test",
            "modules",
            "fitting_a_gun_conserves_shells_and_only_revises_real_changes",
            "--",
            "--ignored",
            "--exact",
        ],
        &[
            "-p",
            "wot-battles",
            "--",
            "--ignored",
            "bots::observations::",
            "driver_hazards_remain_private_until_a_death_is_announced_in_the_roster",
        ],
        &["-p", "wot-battles", "projectile_tests", "--", "--ignored"][..],
        &[
            "-p",
            "wot-battles",
            "rapier_scenarios::acceptance",
            "--",
            "--ignored",
            "--test-threads=1",
        ],
        &[
            "-p",
            "wot-battles",
            "munich_replay_obstacles",
            "--",
            "--ignored",
        ],
        &[
            "-p",
            "wot-server-runtime",
            "--lib",
            "initializes_context_storage",
            "--",
            "--ignored",
        ],
        &[
            "--features",
            "integration-test-support",
            "--test",
            "admin_traces",
            "exports_admin_http_request_inputs",
            "--",
            "--ignored",
        ],
        // The access lifecycle test installs a process-wide tracing subscriber.
        &[
            "--features",
            "integration-test-support",
            "--test",
            "admin_traces",
            "exports_admin_http_access_lifecycle",
            "--",
            "--ignored",
        ],
        &[
            "-p",
            "wot-server",
            "--features",
            "integration-test-support",
            "--test",
            "garage",
            "--",
            "--ignored",
        ],
    ] {
        let mut command = Command::new(env!("CARGO"));
        if let Some(connector) = &connector {
            command.env("WOT_QUICKYBABY_BIN", connector);
        }
        let status = command
            .kill_on_drop(true)
            .current_dir(workspace)
            .args(["test", "--locked"])
            .args(arguments)
            .env("WOT_RESOURCE_DIR", resources)
            .env("WOT_TEST_DATABASE_URL", &url)
            .status()
            .await
            .context("Start Cargo E2E tests")?;
        ensure!(
            status.success(),
            "cargo test {} failed with {status}",
            arguments.join(" ")
        );
    }
    Ok(())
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

async fn build_quickybaby(workspace: &Path) -> Result<Option<PathBuf>> {
    if !workspace.join("bots/bot-quickybaby/Cargo.toml").is_file() {
        return Ok(None);
    }
    let output = Command::new(env!("CARGO"))
        .kill_on_drop(true)
        .current_dir(workspace)
        .args([
            "build",
            "--locked",
            "--package",
            "bot-quickybaby",
            "--bin",
            "bot-quickybaby",
            "--message-format=json-render-diagnostics",
        ])
        .stderr(Stdio::inherit())
        .output()
        .await
        .context("Build the QuickyBaby E2E executable")?;
    ensure!(
        output.status.success(),
        "QuickyBaby build failed with {}",
        output.status
    );
    let executable = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find_map(|message| {
            (message["reason"] == "compiler-artifact"
                && message["target"]["name"] == "bot-quickybaby")
                .then(|| message["executable"].as_str().map(std::path::PathBuf::from))
                .flatten()
        })
        .context("Cargo did not report the QuickyBaby executable path")?;
    Ok(Some(executable))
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
