use super::{MAGIC, read_u32};
use anyhow::{Context, Result, ensure};
use serde::de::{Error, IgnoredAny};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

const MAX_RESULTS_BYTES: usize = 2 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
pub struct Scores {
    common: Outcome,
    #[serde(rename(deserialize = "personal"), deserialize_with = "recorder")]
    recorder: Recorder,
    vehicles: BTreeMap<u32, [Vehicle; 1]>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Outcome {
    winner_team: u8,
    finish_reason: u8,
    duration: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Recorder {
    #[serde(flatten)]
    vehicle: Vehicle,
    #[serde(rename = "originalXP")]
    original_xp: u32,
    original_credits: u32,
    #[serde(rename = "originalFreeXP")]
    original_free_xp: u32,
    #[serde(rename = "freeXP")]
    free_xp: u32,
    #[serde(rename = "tmenXP")]
    crew_xp: u32,
    auto_repair_cost: u32,
    auto_load_cost: [u32; 2],
    auto_equip_cost: [u32; 3],
    auto_equip_boosters_cost: [u32; 3],
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Vehicle {
    type_comp_descr: u32,
    team: u8,
    health: i32,
    life_time: u32,
    death_reason: i8,
    shots: u32,
    direct_hits: u32,
    direct_hits_received: u32,
    piercings: u32,
    damage_dealt: u32,
    damage_received: u32,
    damage_blocked_by_armor: u32,
    damage_assisted_radio: u32,
    damage_assisted_track: u32,
    damage_assisted_stun: u32,
    spotted: u32,
    kills: u32,
    achievements: Vec<u32>,
    #[serde(rename = "achievementXP")]
    achievement_xp: u32,
    achievement_credits: u32,
    xp: u32,
    credits: u32,
}

fn recorder<'de, D: Deserializer<'de>>(input: D) -> Result<Recorder, D::Error> {
    let mut personal = BTreeMap::<String, serde_json::Value>::deserialize(input)?;
    personal.remove("avatar");
    let Some((key, vehicle)) = personal.pop_first() else {
        return Err(D::Error::custom("missing recorder vehicle"));
    };
    let row: Recorder = serde_json::from_value(vehicle).map_err(D::Error::custom)?;
    if !personal.is_empty() || key.parse().ok() != Some(row.vehicle.type_comp_descr) {
        return Err(D::Error::custom("expected one matching recorder vehicle"));
    }
    Ok(row)
}

pub fn open(path: &Path) -> Result<Scores> {
    read(File::open(path)?)
}

fn read(mut input: impl Read + Seek) -> Result<Scores> {
    ensure!(read_u32(&mut input)? == MAGIC, "invalid replay magic");
    ensure!(read_u32(&mut input)? == 2, "expected a final results block");
    let header = read_u32(&mut input)?;
    input.seek_relative(i64::from(header))?;
    let size = read_u32(&mut input)? as usize;
    ensure!(size <= MAX_RESULTS_BYTES, "oversized results block");
    let mut data = vec![0; size];
    input
        .read_exact(&mut data)
        .context("truncated results block")?;
    let (scores, _, _): (Scores, IgnoredAny, IgnoredAny) =
        serde_json::from_slice(&data).context("invalid final results")?;
    ensure!(!scores.vehicles.is_empty(), "missing vehicle scores");
    Ok(scores)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use wot_screenplay::Actor;

    #[test]
    fn scores_separate_public_and_final_rewards() -> Result<()> {
        let analyst = Actor::named("Replay analyst").who_can(Path::new(env!("CARGO_MANIFEST_DIR")));
        for (id, team, winner, base, xp, credits) in [
            (1806, 2, 1, 1478, 2217, 68399),
            (1809, 1, 1, 1170, 10793, 118101),
            (1995, 2, 2, 1476, 2546, 135411),
        ] {
            let file = format!("../../docs/replay-samples/wotlytics-{id}.wotreplay");
            let scores = analyst.asks(|root| open(&root.join(file)))?;
            let recorder = scores.recorder;
            assert_eq!(scores.common.winner_team, winner);
            assert_eq!(scores.vehicles.len(), 30);
            assert_eq!(recorder.vehicle.team, team);
            assert_eq!(recorder.original_xp, base);
            assert_eq!(recorder.vehicle.xp, xp);
            assert_eq!(recorder.vehicle.credits, credits);
            assert!(scores.vehicles.values().any(|[vehicle]| {
                vehicle.team == team
                    && vehicle.xp == base
                    && vehicle.credits == recorder.original_credits
            }));
        }
        Ok(())
    }

    #[test]
    fn rejects_missing_truncated_oversized_and_invalid_results() {
        let analyst = Actor::named("Replay analyst").who_can(read);
        for (count, size) in [(1, 2), (2, 3), (2, u32::MAX), (2, 2)] {
            let mut input = [MAGIC, count, 0, size]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>();
            input.extend(b"{}");
            assert!(analyst.reads(Cursor::new(input)).is_err());
        }
    }
}
