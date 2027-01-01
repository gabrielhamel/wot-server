//! Extract native DictPackers layouts and the cross-mode ValueReplay registry.
mod python;

use super::ClientResources;
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeSet;
use wot_resources::script::{AvatarRows, BattleResultLayout, ResultRow};

const COMMON: &str = "scripts/common/battle_results/battle_results_common.pyc";
const RANDOM: &str = "scripts/common/battle_results/random.pyc";
const DETAILS: &str = "scripts/common/battle_results_shared.pyc";
const MODULE_LIMIT: u64 = 128 * 1024;

pub(super) fn is_definition(path: &str) -> bool {
    path == DETAILS
        || (path.contains("scripts/common/")
            && path.contains("battle_results/")
            && path.ends_with(".pyc")
            && !path.ends_with("/__init__.pyc")
            && !path.ends_with("/battle_results_constants.pyc"))
}

struct Field {
    name: String,
    scope: String,
    descriptor: String,
}

fn descriptor(kind: &str, values: &[&str]) -> Result<String> {
    let kind = match kind {
        "None" => String::from("None"),
        "int" | "str" | "list" | "dict" | "set" | "tuple" | "float" | "bool" => {
            format!("<type '{kind}'>")
        }
        _ => bail!("Unsupported battle result type {kind}"),
    };
    let (default, packer) = match values {
        [value, "None"] => (*value, "<type 'NoneType'>"),
        [value, "ValueReplayPacker", "call"] => (*value, "<type 'instance'>"),
        [value, "MergeDictPacker", "call"] => (*value, "<class 'DictPackers.MergeDictPacker'>"),
        ["BadgesCommon", "selectedBadgesEmpty", "call", "None"] => {
            ("([], [])", "<type 'NoneType'>")
        }
        ["set", "call", "None"] => ("set([])", "<type 'NoneType'>"),
        [
            "0",
            "list",
            "len",
            "FLAG_ACTION",
            "RANGE",
            "call",
            "*",
            "None",
        ] => ("[0, 0, 0, 0]", "<type 'NoneType'>"),
        ["int", "Rating", "NONE", "call", "0.0", "tuple", "None"] => {
            ("(-500, 0.0)", "<type 'NoneType'>")
        }
        _ => bail!("Unsupported battle result default or packer {values:?}"),
    };
    Ok(format!("{kind}{default}{packer}"))
}

fn row<'a>(fields: impl Iterator<Item = &'a Field>, scopes: &[&str]) -> ResultRow {
    let mut checksum = crc32fast::Hasher::new();
    let mut names = Vec::new();
    for field in fields.filter(|f| scopes.contains(&f.scope.as_str())) {
        checksum.update(field.descriptor.as_bytes());
        names.push(field.name.clone());
    }
    ResultRow {
        checksum: checksum.finalize() as i32,
        fields: names,
    }
}

pub(crate) fn extract(client: &mut ClientResources) -> Result<BattleResultLayout> {
    python::check_details(&client.read_bounded(DETAILS, MODULE_LIMIT)?)
        .context("Read battle interaction layout")?;
    let paths = client
        .paths()
        .filter(|p| is_definition(p) && *p != DETAILS)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    ensure!(paths.len() <= 256, "Too many battle result modules");
    ensure!(
        client.contains(COMMON) && client.contains(RANDOM),
        "Missing native battle results definitions"
    );
    let mut names = BTreeSet::new();
    let mut common = Vec::new();
    let mut random = Vec::new();
    let mut pass = Vec::new();
    for path in paths {
        let module = client.read_bounded(&path, MODULE_LIMIT)?;
        python::declarations(&module, |parts, battle_pass| {
            let [name, kind, values @ .., aggregate, "ENTRY_TYPE", scope] = parts else {
                bail!("Unexpected entry in battle results schema")
            };
            names.insert(name.to_string());
            ensure!(names.len() <= 1024, "Too many ValueReplay fields");
            if *scope == "SERVER" || !matches!(path.as_str(), COMMON | RANDOM) {
                return Ok(());
            }
            ensure!(
                matches!(
                    *scope,
                    "PLAYER_INFO"
                        | "COMMON"
                        | "ACCOUNT_ALL"
                        | "ACCOUNT_SELF"
                        | "VEHICLE_ALL"
                        | "VEHICLE_SELF"
                ),
                "Unknown result scope {scope}"
            );
            let wire = descriptor(kind, values).with_context(|| format!("Decode field {name}"))?;
            let entry = Field {
                name: name.to_string(),
                scope: scope.to_string(),
                descriptor: format!("{name}{wire}{aggregate}"),
            };
            match (path.as_str(), battle_pass) {
                (RANDOM, _) => random.push(entry),
                (COMMON, true) => pass.push(entry),
                _ => common.push(entry),
            }
            Ok(())
        })
        .with_context(|| format!("Read result declarations in {path}"))?;
    }
    ensure!(
        !random.is_empty()
            && !pass.is_empty()
            && random
                .iter()
                .chain(&pass)
                .all(|f| f.scope.starts_with("ACCOUNT_")),
        "Invalid battle results definition"
    );
    let random_rows = common.iter().chain(&random).chain(&pass);
    Ok(BattleResultLayout {
        common: row(common.iter(), &["COMMON"]),
        player: row(common.iter(), &["PLAYER_INFO"]),
        vehicle: row(common.iter(), &["VEHICLE_ALL"]),
        personal_vehicle: row(common.iter(), &["VEHICLE_ALL", "VEHICLE_SELF"]),
        training: AvatarRows {
            avatar: row(common.iter(), &["ACCOUNT_ALL"]),
            personal: row(common.iter(), &["ACCOUNT_ALL", "ACCOUNT_SELF"]),
        },
        random: AvatarRows {
            avatar: row(random_rows.clone(), &["ACCOUNT_ALL"]),
            personal: row(random_rows, &["ACCOUNT_ALL", "ACCOUNT_SELF"]),
        },
        replay_fields: names.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn python_two_dict_packer_signatures_include_transport_default_packer_and_aggregate() {
        let extractor = Actor::named("Extractor").who_can(descriptor);
        let wire = extractor
            .asks(|format| format("int", &["0", "None"]))
            .unwrap();
        let data = ["credits", "xp"].map(|name| Field {
            name: name.into(),
            scope: "VEHICLE_ALL".into(),
            descriptor: format!("{name}{wire}sum"),
        });
        let result = row(data.iter(), &["VEHICLE_ALL"]);
        assert_eq!(result.fields, ["credits", "xp"]);
        assert_eq!(result.checksum, 2105011444);
        let replay = descriptor("str", &["", "ValueReplayPacker", "call"]).unwrap();
        assert_eq!(
            crc32fast::hash(format!("xpReplay{replay}skip").as_bytes()),
            457369942
        );
        assert!(descriptor("str", &["", "NewPacker", "call"]).is_err());
    }

    #[test]
    fn rejects_truncated_or_oversized_declarations_and_missing_detail_rows() {
        let mut bytes = b"\x03\xf3\r\n\0\0\0\0c".to_vec();
        bytes.extend([0; 16]);
        bytes.extend(b"s\0\0\0\0(\xff\xff\xff\xff");
        for end in 0..=bytes.len() {
            assert!(python::declarations(&bytes[..end], |_, _| Ok(())).is_err());
            assert!(python::check_details(&bytes[..end]).is_err());
        }
    }
}
