#![forbid(unsafe_code)]

use anyhow::{Context, Result, ensure};
use bot_skill4ltu::domain::{History, Pose};
use flate2::read::ZlibDecoder;
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    path::Path,
};
use wot_replay::{POSITION, Replay};

fn latest<T: Copy>(values: &[(u32, T)], time: u32) -> Option<(u32, T)> {
    values
        .get(values.partition_point(|(t, _)| *t <= time).checked_sub(1)?)
        .copied()
}

fn rows(path: &Path, out: &mut impl Write) -> Result<()> {
    let (replay, header) = Replay::open_with_header::<Value>(path)?;
    if header["battleType"] != 1 {
        return Ok(());
    }
    let player = header["playerName"].as_str().context("missing recorder")?;
    let mut ids = header["vehicles"]
        .as_object()
        .context("missing roster")?
        .iter()
        .filter(|(_, v)| v["name"] == player);
    let id = ids.next().context("unknown recorder")?.0.parse::<u32>()?;
    ensure!(ids.next().is_none(), "ambiguous recorder");
    let mut start = None;
    let mut end = None;
    let mut poses = Vec::new();
    let mut controls = Vec::new();
    for record in replay.records() {
        let r = record?;
        if !matches!(r.kind, POSITION | 7 | 8) {
            continue;
        }
        ensure!((0.0..=7200.).contains(&r.clock_seconds), "invalid time");
        let time = (r.clock_seconds * 1000.).round() as u32;
        let mut data = r.payload;
        let mut word = || -> io::Result<u32> {
            let mut bytes = [0; 4];
            data.read_exact(&mut bytes)?;
            Ok(u32::from_le_bytes(bytes))
        };
        let entity = word()?;
        if r.kind == POSITION {
            if entity == id {
                let p = r.position()?;
                if p.secondary_id == 0 {
                    let [x, _, z] = p.position_xyz;
                    let [yaw, pitch, roll] = p.yaw_pitch_roll;
                    poses.push((
                        time,
                        Pose {
                            x,
                            z,
                            yaw,
                            pitch,
                            roll,
                        },
                    ));
                }
            }
            continue;
        }
        let index = word()?;
        let size = word()?;
        ensure!(size as usize == data.len(), "invalid event length");
        match (r.kind, index, data) {
            (7, 15, [_, flags]) if entity == id => controls.push((time, *flags)),
            (8, 4, [lo, hi, ..])
                if entity == id && size == 10 && i16::from_le_bytes([*lo, *hi]) <= 0 =>
            {
                end = Some(time);
                break;
            }
            (8, 58, [3, len, compressed @ ..]) if usize::from(*len) == compressed.len() => {
                let mut prefix = [0; 5];
                ZlibDecoder::new(compressed).read_exact(&mut prefix)?;
                match prefix {
                    [128, 2, b'(', b'K', 3] => start = Some(time),
                    [128, 2, b'(', b'K', 4] => {
                        end = Some(time);
                        break;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let start = start.context("missing active phase")?;
    if start == 0 {
        eprintln!("Skipping uncertain clock {}", path.display());
        return Ok(());
    }
    let end = end.context("missing end")?;
    ensure!(
        start < end && poses.is_sorted_by_key(|x| x.0) && controls.is_sorted_by_key(|x| x.0),
        "invalid timeline"
    );
    let sample = |t| {
        latest(&poses, t)
            .filter(|(at, _)| t - at <= 250)
            .map(|(_, pose)| pose)
    };
    let mut history = History::default();
    for t in (start..end.saturating_sub(3000)).step_by(200) {
        let Some(pose) = sample(t) else { continue };
        let Some(window) = history.observe(t, pose) else {
            continue;
        };
        let (Some((_, flags)), Some(future)) = (latest(&controls, t + 200), sample(t + 3000))
        else {
            continue;
        };
        if flags > 10 || flags & 3 == 3 {
            continue;
        }
        let [forward, right] = pose.displacement(future);
        serde_json::to_writer(
            &mut *out,
            &(t, window, flags & 3, flags >> 2, forward, right),
        )?;
        writeln!(out)?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let path = std::env::args_os().nth(1).context("expected replay path")?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    rows(Path::new(&path), &mut out)?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bot_skill4ltu::domain::Window;

    #[test]
    fn sample_ends_before_death_and_excludes_uncertain_starts() -> Result<()> {
        let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/replay-samples");
        let mut data = Vec::new();
        rows(&corpus.join("wotlytics-1746.wotreplay"), &mut data)?;
        assert!(data.is_empty());
        rows(&corpus.join("wotlytics-1725.wotreplay"), &mut data)?;
        let samples = std::str::from_utf8(&data)?.lines().collect::<Vec<_>>();
        assert_eq!(samples.len(), 2287);
        let mut previous = None;
        for row in samples {
            let (time, window, throttle, steering, _, _): (u32, Window, u8, u8, f32, f32) =
                serde_json::from_str(row)?;
            assert!((32500..489795).contains(&time));
            assert!(throttle <= 2 && steering <= 2);
            if let Some((before, last)) = previous
                && time == before + 200
            {
                assert_eq!(window[8], last);
            }
            previous = Some((time, window[9]));
        }
        Ok(())
    }
}
