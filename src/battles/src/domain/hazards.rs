use std::time::Duration;

pub(crate) struct DrowningExpiry {
    pub(crate) deadline: Duration,
    pub(crate) track_attacker: Option<u32>,
    pub(crate) pusher: Option<u32>,
}

pub(crate) struct RoofCountdown {
    pub(crate) start_seconds: f64,
    pub(crate) deadline_seconds: f64,
    pub(crate) pusher: Option<u32>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum HazardDeath {
    Drowning {
        attacker: u32,
    },
    Overturn {
        attacker: u32,
        duration_seconds: f64,
    },
}

impl HazardDeath {
    pub(crate) fn resolve(
        vehicle: u32,
        arena_time: Duration,
        drowning: Option<&DrowningExpiry>,
        roof: Option<RoofCountdown>,
    ) -> Option<Self> {
        if let Some(roof) = roof
            && roof.deadline_seconds <= arena_time.as_secs_f64()
            && let Ok(deadline) = Duration::try_from_secs_f64(roof.deadline_seconds)
            && drowning.is_none_or(|drowning| deadline < drowning.deadline)
        {
            return Some(Self::Overturn {
                attacker: roof.pusher.unwrap_or(vehicle),
                duration_seconds: roof.deadline_seconds - roof.start_seconds,
            });
        }
        drowning.map(|drowning| Self::Drowning {
            attacker: drowning
                .track_attacker
                .or(drowning.pusher)
                .unwrap_or(vehicle),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roof(deadline_seconds: f64, pusher: Option<u32>) -> RoofCountdown {
        RoofCountdown {
            start_seconds: 0.0,
            deadline_seconds,
            pusher,
        }
    }

    use wot_screenplay::Actor;

    fn death_of(
        vehicle: u32,
        drowning: Option<&DrowningExpiry>,
        overturned: Option<RoofCountdown>,
    ) -> impl FnOnce(&Duration) -> Option<HazardDeath> {
        move |&now| HazardDeath::resolve(vehicle, now, drowning, overturned)
    }

    #[test]
    fn earlier_hazard_wins_and_drowning_wins_a_tie() {
        let drowning = DrowningExpiry {
            deadline: Duration::from_secs(1),
            track_attacker: Some(12),
            pusher: Some(13),
        };
        let now = Duration::from_millis(1050);
        let referee = Actor::named("Referee").who_can(now);
        let decide =
            |deadline| referee.asks(death_of(5, Some(&drowning), Some(roof(deadline, Some(21)))));
        assert_eq!(
            decide(0.99),
            Some(HazardDeath::Overturn {
                attacker: 21,
                duration_seconds: 0.99
            })
        );
        assert_eq!(decide(1.0), Some(HazardDeath::Drowning { attacker: 12 }));
        assert_eq!(decide(1.01), Some(HazardDeath::Drowning { attacker: 12 }));
    }

    #[test]
    fn a_single_hazard_uses_its_own_credit_and_deadline() {
        let now = Duration::from_secs(2);
        let referee = Actor::named("Referee").who_can(now);
        let mut drowning = DrowningExpiry {
            deadline: now,
            track_attacker: None,
            pusher: Some(13),
        };
        assert_eq!(
            referee.asks(death_of(5, Some(&drowning), None)),
            Some(HazardDeath::Drowning { attacker: 13 })
        );
        drowning.pusher = None;
        assert_eq!(
            referee.asks(death_of(5, Some(&drowning), None)),
            Some(HazardDeath::Drowning { attacker: 5 })
        );
        assert_eq!(referee.asks(death_of(5, None, Some(roof(3.0, None)))), None);
        assert_eq!(
            referee.asks(death_of(5, None, Some(roof(2.0, None)))),
            Some(HazardDeath::Overturn {
                attacker: 5,
                duration_seconds: 2.0
            })
        );
    }
}
