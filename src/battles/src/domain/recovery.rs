use super::parameters::{BattleParameters, TICK};

#[derive(Clone, Copy)]
pub(crate) struct SideFactors {
    pub(crate) reload_time: f32,
    pub(crate) turret_rotation: f32,
    pub(crate) gun_rotation: f32,
    pub(crate) aiming_time: f32,
    pub(crate) dispersion: f32,
    pub(crate) vision: f32,
    pub(crate) firing_allowed: bool,
}

impl SideFactors {
    pub(crate) const UPRIGHT: Self = Self {
        reload_time: 1.0,
        turret_rotation: 1.0,
        gun_rotation: 1.0,
        aiming_time: 1.0,
        dispersion: 1.0,
        vision: 1.0,
        firing_allowed: true,
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum OverturnStatus {
    #[default]
    Safe,
    OnSide {
        countdown: Option<[f64; 2]>,
    },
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
            Self::OnSide { .. } => "on_side",
            Self::Countdown { .. } => "countdown",
            Self::Blocked => "blocked",
        }
    }
    pub(crate) fn countdown(self) -> Option<[f64; 2]> {
        match self {
            Self::Countdown { start, deadline } => Some([start, deadline]),
            Self::OnSide { countdown } => countdown,
            _ => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct OverturnRecovery {
    pub(crate) status: OverturnStatus,
    next_check: Option<f64>,
    pub(crate) pusher: Option<u32>,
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

    pub(crate) fn show_countdown_pose(&mut self, on_side: bool) {
        if let Some([start, deadline]) = self.status.countdown() {
            self.status = if on_side {
                OverturnStatus::OnSide {
                    countdown: Some([start, deadline]),
                }
            } else {
                OverturnStatus::Countdown { start, deadline }
            };
        }
    }

    pub(crate) fn without_auto_flip(
        &mut self,
        on_side: bool,
        on_roof: bool,
        arena_time: f64,
        destruction_seconds: f32,
        pusher: Option<u32>,
    ) {
        self.next_check = None;
        self.status = if on_roof {
            match self.status {
                OverturnStatus::Countdown { .. } => self.status,
                _ => {
                    self.pusher = pusher;
                    OverturnStatus::Countdown {
                        start: arena_time,
                        deadline: arena_time + f64::from(destruction_seconds),
                    }
                }
            }
        } else if on_side {
            self.pusher = None;
            OverturnStatus::OnSide { countdown: None }
        } else {
            self.pusher = None;
            OverturnStatus::Safe
        };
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
    use wot_screenplay::Actor;

    fn try_recovery(
        overturned: bool,
        at: f64,
        parameters: &BattleParameters,
    ) -> impl FnOnce(&mut OverturnRecovery) -> bool {
        move |recovery| recovery.placement_due(overturned, at, parameters)
    }

    #[test]
    fn stable_support_deadline_cancellation_and_blocked_retries_share_the_arena_clock() {
        let parameters = BattleParameters::default();
        let mut driver = Actor::named("Driver").who_can(OverturnRecovery::default());
        assert!(!driver.attempts_to(try_recovery(true, 100.0, &parameters)));
        assert!(!driver.attempts_to(try_recovery(true, 102.9, &parameters)));
        assert_eq!(
            driver.asks(|recovery| recovery.status),
            OverturnStatus::Safe
        );
        assert!(!driver.attempts_to(try_recovery(true, 103.0, &parameters)));
        assert_eq!(
            driver.asks(|recovery| recovery.status),
            OverturnStatus::Countdown {
                start: 103.0,
                deadline: 118.0
            }
        );
        assert!(!driver.attempts_to(try_recovery(false, 116.0, &parameters)));
        assert_eq!(
            driver.asks(|recovery| recovery.status),
            OverturnStatus::Safe
        );
        assert!(!driver.attempts_to(try_recovery(true, 119.0, &parameters)));
        assert!(!driver.attempts_to(try_recovery(true, 136.9, &parameters)));
        assert!(driver.attempts_to(try_recovery(true, 137.0, &parameters)));
        driver.attempts_to(|recovery| recovery.placement_result(false, 137.0));
        assert_eq!(
            driver.asks(|recovery| recovery.status),
            OverturnStatus::Blocked
        );
        assert!(!driver.attempts_to(try_recovery(true, 137.01, &parameters)));
        assert!(driver.attempts_to(try_recovery(true, 137.0 + TICK.as_secs_f64(), &parameters)));
        driver.attempts_to(|recovery| recovery.placement_result(true, 137.2));
        assert_eq!(
            driver.asks(|recovery| recovery.status),
            OverturnStatus::Safe
        );
    }

    #[test]
    fn classic_overturn_undone_before_expiry_discards_its_deadline_and_pusher() {
        let mut driver = Actor::named("Driver").who_can(OverturnRecovery::default());
        driver.attempts_to(|recovery| recovery.without_auto_flip(true, false, 1.0, 30.0, Some(4)));
        assert_eq!(
            driver.asks(|recovery| recovery.status),
            OverturnStatus::OnSide { countdown: None }
        );
        driver.attempts_to(|recovery| recovery.without_auto_flip(false, true, 3.0, 30.0, None));
        driver.attempts_to(|recovery| recovery.without_auto_flip(false, true, 29.0, 30.0, Some(8)));
        assert_eq!(
            driver.asks(|recovery| recovery.status).countdown(),
            Some([3.0, 33.0])
        );
        assert_eq!(driver.asks(|recovery| recovery.pusher), None);
        driver.attempts_to(|recovery| recovery.without_auto_flip(false, false, 32.9, 30.0, None));
        assert_eq!(
            driver.asks(|recovery| recovery.status),
            OverturnStatus::Safe
        );
        assert_eq!(driver.asks(|recovery| recovery.pusher), None);
        driver.attempts_to(|recovery| recovery.without_auto_flip(false, true, 40.0, 30.0, Some(7)));
        assert_eq!(
            driver.asks(|recovery| recovery.status).countdown(),
            Some([40.0, 70.0])
        );
        assert_eq!(driver.asks(|recovery| recovery.pusher), Some(7));
    }

    #[test]
    fn zero_delays_recover_immediately_and_keep_blocked_queries_bounded() {
        let parameters = BattleParameters {
            settle_time_seconds: 0.0,
            recovery_time_seconds: 0.0,
            ..Default::default()
        };
        let mut driver = Actor::named("Driver").who_can(OverturnRecovery::default());
        assert!(driver.attempts_to(try_recovery(true, 0.0, &parameters)));
        driver.attempts_to(|recovery| recovery.placement_result(false, 0.0));
        assert!(!driver.attempts_to(try_recovery(true, 0.0, &parameters)));
        assert!(!driver.attempts_to(try_recovery(false, 1.0, &parameters)));
        assert_eq!(
            driver.asks(|recovery| recovery.status),
            OverturnStatus::Safe
        );
    }
}
