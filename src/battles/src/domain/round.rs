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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RoundOutcome {
    Elimination(RoundWinner),
    TimeLimit,
    Technical,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoundEvent {
    VehicleDestroyed,
    ParticipantDeparted,
}

impl RoundEvent {
    fn outcome(self, surviving_teams: impl Iterator<Item = u8>) -> Option<RoundOutcome> {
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

    pub fn close(&mut self, now: Instant) -> bool {
        if self.outcome.is_some() {
            return false;
        }
        self.finish(now, RoundOutcome::Technical);
        true
    }

    pub fn ended(&self, now: Instant) -> bool {
        matches!(self.phase, RoundPhase::Finished) && now >= self.deadline
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn round_starts_on_readiness_or_timeout_and_ends_after_selected_duration() {
        let now = Instant::now();
        let duration = Duration::from_secs(300);
        let parameters = BattleParameters::default();
        let load_timeout = Duration::from_secs(parameters.load_timeout_seconds);
        for (ready, loaded) in [(true, now), (false, now + load_timeout)] {
            let mut referee =
                Actor::named("Referee").who_can(Round::new(now, duration, &parameters));
            assert!(!referee.attempts_to(|round| round.advance(now, false)));
            assert!(referee.attempts_to(|round| round.advance(loaded, ready)));
            assert!(matches!(
                referee.asks(|round| round.phase),
                RoundPhase::Countdown
            ));
            assert_eq!(
                referee.asks(|round| round.deadline),
                loaded + Duration::from_secs(parameters.countdown_seconds)
            );
            let start = referee.asks(|round| round.deadline);
            assert!(referee.attempts_to(|round| round.advance(start, false)));
            assert!(matches!(
                referee.asks(|round| round.phase),
                RoundPhase::Battle
            ));
            assert_eq!(referee.asks(Round::outcome), None);
            assert_eq!(referee.asks(|round| round.deadline), start + duration);
            assert!(
                !referee.attempts_to(
                    |round| round.advance(round.deadline - Duration::from_secs(1), true)
                )
            );
            assert!(referee.attempts_to(|round| round.advance(round.deadline, false)));
            assert!(matches!(
                referee.asks(|round| round.phase),
                RoundPhase::Finished
            ));
            assert_eq!(referee.asks(Round::outcome), Some(RoundOutcome::TimeLimit));
            assert!(!referee.asks(|round| round.ended(round.deadline - Duration::from_secs(1))));
            assert!(referee.asks(|round| round.ended(round.deadline)));
        }
    }

    #[test]
    fn closing_an_unfinished_round_produces_a_technical_draw_once() {
        let now = Instant::now();
        let mut referee = Actor::named("Referee").who_can(Round::new(
            now,
            Duration::from_secs(300),
            &BattleParameters::default(),
        ));
        referee.attempts_to(|round| round.close(now));
        assert_eq!(referee.asks(Round::outcome), Some(RoundOutcome::Technical));
        let end = referee.asks(|round| round.deadline);
        referee.attempts_to(|round| round.close(now + Duration::from_secs(1)));
        assert_eq!(referee.asks(|round| round.deadline), end);
    }

    #[test]
    fn departures_can_end_a_loading_round_and_its_result_is_final() {
        let now = Instant::now();
        let parameters = BattleParameters::default();
        let mut referee =
            Actor::named("Referee").who_can(Round::new(now, Duration::from_secs(300), &parameters));
        let outcome = RoundOutcome::Elimination(RoundWinner::TeamTwo);
        assert!(!referee.attempts_to(|round| round.finish_if_decided(
            now,
            RoundEvent::VehicleDestroyed,
            [2].into_iter()
        )));
        assert!(referee.attempts_to(|round| round.finish_if_decided(
            now,
            RoundEvent::ParticipantDeparted,
            [2].into_iter()
        )));
        assert!(!referee.attempts_to(|round| round.finish_if_decided(
            now,
            RoundEvent::ParticipantDeparted,
            [].into_iter()
        )));
        assert_eq!(referee.asks(Round::outcome), Some(outcome));
        referee.attempts_to(|round| round.close(now + Duration::from_secs(1)));
        assert_eq!(
            referee.asks(|round| round.deadline),
            now + Duration::from_secs(parameters.results_seconds)
        );
        assert!(!referee.attempts_to(|round| round.advance(round.deadline, true)));
        assert!(referee.asks(|round| round.ended(round.deadline)));
        assert_eq!(referee.asks(Round::outcome), Some(outcome));
    }

    fn standings(teams: &[u8]) -> impl FnOnce(&RoundEvent) -> Option<RoundOutcome> {
        move |cause| cause.outcome(teams.iter().copied())
    }

    #[test]
    fn combat_and_departure_resolve_the_same_standings_according_to_their_cause() {
        let destruction = Actor::named("Destruction referee").who_can(RoundEvent::VehicleDestroyed);
        let departure = Actor::named("Departure referee").who_can(RoundEvent::ParticipantDeparted);
        let team_one = Some(RoundOutcome::Elimination(RoundWinner::TeamOne));
        let team_two = Some(RoundOutcome::Elimination(RoundWinner::TeamTwo));
        for cause in [&destruction, &departure] {
            assert_eq!(cause.asks(standings(&[1, 2])), None);
            assert_eq!(cause.asks(standings(&[1])), team_one);
        }
        assert_eq!(destruction.asks(standings(&[2])), team_two);
        assert_eq!(departure.asks(standings(&[2])), team_two);
        assert_eq!(
            destruction.asks(standings(&[])),
            Some(RoundOutcome::Elimination(RoundWinner::Draw))
        );
        assert_eq!(
            departure.asks(standings(&[])),
            Some(RoundOutcome::Technical)
        );
    }
}
