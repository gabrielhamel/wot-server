use crate::{command::Operation, selection::Selection};
use anyhow::Result;
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;
use wot_screenplay::Actor;

struct Workspace(TempDir);

impl Workspace {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn absolute(&self, name: &str) -> PathBuf {
        dunce::canonicalize(self.0.path()).unwrap().join(name)
    }

    fn selection(&self) -> Selection {
        Selection::new(self.0.path(), None)
    }

    fn fixture(&self, name: &str) -> PathBuf {
        let path = self.absolute(name);
        create_installation(&path).unwrap();
        path
    }

    fn config(&self) -> PathBuf {
        self.absolute(".local/game-client.json")
    }
}

fn create_installation(path: &Path) -> Result<()> {
    fs::create_dir_all(path.join("res/packages"))?;
    fs::write(path.join("WorldOfTanks.exe"), b"abc")?;
    Ok(())
}

fn offline(_: &[OsString]) -> Result<()> {
    panic!("This command must stay offline");
}

fn install(path: Option<&Path>) -> Operation {
    Operation::Install {
        output: path.map(Path::to_path_buf),
        region: "eu".into(),
        language: "en".into(),
        client_type: None,
    }
}

fn developer() -> Actor<Workspace> {
    Actor::named("Client developer").who_can(Workspace::new())
}

fn register(path: &Path) -> impl FnOnce(&mut Workspace) -> Result<Option<String>> + '_ {
    move |workspace| {
        Operation::Use {
            path: path.to_owned(),
        }
        .run(&workspace.selection(), offline)
    }
}

fn selected_path(workspace: &Workspace) -> Result<PathBuf> {
    workspace.selection().resolve()
}

fn client_path(workspace: &Workspace) -> Result<Option<String>> {
    Operation::Path.run(&workspace.selection(), offline)
}

fn client_status(workspace: &Workspace) -> serde_json::Value {
    let output = Operation::Status { json: true }
        .run(&workspace.selection(), offline)
        .unwrap()
        .unwrap();
    serde_json::from_str(&output).unwrap()
}

#[test]
fn default_and_registered_clients_report_identity_offline() {
    let mut developer = developer();
    let error = developer.asks(client_path).unwrap_err();
    assert!(error.to_string().contains("cargo game-client use"));

    let default = developer.attempts_to(|workspace| workspace.fixture(".local/game-client"));
    assert_eq!(developer.asks(selected_path).unwrap(), default);

    let registered = developer.attempts_to(|workspace| workspace.fixture("World of Tanks"));
    developer.attempts_to(register(&registered)).unwrap();
    assert_eq!(
        developer.asks(client_path).unwrap().as_deref(),
        registered.to_str()
    );

    let status = developer.asks(client_status);
    assert_eq!(status["path"], registered.to_str().unwrap());
    assert_eq!(
        status["executable"],
        registered.join("WorldOfTanks.exe").to_str().unwrap()
    );
    assert_eq!(
        status["resources"],
        registered.join("res").to_str().unwrap()
    );
    assert_eq!(
        status["executable_sha256"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert!(status["version_file"].is_null());
    let version = registered.join("version.xml");
    fs::write(&version, "<version/>").unwrap();
    assert_eq!(
        developer.asks(client_status)["version_file"],
        version.to_str().unwrap()
    );
}

#[test]
fn selection_precedence_and_invalid_inputs_do_not_fall_back() {
    let mut developer = developer();
    developer.attempts_to(|workspace| workspace.fixture(".local/game-client"));
    let registered = developer.attempts_to(|workspace| workspace.fixture("registered"));
    developer.attempts_to(register(&registered)).unwrap();

    let wrong_path = developer.asks(|workspace| workspace.absolute("missing"));
    assert!(developer.attempts_to(register(&wrong_path)).is_err());
    assert_eq!(developer.asks(selected_path).unwrap(), registered);

    let other = developer.attempts_to(|workspace| workspace.fixture("other"));
    let override_path = |path: &Path| {
        developer
            .asks(|workspace| Selection::new(workspace.0.path(), Some(path.as_os_str().to_owned())))
    };
    assert_eq!(override_path(&other).resolve().unwrap(), other);
    assert!(
        Operation::Path
            .run(&override_path(&wrong_path), offline)
            .is_err()
    );

    for bad in ["{", "[]", r#"["/"]"#, r#"{"path":"relative"}"#] {
        developer
            .attempts_to(|workspace| fs::write(workspace.config(), bad))
            .unwrap();
        assert!(developer.asks(selected_path).is_err(), "{bad}");
    }
}

fn launch(
    operation: Operation,
    launcher: impl FnOnce(&[OsString]) -> Result<()>,
) -> impl FnOnce(&mut Workspace) -> Result<Option<String>> {
    move |workspace| operation.run(&workspace.selection(), launcher)
}

#[test]
fn launch_commands_pass_paths_as_single_arguments_and_save_after_validation() {
    let mut developer = developer();
    let previous = developer.attempts_to(|workspace| workspace.fixture("old"));
    developer.attempts_to(register(&previous)).unwrap();
    let output = developer.asks(|workspace| workspace.absolute("new client $name"));

    let failed = launch(install(Some(&output)), |_| anyhow::bail!("launcher failed"));
    assert!(developer.attempts_to(failed).is_err());
    assert_eq!(developer.asks(selected_path).unwrap(), previous);
    let incomplete = launch(install(Some(&output)), |_| Ok(()));
    assert!(developer.attempts_to(incomplete).is_err());
    assert_eq!(developer.asks(selected_path).unwrap(), previous);
    assert!(
        developer
            .attempts_to(launch(install(None), offline))
            .is_err()
    );

    let install_client = launch(install(Some(&output)), |arguments| {
        let expected = [
            "install",
            "--game",
            "wot",
            "--region",
            "eu",
            "--language",
            "en",
            "--output",
        ]
        .map(OsString::from);
        assert_eq!(
            arguments.split_last(),
            Some((&output.clone().into_os_string(), expected.as_slice()))
        );
        create_installation(&output)
    });
    developer.attempts_to(install_client).unwrap();
    assert_eq!(developer.asks(selected_path).unwrap(), output);

    for (operation, subcommand) in [
        (Operation::CheckUpdates, "status"),
        (Operation::Update, "update"),
    ] {
        let run = launch(operation, |arguments| {
            assert_eq!(
                arguments,
                [
                    subcommand.into(),
                    "--path".into(),
                    output.clone().into_os_string()
                ]
            );
            Ok(())
        });
        developer.attempts_to(run).unwrap();
    }
}
