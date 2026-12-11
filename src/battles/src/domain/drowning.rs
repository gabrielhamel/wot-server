use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrownWarning {
    Caution,
    Danger { deadline: Duration },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Immersion {
    Dry,
    Shallow,
    Deep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrowningTransition {
    Unchanged,
    Changed(Option<DrownWarning>),
    Drowned { deadline: Duration },
}

pub(crate) fn advance(
    current: Option<DrownWarning>,
    immersion: Immersion,
    arena_time: Duration,
    submersion_time: Duration,
) -> DrowningTransition {
    use DrownWarning::*;
    use DrowningTransition::*;

    let next = match immersion {
        Immersion::Dry => None,
        Immersion::Shallow => Some(Caution),
        Immersion::Deep => {
            let deadline = match current {
                Some(Danger { deadline }) => deadline,
                _ => arena_time.saturating_add(submersion_time),
            };
            if arena_time >= deadline {
                return Drowned { deadline };
            }
            Some(Danger { deadline })
        }
    };
    if next == current {
        Unchanged
    } else {
        Changed(next)
    }
}

#[cfg(test)]
mod tests {
    use super::{DrownWarning::*, DrowningTransition::*, Immersion::*, *};

    #[test]
    fn the_clock_runs_only_during_continuous_deep_immersion() {
        let delay = Duration::from_secs(3);
        let start = Duration::from_secs(8);
        let deadline = start + delay;
        let danger = Some(Danger { deadline });
        assert_eq!(advance(None, Dry, start, delay), Unchanged);
        assert_eq!(advance(None, Shallow, start, delay), Changed(Some(Caution)));
        assert_eq!(advance(Some(Caution), Shallow, deadline, delay), Unchanged);
        assert_eq!(advance(Some(Caution), Deep, start, delay), Changed(danger));
        assert_eq!(
            advance(danger, Deep, deadline - Duration::from_nanos(1), delay),
            Unchanged
        );
        assert_eq!(advance(danger, Deep, deadline, delay), Drowned { deadline });
        assert_eq!(
            advance(danger, Shallow, deadline, delay),
            Changed(Some(Caution))
        );
        assert_eq!(advance(danger, Dry, deadline, delay), Changed(None));
        assert_eq!(
            advance(Some(Caution), Deep, deadline, delay),
            Changed(Some(Danger {
                deadline: deadline + delay
            }))
        );
        assert_eq!(
            advance(None, Deep, start, Duration::ZERO),
            Drowned { deadline: start }
        );
        assert_eq!(
            advance(None, Shallow, start, Duration::ZERO),
            Changed(Some(Caution))
        );
    }
}
