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

    use wot_screenplay::Actor;

    fn immersion_at(
        warning: Option<DrownWarning>,
        depth: Immersion,
        time: Duration,
    ) -> impl FnOnce(&Duration) -> DrowningTransition {
        move |&delay| advance(warning, depth, time, delay)
    }

    #[test]
    fn the_clock_runs_only_during_continuous_deep_immersion() {
        let delay = Duration::from_secs(3);
        let start = Duration::from_secs(8);
        let deadline = start + delay;
        let danger = Some(Danger { deadline });
        let driver = Actor::named("Driver").who_can(delay);
        assert_eq!(driver.asks(immersion_at(None, Dry, start)), Unchanged);
        assert_eq!(
            driver.asks(immersion_at(None, Shallow, start)),
            Changed(Some(Caution))
        );
        assert_eq!(
            driver.asks(immersion_at(Some(Caution), Shallow, deadline)),
            Unchanged
        );
        assert_eq!(
            driver.asks(immersion_at(Some(Caution), Deep, start)),
            Changed(danger)
        );
        assert_eq!(
            driver.asks(immersion_at(
                danger,
                Deep,
                deadline - Duration::from_nanos(1)
            )),
            Unchanged
        );
        assert_eq!(
            driver.asks(immersion_at(danger, Deep, deadline)),
            Drowned { deadline }
        );
        assert_eq!(
            driver.asks(immersion_at(danger, Shallow, deadline)),
            Changed(Some(Caution))
        );
        assert_eq!(
            driver.asks(immersion_at(danger, Dry, deadline)),
            Changed(None)
        );
        assert_eq!(
            driver.asks(immersion_at(Some(Caution), Deep, deadline)),
            Changed(Some(Danger {
                deadline: deadline + delay
            }))
        );
        let submerged = Actor::named("Driver without a grace period").who_can(Duration::ZERO);
        assert_eq!(
            submerged.asks(immersion_at(None, Deep, start)),
            Drowned { deadline: start }
        );
        assert_eq!(
            submerged.asks(immersion_at(None, Shallow, start)),
            Changed(Some(Caution))
        );
    }
}
