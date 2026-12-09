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

    #[test]
    fn preserves_the_complete_version_used_as_the_cache_key() {
        let xml = "<root><version> v.1.2.3.4 \t#100 </version></root>";
        assert_eq!(game_version(xml).unwrap(), "v.1.2.3.4 \t#100");
        assert_eq!(
            game_version("<root><version>1.2.3.4</version></root>").unwrap(),
            "1.2.3.4"
        );
        for invalid in ["", "1.2.3", "1.2.3.4\n#100", "1.2.3.4 #", "1.2.3.4 #x"] {
            assert!(game_version(&format!("<root><version>{invalid}</version></root>")).is_err());
        }
    }

    #[test]
    fn rejects_a_bundle_for_another_build() {
        let bundle = tempfile::tempdir().unwrap();
        ResourceBundle::write_manifest_with_version(
            bundle.path(),
            Default::default(),
            Some("v.1.2.3.4 #100".into()),
        )
        .unwrap();
        assert!(check_manifest(bundle.path(), "v.1.2.3.4 #100").is_err());
        let scripts = bundle.path().join("res/scripts");
        fs::create_dir_all(&scripts).unwrap();
        use wot_resources::pxml::{self, Element, Value};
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
        check_manifest(bundle.path(), "v.1.2.3.4 #100").unwrap();
        assert!(check_manifest(bundle.path(), "v.1.2.3.4 #101").is_err());
    }
}
