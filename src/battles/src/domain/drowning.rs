use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrowningTransition {
    Unchanged,
    Started { deadline: Duration },
    Surfaced,
    Drowned,
}

pub(crate) fn advance(
    deadline: Option<Duration>,
    immersed: bool,
    arena_time: Duration,
    submersion_time: Duration,
) -> DrowningTransition {
    use DrowningTransition::*;

    match (deadline, immersed) {
        (Some(_), false) => Surfaced,
        (Some(end), true) if arena_time >= end => Drowned,
        (None, true) if submersion_time.is_zero() => Drowned,
        (None, true) => Started {
            deadline: arena_time.saturating_add(submersion_time),
        },
        _ => Unchanged,
    }
}

#[cfg(test)]
mod tests {
    use super::{DrowningTransition::*, *};

    #[test]
    fn continuous_submersion_expires_at_the_deadline_and_surfacing_cancels_it() {
        let delay = Duration::from_secs(3);
        let start = Duration::from_secs(8);
        let end = Duration::from_secs(11);
        assert_eq!(advance(None, false, start, delay), Unchanged);
        assert_eq!(advance(None, true, start, delay), Started { deadline: end });
        assert_eq!(
            advance(Some(end), true, end - Duration::from_nanos(1), delay),
            Unchanged
        );
        assert_eq!(advance(Some(end), true, end, delay), Drowned);
        assert_eq!(advance(Some(end), false, end, delay), Surfaced);
        assert_eq!(
            advance(None, true, end, delay),
            Started {
                deadline: end + delay
            }
        );
    }

    #[test]
    fn zero_duration_drowns_on_first_immersion() {
        assert_eq!(advance(None, true, Duration::ZERO, Duration::ZERO), Drowned);
        assert_eq!(
            advance(None, false, Duration::ZERO, Duration::ZERO),
            Unchanged
        );
    }
}
