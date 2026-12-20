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

pub(super) async fn binaries(workspace: &Path) -> Result<Binaries> {
    let mut binaries = Binaries::default();
    binaries
        .compile(
            workspace,
            &["build", "-p", "bot-quickybaby", "--bin", "bot-quickybaby"],
        )
        .await?;
    binaries
        .compile(
            workspace,
            &[
                "test",
                "--no-run",
                "--lib",
                "-p",
                "wot-resources",
                "-p",
                "wot-client",
                "-p",
                "bot-quickybaby",
                "-p",
                "wot-accounts",
                "-p",
                "wot-battles",
                "-p",
                "wot-server-runtime",
                "--features",
                "wot-resources/catalog",
            ],
        )
        .await?;
    binaries
        .compile(
            workspace,
            &[
                "test",
                "--no-run",
                "-p",
                "wot-server",
                "--features",
                "integration-test-support",
                "--test",
                "modules",
                "--test",
                "admin_traces",
                "--test",
                "garage",
            ],
        )
        .await?;
    Ok(binaries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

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
