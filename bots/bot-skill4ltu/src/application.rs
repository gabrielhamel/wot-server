use crate::domain::{History, Pose, Window};

#[derive(Default)]
pub(crate) struct Driver {
    active: bool,
    history: History,
}

impl Driver {
    pub fn set_active(&mut self, active: bool) {
        if !active {
            self.history = History::default();
        }
        self.active = active;
    }

    pub fn sample(&mut self, tick: u32, pose: Pose) -> Option<&Window> {
        if !self.active {
            return None;
        }
        self.history.observe(tick.checked_mul(100)?, pose)
    }
}

pub trait Policy {
    fn predict(&self, window: &Window) -> anyhow::Result<[f32; 8]>;
}
