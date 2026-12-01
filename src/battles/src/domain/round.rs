use std::time::{Duration, Instant};

use super::parameters::BattleParameters;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoundPhase {
    Loading,
    Countdown,
    Battle,
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RoundWinner {
    Draw,
    TeamOne,
    TeamTwo,
}

impl RoundWinner {
    fn from_team(team: u8) -> Self {
        match team {
            1 => Self::TeamOne,
            2 => Self::TeamTwo,
            _ => Self::Draw,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RoundOutcome {
    Elimination(RoundWinner),
    TimeLimit,
    Technical,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoundEvent {
    ProjectileImpact { firing_team: u8 },
    VehicleDestroyed,
    ParticipantDeparted,
}

impl RoundEvent {
    fn outcome(self, mut surviving_teams: impl Iterator<Item = u8>) -> Option<RoundOutcome> {
        if let Self::ProjectileImpact { firing_team } = self {
            return surviving_teams
                .all(|team| team == firing_team)
                .then(|| RoundOutcome::Elimination(RoundWinner::from_team(firing_team)));
        }

        let mut team_one = false;
        let mut team_two = false;
        for team in surviving_teams {
            team_one |= team == 1;
            team_two |= team == 2;
            if team_one && team_two {
                return None;
            }
        }
        Some(if team_one {
            RoundOutcome::Elimination(RoundWinner::TeamOne)
        } else if team_two {
            RoundOutcome::Elimination(RoundWinner::TeamTwo)
        } else if self == Self::ParticipantDeparted {
            RoundOutcome::Technical
        } else {
            RoundOutcome::Elimination(RoundWinner::Draw)
        })
    }
}

pub(crate) struct Round {
    pub phase: RoundPhase,
    outcome: Option<RoundOutcome>,
    pub deadline: Instant,
    pub phase_length: Duration,
    round_length: Duration,
    pub load_timeout: Duration,
    countdown: Duration,
    results: Duration,
}

impl Round {
    pub fn new(now: Instant, round_length: Duration, parameters: &BattleParameters) -> Self {
        let load_timeout = Duration::from_secs(parameters.load_timeout_seconds);
        Self {
            phase: RoundPhase::Loading,
            outcome: None,
            deadline: now + load_timeout,
            phase_length: load_timeout,
            load_timeout,
            countdown: Duration::from_secs(parameters.countdown_seconds),
            results: Duration::from_secs(parameters.results_seconds),
            round_length,
        }
    }

    pub fn advance(&mut self, now: Instant, all_ready: bool) -> bool {
        let (phase, length) = match self.phase {
            RoundPhase::Loading if all_ready || now >= self.deadline => {
                (RoundPhase::Countdown, self.countdown)
            }
            RoundPhase::Countdown if now >= self.deadline => {
                (RoundPhase::Battle, self.round_length)
            }
            RoundPhase::Battle if now >= self.deadline => {
                self.finish(now, RoundOutcome::TimeLimit);
                return true;
            }
            _ => return false,
        };
        self.phase = phase;
        self.deadline = now + length;
        self.phase_length = length;
        true
    }

    pub fn finish_if_decided(
        &mut self,
        now: Instant,
        event: RoundEvent,
        surviving_teams: impl Iterator<Item = u8>,
    ) -> bool {
        if self.phase == RoundPhase::Finished
            || (self.phase != RoundPhase::Battle && event != RoundEvent::ParticipantDeparted)
        {
            return false;
        }
        let Some(outcome) = event.outcome(surviving_teams) else {
            return false;
        };
        self.finish(now, outcome);
        true
    }

    fn finish(&mut self, now: Instant, outcome: RoundOutcome) {
        self.phase = RoundPhase::Finished;
        self.outcome = Some(outcome);
        self.deadline = now + self.results;
        self.phase_length = self.results;
    }

    pub fn outcome(&self) -> Option<RoundOutcome> {
        self.outcome
    }

    pub fn outcome_on_last_departure(&self) -> RoundOutcome {
        self.outcome.unwrap_or(RoundOutcome::Technical)
    }

    pub fn ended(&self, now: Instant) -> bool {
        matches!(self.phase, RoundPhase::Finished) && now >= self.deadline
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_starts_on_readiness_or_timeout_and_ends_after_selected_duration() {
        let now = Instant::now();
        let duration = Duration::from_secs(300);
        let parameters = BattleParameters::default();
        let load_timeout = Duration::from_secs(parameters.load_timeout_seconds);
        for (ready, loaded) in [(true, now), (false, now + load_timeout)] {
            let mut round = Round::new(now, duration, &parameters);
            assert!(!round.advance(now, false));
            assert!(round.advance(loaded, ready));
            assert!(matches!(round.phase, RoundPhase::Countdown));
            assert_eq!(
                round.deadline,
                loaded + Duration::from_secs(parameters.countdown_seconds)
            );
            let start = round.deadline;
            assert!(round.advance(start, false));
            assert!(matches!(round.phase, RoundPhase::Battle));
            assert_eq!(round.outcome(), None);
            assert_eq!(round.deadline, start + duration);
            assert!(!round.advance(round.deadline - Duration::from_secs(1), true));
            assert!(round.advance(round.deadline, false));
            assert!(matches!(round.phase, RoundPhase::Finished));
            assert_eq!(round.outcome(), Some(RoundOutcome::TimeLimit));
            assert!(!round.ended(round.deadline - Duration::from_secs(1)));
            assert!(round.ended(round.deadline));
        }
    }

    #[test]
    fn departures_can_end_a_loading_round_and_its_result_is_final() {
        let now = Instant::now();
        let parameters = BattleParameters::default();
        let mut round = Round::new(now, Duration::from_secs(300), &parameters);
        let outcome = RoundOutcome::Elimination(RoundWinner::TeamTwo);
        assert_eq!(round.outcome_on_last_departure(), RoundOutcome::Technical);
        assert!(!round.finish_if_decided(now, RoundEvent::VehicleDestroyed, [2].into_iter()));
        assert!(!round.finish_if_decided(
            now,
            RoundEvent::ProjectileImpact { firing_team: 2 },
            [2].into_iter()
        ));
        assert!(round.finish_if_decided(now, RoundEvent::ParticipantDeparted, [2].into_iter()));
        assert!(!round.finish_if_decided(now, RoundEvent::ParticipantDeparted, [].into_iter()));
        assert_eq!(round.outcome(), Some(outcome));
        assert_eq!(round.outcome_on_last_departure(), outcome);
        assert_eq!(
            round.deadline,
            now + Duration::from_secs(parameters.results_seconds)
        );
        assert!(!round.advance(round.deadline, true));
        assert!(round.ended(round.deadline));
        assert_eq!(round.outcome(), Some(outcome));
    }

    #[test]
    fn combat_and_departure_resolve_the_same_standings_according_to_their_cause() {
        let firing = RoundEvent::ProjectileImpact { firing_team: 1 };
        let destruction = RoundEvent::VehicleDestroyed;
        let departure = RoundEvent::ParticipantDeparted;
        let team_one = Some(RoundOutcome::Elimination(RoundWinner::TeamOne));
        let team_two = Some(RoundOutcome::Elimination(RoundWinner::TeamTwo));
        for cause in [firing, destruction, departure] {
            assert_eq!(cause.outcome([1, 2].into_iter()), None);
            assert_eq!(cause.outcome([1].into_iter()), team_one);
        }
        assert_eq!(firing.outcome([2].into_iter()), None);
        assert_eq!(destruction.outcome([2].into_iter()), team_two);
        assert_eq!(departure.outcome([2].into_iter()), team_two);
        assert_eq!(firing.outcome([].into_iter()), team_one);
        assert_eq!(
            destruction.outcome([].into_iter()),
            Some(RoundOutcome::Elimination(RoundWinner::Draw))
        );
        assert_eq!(
            departure.outcome([].into_iter()),
            Some(RoundOutcome::Technical)
        );
    }
}
