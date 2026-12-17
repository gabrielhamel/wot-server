use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
    process::Command,
};
use wot_resources::ResourceBundle;

// Increment when extraction changes the bundle for an existing client build.
const RESOURCE_LAYOUT_REVISION: u32 = 5;

pub fn prepare(workspace: &Path, cache: &Path) -> Result<()> {
    let game = cache.join("eu-sd-en");
    let bundles = cache.join("extracted-client");
    fs::create_dir_all(&game).context("Create game client directory")?;
    fs::create_dir_all(&bundles).context("Create extracted client directory")?;
    let client_lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(cache.join("game-client.lock"))
        .context("Open game client lock")?;
    client_lock.lock().context("Lock game client cache")?;

    if !game.join(".wg-launcher/state.json").is_file() {
        run(
            Command::new("wg-launcher")
                .args([
                    "install",
                    "--game",
                    "wot",
                    "--region",
                    "eu",
                    "--client-type",
                    "sd",
                    "--language",
                    "EN",
                    "--output",
                ])
                .arg(&game),
            "Install the EU game client",
        )?;
    }
    run(
        Command::new("wg-launcher")
            .args(["update", "--path"])
            .arg(&game),
        "Update the EU game client",
    )?;

    let version_xml =
        fs::read_to_string(game.join("version.xml")).context("Read client version.xml")?;
    let version = game_version(&version_xml)?;
    let version_key = hex::encode(Sha256::digest(format!(
        "{RESOURCE_LAYOUT_REVISION}:{version}"
    )));
    let bundle = bundles.join(version_key);
    let executable = game.join("WorldOfTanks.exe");
    let executable_sha =
        hash_file(&executable).with_context(|| format!("Hash {}", executable.display()))?;

    let status = if bundle
        .try_exists()
        .context("Check cached resource bundle")?
    {
        check_manifest(&bundle, &version)?;
        "reused"
    } else {
        let staging = tempfile::Builder::new()
            .prefix(".extract.")
            .tempdir_in(&bundles)
            .context("Create resource staging directory")?;
        let staged_bundle = staging.path().join("resources");
        run(
            Command::new(env!("CARGO"))
                .current_dir(workspace)
                .args(["run", "--locked", "-p", "wot-extract", "--"])
                .arg(&game)
                .arg("--output")
                .arg(&staged_bundle),
            "Extract game resources",
        )?;
        check_manifest(&staged_bundle, &version)?;
        fs::rename(&staged_bundle, &bundle).context("Publish extracted resource bundle")?;
        "created"
    };

    if let Some(output) = env::var_os("GITHUB_OUTPUT") {
        let path = bundle.to_str().context("Resource path must be UTF-8")?;
        ensure!(
            !path.contains(['\r', '\n']),
            "Resource path contains a newline"
        );
        writeln!(append(&output)?, "game-version={version}\nresources={path}")?;
    }
    let summary = format!("EU client {version} ({executable_sha}), resource bundle {status}.");
    if let Some(output) = env::var_os("GITHUB_STEP_SUMMARY") {
        writeln!(append(&output)?, "{summary}")?;
    }
    println!("{summary}");
    println!("Resources: {}", bundle.display());
    Ok(())
}

fn hash_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(hex::encode(digest.finalize()))
}

fn run(command: &mut Command, operation: &str) -> Result<()> {
    let status = command.status().with_context(|| operation.to_owned())?;
    ensure!(status.success(), "{operation} failed with {status}");
    Ok(())
}

fn append(path: &std::ffi::OsStr) -> Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("Open {}", Path::new(path).display()))
}

fn game_version(xml: &str) -> Result<String> {
    fn digits(value: &str) -> bool {
        !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
    }

    let document = roxmltree::Document::parse(xml).context("Parse client version.xml")?;
    let version = document
        .root_element()
        .children()
        .find(|node| node.has_tag_name("version"))
        .and_then(|node| node.text())
        .context("Missing game client version in version.xml")?
        .trim();
    let (release, build) = version
        .split_once([' ', '\t'])
        .map_or((version, None), |(release, build)| (release, Some(build)));
    let numbers = release.strip_prefix("v.").unwrap_or(release).split('.');
    ensure!(
        numbers.clone().count() == 4 && numbers.into_iter().all(digits),
        "Invalid game client version in version.xml"
    );
    if let Some(build) = build {
        ensure!(
            build
                .trim_start_matches([' ', '\t'])
                .strip_prefix('#')
                .is_some_and(digits),
            "Invalid game client build in version.xml"
        );
    }
    Ok(version.to_owned())
}

fn check_manifest(bundle: &Path, version: &str) -> Result<()> {
    let resources = ResourceBundle::open(bundle)?;
    let actual = resources
        .game_version()
        .context("Resource manifest has no game version")?;
    ensure!(
        actual == version,
        "Resource bundle at {} has version {actual}, expected {version}",
        bundle.display(),
    );
    resources.destructible_shot_rules()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    use tempfile::TempDir;
    use wot_resources::pxml::{self, Element, Value};

    #[test]
    fn preserves_the_complete_version_used_as_the_cache_key() {
        let runner = Actor::named("Test runner").who_can(game_version);
        let cache_key = |version: &str| {
            let xml = format!("<root><version>{version}</version></root>");
            runner.reads(&xml)
        };

        assert_eq!(cache_key(" v.1.2.3.4 \t#100 ").unwrap(), "v.1.2.3.4 \t#100");
        assert_eq!(cache_key("1.2.3.4").unwrap(), "1.2.3.4");
        for invalid in ["", "1.2.3", "1.2.3.4\n#100", "1.2.3.4 #", "1.2.3.4 #x"] {
            assert!(cache_key(invalid).is_err(), "{invalid}");
        }
    }

    fn write_manifest(version: &str) -> impl FnOnce(&mut TempDir) + '_ {
        move |bundle| {
            ResourceBundle::write_manifest_with_version(
                bundle.path(),
                Default::default(),
                Some(version.into()),
            )
            .unwrap();
        }
    }

    fn install_scenery(bundle: &mut TempDir) {
        let scripts = bundle.path().join("res/scripts");
        fs::create_dir_all(&scripts).unwrap();
        let write = |path, data: &Element| {
            pxml::to_writer(File::create(path).unwrap(), data).unwrap();
        };
        let mut rules = Element::new();
        rules.add_children("ground", Value::String("0 25".into()));
        let mut scenery = Element::new();
        scenery.add_children(
            "projectilePiercingPowerReduction",
            Value::Element(Box::new(rules)),
        );
        scenery.add_children("maxHpForShootingThrough", Value::Integer(19));
        write(scripts.join("destructibles.xml"), &scenery);
        let system = bundle.path().join("res/system/data");
        fs::create_dir_all(&system).unwrap();
        write(system.join("material_kinds.xml"), &Element::new());
    }

    fn bundle_for(version: &str) -> impl FnOnce(&TempDir) -> Result<()> + '_ {
        move |bundle| check_manifest(bundle.path(), version)
    }

    #[test]
    fn rejects_a_bundle_for_another_build() {
        let mut runner = Actor::named("Test runner").who_can(tempfile::tempdir().unwrap());
        runner.attempts_to(write_manifest("v.1.2.3.4 #100"));
        assert!(runner.asks(bundle_for("v.1.2.3.4 #100")).is_err());

        runner.attempts_to(install_scenery);
        runner.asks(bundle_for("v.1.2.3.4 #100")).unwrap();
        assert!(runner.asks(bundle_for("v.1.2.3.4 #101")).is_err());
    }
}
