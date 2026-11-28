use super::parameters::{BattleParameters, TICK};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum OverturnStatus {
    #[default]
    Safe,
    Countdown {
        start: f64,
        deadline: f64,
    },
    Blocked,
}

impl OverturnStatus {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Countdown { .. } => "countdown",
            Self::Blocked => "blocked",
        }
    }
}

#[derive(Default)]
pub(crate) struct OverturnRecovery {
    pub(crate) status: OverturnStatus,
    next_check: Option<f64>,
}

impl OverturnRecovery {
    pub(crate) fn placement_due(
        &mut self,
        settled: bool,
        arena_time: f64,
        parameters: &BattleParameters,
    ) -> bool {
        if !settled {
            *self = Self::default();
            return false;
        }
        let checkpoint = *self
            .next_check
            .get_or_insert_with(|| arena_time + f64::from(parameters.settle_time_seconds));
        if arena_time < checkpoint {
            return false;
        }
        if self.status == OverturnStatus::Safe {
            let deadline = checkpoint + f64::from(parameters.recovery_time_seconds);
            self.status = OverturnStatus::Countdown {
                start: checkpoint,
                deadline,
            };
            self.next_check = Some(deadline);
            return arena_time >= deadline;
        }
        true
    }

    pub(crate) fn placement_result(&mut self, placed: bool, arena_time: f64) {
        if placed {
            *self = Self::default();
        } else {
            self.status = OverturnStatus::Blocked;
            self.next_check = Some(arena_time + TICK.as_secs_f64());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_support_deadline_cancellation_and_blocked_retries_share_the_arena_clock() {
        let parameters = BattleParameters::default();
        let mut recovery = OverturnRecovery::default();
        assert!(!recovery.placement_due(true, 100.0, &parameters));
        assert!(!recovery.placement_due(true, 102.9, &parameters));
        assert_eq!(recovery.status, OverturnStatus::Safe);
        assert!(!recovery.placement_due(true, 103.0, &parameters));
        assert_eq!(
            recovery.status,
            OverturnStatus::Countdown {
                start: 103.0,
                deadline: 118.0
            }
        );
        assert!(!recovery.placement_due(false, 116.0, &parameters));
        assert_eq!(recovery.status, OverturnStatus::Safe);
        assert!(!recovery.placement_due(true, 119.0, &parameters));
        assert!(!recovery.placement_due(true, 136.9, &parameters));
        assert!(recovery.placement_due(true, 137.0, &parameters));
        recovery.placement_result(false, 137.0);
        assert_eq!(recovery.status, OverturnStatus::Blocked);
        assert!(!recovery.placement_due(true, 137.01, &parameters));
        assert!(recovery.placement_due(true, 137.0 + TICK.as_secs_f64(), &parameters));
        recovery.placement_result(true, 137.2);
        assert_eq!(recovery.status, OverturnStatus::Safe);
    }

    #[test]
    fn zero_delays_recover_immediately_and_keep_blocked_queries_bounded() {
        let parameters = BattleParameters {
            settle_time_seconds: 0.0,
            recovery_time_seconds: 0.0,
            ..Default::default()
        };
        let mut recovery = OverturnRecovery::default();
        assert!(recovery.placement_due(true, 0.0, &parameters));
        recovery.placement_result(false, 0.0);
        assert!(!recovery.placement_due(true, 0.0, &parameters));
        assert!(!recovery.placement_due(false, 1.0, &parameters));
        assert_eq!(recovery.status, OverturnStatus::Safe);
    }
}
