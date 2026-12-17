use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};
use tempfile::TempDir;
use wot_resources::pxml;
use wot_screenplay::Actor;

const CONFIG: &[u8] = include_bytes!("../../../docs/public-server/scripts_config.xml");

struct Game(TempDir);

fn operator() -> Actor<Game> {
    let game = Game(tempfile::tempdir().unwrap());
    fs::create_dir(game.resource("")).unwrap();
    game.write_config(CONFIG);
    Actor::named("Server operator").who_can(game)
}

impl Game {
    fn resource(&self, name: &str) -> PathBuf {
        self.0.path().join("res").join(name)
    }

    fn config(&self) -> Vec<u8> {
        fs::read(self.resource("scripts_config.xml")).unwrap()
    }

    fn write_config(&self, bytes: &[u8]) {
        fs::write(self.resource("scripts_config.xml"), bytes).unwrap();
    }

    fn training_key(&self) -> PathBuf {
        self.resource("training.pubkey")
    }

    fn run(&self, operation: &str, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wot-server-list"))
            .arg(operation)
            .arg("--game-dir")
            .arg(self.0.path())
            .args(arguments)
            .output()
            .unwrap()
    }

    fn list(&self) -> String {
        let output = self.run("list", &[]);
        assert!(output.status.success(), "{:?}", output);
        String::from_utf8(output.stdout).unwrap()
    }
}

fn insert_training(game: &mut Game) -> Output {
    let args = [
        "--periphery-id",
        "251",
        "--address",
        "192.0.2.10:20016",
        "--name",
        "Training Server",
        "--short-name",
        "TRAINING",
        "--key-name",
        "training.pubkey",
    ];
    game.run("insert", &args)
}

fn delete_training(game: &mut Game) -> Output {
    game.run("delete", &["--periphery-id", "251"])
}

fn assert_rejected(output: Output, reason: &str) {
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(reason),
        "{output:?}"
    );
}

fn assert_training_appended(updated: &[u8]) {
    let original = pxml::from_bytes(CONFIG).unwrap();
    let edited = pxml::from_bytes(updated).unwrap();
    let original_login = original.get_child_element("login").unwrap();
    let edited_login = edited.get_child_element("login").unwrap();
    assert_eq!(edited_login.len(), original_login.len() + 1);
    for (previous, current) in original_login
        .iter_children_all()
        .zip(edited_login.iter_children_all())
    {
        assert_eq!(format!("{previous:?}"), format!("{current:?}"));
    }
    let host = edited_login
        .iter_children("host")
        .next_back()
        .unwrap()
        .as_element()
        .unwrap();
    assert_eq!(host.get_child_string("name"), Some("Training Server"));
    assert_eq!(host.get_child_string("short_name"), Some("TRAINING"));
    assert_eq!(host.get_child_string("url"), Some("192.0.2.10:20016"));
    assert_eq!(host.get_child_string("url_token"), Some("192.0.2.10:20016"));
    assert_eq!(host.get_child_integer("periphery_id"), Some(251));
    assert_eq!(
        host.get_child_string("public_key_path"),
        Some("training.pubkey")
    );
}

#[test]
fn inserts_lists_and_deletes_an_entry_without_touching_key_files() {
    let mut operator = operator();

    let inserted = operator.attempts_to(insert_training);
    assert!(inserted.status.success(), "{inserted:?}");
    let updated = operator.asks(Game::config);
    assert_training_appended(&updated);
    assert!(!operator.asks(Game::training_key).exists());

    operator
        .attempts_to(|game| fs::write(game.training_key(), b"manually installed key"))
        .unwrap();
    assert_rejected(
        operator.attempts_to(insert_training),
        "Periphery ID 251 is already used",
    );
    assert_eq!(operator.asks(Game::config), updated);

    let listed = operator.asks(Game::list);
    assert!(listed.lines().any(|line| line == "251\tTRAINING\t192.0.2.10:20016\ttraining.pubkey\tTraining Server"));
    assert!(listed.contains("WOTSERVER"));
    assert_eq!(operator.asks(Game::config), updated);

    let removed = operator.attempts_to(delete_training);
    assert!(removed.status.success(), "{removed:?}");
    assert_eq!(
        fs::read(operator.asks(Game::training_key)).unwrap(),
        b"manually installed key"
    );
    let listed = operator.asks(Game::list);
    assert!(!listed.contains("TRAINING"));
    assert!(listed.contains("WOTSERVER"));

    let deleted = operator.asks(Game::config);
    let original = pxml::from_bytes(CONFIG).unwrap();
    let edited = pxml::from_bytes(&deleted).unwrap();
    assert_eq!(format!("{edited:?}"), format!("{original:?}"));
    assert_rejected(
        operator.attempts_to(delete_training),
        "No server has periphery ID 251",
    );
    assert_eq!(operator.asks(Game::config), deleted);
}

fn config_with_invalid_element_name() -> Vec<u8> {
    let mut corrupt = pxml::MAGIC.to_vec();
    let empty_string_descriptor = 0x1000_0000_u32.to_le_bytes();
    corrupt.extend_from_slice(&[0, 0]); // Header byte and empty name dictionary.
    corrupt.extend_from_slice(&1_u16.to_le_bytes());
    corrupt.extend_from_slice(&empty_string_descriptor);
    corrupt.extend_from_slice(&0_u16.to_le_bytes());
    corrupt.extend_from_slice(&empty_string_descriptor);
    corrupt
}

#[test]
fn rejects_conflicting_ids_and_malformed_configs_without_replacing_files() {
    let mut operator = operator();

    let duplicate = operator.attempts_to(|game| game.run("insert", &[]));
    assert_rejected(duplicate, "Periphery ID 250 is already used");
    assert_eq!(operator.asks(Game::config), CONFIG);

    let invalid_key = operator.attempts_to(|game| {
        game.run(
            "insert",
            &["--periphery-id", "251", "--key-name", "../outside.pubkey"],
        )
    });
    assert_rejected(invalid_key, "--key-name requires a filename");
    assert_eq!(operator.asks(Game::config), CONFIG);

    let corrupt = config_with_invalid_element_name();
    operator.attempts_to(|game| game.write_config(&corrupt));
    let invalid_config = operator.attempts_to(|game| game.run("insert", &[]));
    assert_rejected(invalid_config, "invalid element name index");
    assert_eq!(operator.asks(Game::config), corrupt);
}
