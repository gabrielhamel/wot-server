use super::Suite;
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::process::Command;

pub(super) struct Executable {
    pub path: PathBuf,
    pub directory: PathBuf,
}

#[derive(Default)]
pub(super) struct Binaries(HashMap<String, Executable>);

impl Binaries {
    pub fn has_battle_library(&self) -> bool {
        self.0.contains_key("wot_player_administration")
    }

    pub fn catalog_target(&self) -> &'static str {
        if self.0.contains_key("catalog") {
            "catalog"
        } else {
            "modules"
        }
    }

    pub fn get(&self, name: &str) -> Result<&Executable> {
        self.0
            .get(name)
            .with_context(|| format!("Cargo did not report the {name} executable"))
    }

    async fn compile(&mut self, workspace: &Path, arguments: &[&str]) -> Result<()> {
        let output = Command::new(env!("CARGO"))
            .kill_on_drop(true)
            .current_dir(workspace)
            .args(arguments)
            .args(["--locked", "--message-format=json-render-diagnostics"])
            .stderr(Stdio::inherit())
            .output()
            .await
            .context("Compile native E2E targets")?;
        ensure!(
            output.status.success(),
            "cargo {} failed with {}",
            arguments.join(" "),
            output.status
        );
        self.record(&output.stdout)
    }

    fn record(&mut self, output: &[u8]) -> Result<()> {
        for line in output.split(|byte| *byte == b'\n') {
            let Ok(message) = serde_json::from_slice::<serde_json::Value>(line) else {
                continue;
            };
            if message["reason"] != "compiler-artifact" {
                continue;
            }
            let Some(path) = message["executable"].as_str() else {
                continue;
            };
            let name = message["target"]["name"]
                .as_str()
                .context("Missing Cargo target name")?;
            if message["profile"]["test"] != true && name != "bot-quickybaby" {
                continue;
            }
            let directory = message["manifest_path"]
                .as_str()
                .and_then(|path| Path::new(path).parent())
                .context("Missing Cargo package directory")?;
            let executable = Executable {
                path: path.into(),
                directory: directory.into(),
            };
            ensure!(
                self.0.insert(name.into(), executable).is_none(),
                "Ambiguous E2E executable for {name}"
            );
        }
        Ok(())
    }
}

pub(super) async fn binaries(workspace: &Path, selection: Suite) -> Result<Binaries> {
    let mut binaries = Binaries::default();
    for arguments in targets(workspace, selection) {
        binaries.compile(workspace, &arguments).await?;
    }
    Ok(binaries)
}

