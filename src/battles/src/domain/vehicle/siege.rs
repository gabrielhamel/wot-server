use super::*;
use crate::domain::devices::DeviceDamage;
use wot_shared_kernel::{Device, HydraulicSiege};

#[derive(Default)]
pub(super) enum SiegeMode {
    #[default]
    Travel,
    Entering {
        end: Instant,
        seconds: f32,
    },
    Siege {
        travel_limits: [f32; 2],
    },
    Leaving {
        end: Instant,
        seconds: f32,
        travel_limits: [f32; 2],
    },
}

impl SiegeMode {
    pub(super) fn switching(&self) -> bool {
        matches!(self, Self::Entering { .. } | Self::Leaving { .. })
    }
}

impl Tank {
    fn hydraulic_siege(&self) -> Option<HydraulicSiege> {
        self.performance.as_ref()?.mobility.hydraulic_siege
    }

    pub(super) fn rotation_is_still(&self) -> bool {
        matches!(
            self.siege,
            SiegeMode::Siege { .. } | SiegeMode::Leaving { .. }
        ) || self
            .performance
            .as_ref()
            .is_some_and(|profile| profile.mobility.rotation_is_still)
    }

    pub(crate) fn siege_state(&self) -> u8 {
        match self.siege {
            SiegeMode::Travel => 0,
            SiegeMode::Entering { .. } => 1,
            SiegeMode::Siege { .. } => 2,
            SiegeMode::Leaving { .. } => 3,
        }
    }

    fn switch_seconds(&self, seconds: f32, config: HydraulicSiege) -> f32 {
        if self.condition.damage_state(Device::Engine).is_some() {
            seconds * config.damaged_engine_factor
        } else {
            seconds
        }
    }

    pub(crate) fn switch_siege(&mut self, enable: bool, now: Instant) -> &'static str {
        let Some(config) = self.hydraulic_siege() else {
            return "siege_unavailable";
        };
        if matches!(
            self.condition.damage_state(Device::Engine),
            Some(DeviceDamage::Destroyed)
        ) {
            return "engine_destroyed";
        }
        let seconds = self.switch_seconds(
            if enable {
                config.enter_seconds
            } else {
                config.exit_seconds
            },
            config,
        );
        let Some(end) = Duration::try_from_secs_f32(seconds)
            .ok()
            .and_then(|duration| now.checked_add(duration))
        else {
            return "siege_unavailable";
        };
        self.siege = match (&self.siege, enable) {
            (SiegeMode::Travel, true) => SiegeMode::Entering { end, seconds },
            (SiegeMode::Siege { travel_limits }, false) => SiegeMode::Leaving {
                end,
                seconds,
                travel_limits: *travel_limits,
            },
            (SiegeMode::Entering { .. } | SiegeMode::Leaving { .. }, _) => {
                return "siege_switch_in_progress";
            }
            _ => return "unchanged",
        };
        "accepted"
    }

    pub(crate) fn finish_siege_switch(&mut self, now: Instant) -> bool {
        let Some(performance) = &mut self.performance else {
            return false;
        };
        match self.siege {
            SiegeMode::Entering { end, .. } if now >= end => {
                let Some(config) = performance.mobility.hydraulic_siege else {
                    return false;
                };
                let travel_limits = [performance.forward_speed, performance.reverse_speed];
                performance.forward_speed = (travel_limits[0] + config.speed_delta[0]).max(0.0);
                performance.reverse_speed = (travel_limits[1] + config.speed_delta[1]).max(0.0);
                self.siege = SiegeMode::Siege { travel_limits };
            }
            SiegeMode::Leaving {
                end, travel_limits, ..
            } if now >= end => {
                [performance.forward_speed, performance.reverse_speed] = travel_limits;
                self.siege = SiegeMode::Travel;
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn siege_status(&self, now: Instant, arena_time: f32) -> Option<(u8, f32, f32)> {
        let config = self.hydraulic_siege()?;
        let (end_time, duration) = match self.siege {
            SiegeMode::Entering { end, seconds } | SiegeMode::Leaving { end, seconds, .. } => (
                arena_time + end.saturating_duration_since(now).as_secs_f32(),
                seconds,
            ),
            SiegeMode::Travel | SiegeMode::Siege { .. } => {
                let next = if matches!(self.siege, SiegeMode::Travel) {
                    config.enter_seconds
                } else {
                    config.exit_seconds
                };
                let duration = self.switch_seconds(next, config);
                (-duration, duration)
            }
        };
        Some((self.siege_state(), end_time, duration))
    }
}
