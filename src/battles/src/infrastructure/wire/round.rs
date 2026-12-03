use std::{
    io::Write,
    time::{Duration, Instant},
};

use anyhow::Result;
use wot_platform::client_formats::pickle::{self, Value};

use super::super::{ArenaDelivery, AvatarUpdate, ParticipantId, TICK};
use crate::domain::round::{Round, RoundOutcome, RoundPhase, RoundWinner};

const ARENA_PERIOD: u8 = 3;
const AFTERBATTLE_PERIOD: Duration = Duration::from_secs(60);

pub(in crate::infrastructure) fn round_outcome_fields(outcome: RoundOutcome) -> (i8, u8) {
    match outcome {
        RoundOutcome::Elimination(winner) => (
            match winner {
                RoundWinner::Draw => 0,
                RoundWinner::TeamOne => 1,
                RoundWinner::TeamTwo => 2,
            },
            1,
        ),
        RoundOutcome::TimeLimit => (0, 3),
        RoundOutcome::Technical => (0, 5),
    }
}

pub(in crate::infrastructure) struct PeriodClock {
    phase: RoundPhase,
    length: Duration,
    end: Duration,
}

impl PeriodClock {
    pub(in crate::infrastructure) fn at(round: &Round, tick: u32, now: Instant) -> Self {
        let length = if round.phase == RoundPhase::Finished {
            AFTERBATTLE_PERIOD
        } else {
            round.phase_length
        };
        let end = TICK
            .saturating_mul(tick)
            .saturating_add(round.deadline.saturating_duration_since(now))
            .saturating_add(length.saturating_sub(round.phase_length));
        Self {
            phase: round.phase,
            length,
            end,
        }
    }

    pub(in crate::infrastructure) fn playing_deadline_ms(&self) -> Option<u64> {
        matches!(self.phase, RoundPhase::Countdown | RoundPhase::Battle)
            .then(|| u64::try_from(self.end.as_millis()).unwrap_or(u64::MAX))
    }
}

pub(in crate::infrastructure) fn send_round_period(
    delivery: &mut impl ArenaDelivery,
    participant: ParticipantId,
    round: &Round,
    tick: u32,
    now: Instant,
) -> Result<()> {
    let clock = PeriodClock::at(round, tick, now);
    if let Some(peer) = delivery.bot(participant) {
        peer.phase_ends_at_ms = clock.playing_deadline_ms();
        return Ok(());
    }
    let (period, extra, outcome) = match round.phase {
        RoundPhase::Loading => return Ok(()),
        RoundPhase::Countdown => (2, Value::List(Vec::new()), None),
        RoundPhase::Battle => (3, Value::List(Vec::new()), None),
        RoundPhase::Finished => {
            let (winner, reason) =
                round_outcome_fields(round.outcome().unwrap_or(RoundOutcome::TimeLimit));
            let extra = wot_platform::pickle!(((i32::from(winner)), (i32::from(reason))));
            (4, extra, Some((winner, reason)))
        }
    };
    let end = clock.end.as_secs_f64();
    let length = if round.phase == RoundPhase::Finished {
        Value::F64(clock.length.as_secs_f64())
    } else {
        Value::I64(clock.length.as_secs() as i64)
    };
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&pickle::to_bytes(&wot_platform::pickle!((
        (period),
        (end),
        (length),
        (extra)
    ))))?;
    if let Some((winner, reason)) = outcome {
        delivery.send_avatar(participant, AvatarUpdate::RoundFinished { winner, reason })?;
    }
    delivery.send_avatar(
        participant,
        AvatarUpdate::Arena {
            kind: ARENA_PERIOD,
            data: encoder.finish()?,
        },
    )?;
    Ok(())
}