fn targets(workspace: &Path, selection: Suite) -> Vec<Vec<&'static str>> {
    let mut targets = Vec::new();
    if selection.includes(Suite::E2e) {
        targets.push(vec![
            "build",
            "-p",
            "bot-quickybaby",
            "--bin",
            "bot-quickybaby",
        ]);
    }
    let resources = selection.includes(Suite::Resources);
    let database = selection.includes(Suite::Database);
    if resources || database {
        let mut libraries = vec!["test", "--no-run", "--lib", "-p", "wot-accounts"];
        if resources {
            libraries.extend([
                "-p",
                "wot-resources",
                "-p",
                "wot-client",
                "-p",
                "bot-quickybaby",
                "-p",
                "wot-battles",
                "--features",
                "wot-resources/catalog",
            ]);
        }
        if database {
            libraries.extend(["-p", "wot-server-runtime"]);
            if workspace
                .join("src/player-administration/src/infrastructure/migrations")
                .is_dir()
            {
                libraries.extend(["-p", "wot-player-administration"]);
            }
        }
        targets.push(libraries);
    }
    let mut server = vec![
        "test",
        "--no-run",
        "-p",
        "wot-server",
        "--features",
        "integration-test-support",
    ];
    if resources {
        // The publish workflow also runs this driver against older release checkouts.
        let catalog = if workspace.join("tests/catalog.rs").is_file() {
            "catalog"
        } else {
            "modules"
        };
        server.extend(["--test", catalog]);
    }
    if selection.includes(Suite::Services) {
        server.extend(["--test", "admin_traces"]);
    }
    if selection.needs_database() {
        server.extend(["--test", "garage"]);
    }
    targets.push(server);
    targets
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn selects_battle_library_tests_for_checkouts_with_admin_storage() {
        let checkout = tempfile::tempdir().unwrap();
        let runner = Actor::named("Native runner").who_can(checkout.path());
        let builds_library = |suite| {
            runner.asks(|root| {
                targets(root, suite)
                    .iter()
                    .any(|args| args.contains(&"wot-player-administration"))
            })
        };
        assert!(!builds_library(Suite::All));
        std::fs::create_dir_all(
            checkout
                .path()
                .join("src/player-administration/src/infrastructure/migrations"),
        )
        .unwrap();
        assert!(builds_library(Suite::Database));
        assert!(builds_library(Suite::All));
        assert!(!builds_library(Suite::Resources));
    }

    #[test]
    fn focused_suites_build_only_the_harnesses_that_use_their_fixtures() {
        let checkout = tempfile::tempdir().unwrap();
        let runner = Actor::named("Native runner").who_can(checkout.path());
        let harnesses = |suite| {
            runner.asks(|root| {
                let mut selected = Vec::new();
                for command in targets(root, suite) {
                    for args in command.windows(2) {
                        if let ["--test" | "--bin", name] = args {
                            selected.push(*name);
                        }
                    }
                }
                selected
            })
        };
        assert_eq!(harnesses(Suite::Resources), ["modules"]);
        std::fs::create_dir(checkout.path().join("tests")).unwrap();
        std::fs::write(checkout.path().join("tests/catalog.rs"), "").unwrap();
        assert_eq!(
            harnesses(Suite::All),
            ["bot-quickybaby", "catalog", "admin_traces", "garage"]
        );
        assert_eq!(harnesses(Suite::Resources), ["catalog"]);
        assert_eq!(harnesses(Suite::Database), ["garage"]);
        assert_eq!(harnesses(Suite::Services), ["admin_traces", "garage"]);
        assert_eq!(harnesses(Suite::E2e), ["bot-quickybaby", "garage"]);
    }

    #[test]
    fn selects_only_the_connector_and_test_harnesses_in_their_package_directories() {
        let mut runner = Actor::named("Native runner").who_can(Binaries::default());
        let artifacts = br#"
{"reason":"compiler-artifact","target":{"name":"wot-server"},"profile":{"test":false},"executable":"build/server"}
{"reason":"compiler-artifact","target":{"name":"wot_client"},"profile":{"test":false},"executable":null}
{"reason":"compiler-artifact","target":{"name":"wot_client"},"profile":{"test":true},"manifest_path":"bots/wot-client/Cargo.toml","executable":"build/client-test"}
{"reason":"compiler-artifact","target":{"name":"bot-quickybaby"},"profile":{"test":false},"manifest_path":"bots/bot-quickybaby/Cargo.toml","executable":"build/bot"}
{"reason":"compiler-artifact","target":{"name":"garage"},"profile":{"test":true},"manifest_path":"server/Cargo.toml","executable":"build/garage-test"}
{"reason":"build-finished","success":true}
"#;
        runner.attempts_to(|bins| bins.record(artifacts)).unwrap();
        runner.asks(|bins| {
            assert_eq!(
                bins.get("wot_client").unwrap().directory,
                Path::new("bots/wot-client")
            );
            assert_eq!(
                bins.get("garage").unwrap().path,
                Path::new("build/garage-test")
            );
            assert_eq!(
                bins.get("bot-quickybaby").unwrap().path,
                Path::new("build/bot")
            );
            assert!(bins.get("wot-server").is_err());
            assert!(bins.get("admin_traces").is_err());
        });
        assert!(runner.attempts_to(|bins| bins.record(artifacts)).is_err());
    }
}
