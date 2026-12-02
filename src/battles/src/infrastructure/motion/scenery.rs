use crate::infrastructure::obstacles::{Breakage, Fragment, Scenery};
use crate::infrastructure::scenery::BreakageCause;
use glam::Vec2;

const MAX_CONTACTS_PER_STEP: usize = 4;
const SCENERY_BREAK_ENERGY_LOSS: f32 = 0.30;

pub(in crate::infrastructure) struct SceneryMotion {
    pub(in crate::infrastructure) mass_kg: f32,
    pub(in crate::infrastructure) broken: Vec<Breakage>,
    pub(in crate::infrastructure) light_fragile_fractures: usize,
    attempted: Vec<Fragment>,
    pub(in crate::infrastructure) speed_scale: f32,
    pub(in crate::infrastructure) fall: BreakageCause,
}

impl SceneryMotion {
    pub(in crate::infrastructure) fn new(mass_kg: f32) -> Self {
        Self {
            mass_kg,
            broken: Vec::new(),
            light_fragile_fractures: 0,
            attempted: Vec::new(),
            speed_scale: 1.0,
            fall: BreakageCause::Contact {
                yaw: 0.0,
                speed: 0.0,
            },
        }
    }

    pub(in crate::infrastructure) fn damage_contact(
        &mut self,
        scenery: &mut Scenery,
        fragment: Fragment,
        normal: Vec2,
        speed: f32,
        pressure: f32,
    ) -> bool {
        if (speed <= 0.02 && pressure <= 0.0) || !self.begin_contact(fragment) {
            return false;
        }
        let damage = self.impact_damage(speed, pressure);
        let health = scenery.remaining_health(fragment) as f32;
        if !self.record_breakage(scenery, fragment, normal, speed, damage) {
            return false;
        }
        let kinetic = self.kinetic_damage(speed);
        if kinetic > 0.0 {
            let energy_share = ((health - pressure) / kinetic).clamp(0.0, 1.0);
            self.speed_scale *= (1.0 - SCENERY_BREAK_ENERGY_LOSS * energy_share).sqrt();
        }
        true
    }

    pub(in crate::infrastructure) fn break_light_fragile(
        &mut self,
        scenery: &mut Scenery,
        fragment: Fragment,
        normal: Vec2,
        speed: f32,
    ) -> bool {
        let health = scenery.remaining_health(fragment);
        if self.begin_contact(fragment)
            && self.record_breakage(scenery, fragment, normal, speed, health)
        {
            self.light_fragile_fractures += 1;
            return true;
        }
        false
    }

    pub(in crate::infrastructure) fn remaining_contact_budget(&self) -> usize {
        MAX_CONTACTS_PER_STEP.saturating_sub(self.attempted.len())
    }

    pub(in crate::infrastructure) fn kinetic_damage(&self, speed: f32) -> f32 {
        // The client predicts instantaneous scenery damage from a fraction of kinetic energy.
        0.000075 * speed * speed * self.mass_kg
    }

    pub(in crate::infrastructure) fn impact_damage(&self, speed: f32, pressure: f32) -> u32 {
        (self.kinetic_damage(speed) + pressure).clamp(1.0, 250.0) as u32
    }

    fn begin_contact(&mut self, fragment: Fragment) -> bool {
        if self.remaining_contact_budget() == 0
            || self.attempted.iter().any(|part| part.same_part(fragment))
        {
            return false;
        }
        self.attempted.push(fragment);
        true
    }

    fn record_breakage(
        &mut self,
        scenery: &mut Scenery,
        fragment: Fragment,
        normal: Vec2,
        speed: f32,
        damage: u32,
    ) -> bool {
        let broken = scenery.damage(fragment, damage);
        if broken.is_empty() {
            return false;
        }
        self.broken.extend(broken);
        let direction = -normal;
        self.fall = BreakageCause::Contact {
            yaw: direction.x.atan2(direction.y),
            speed,
        };
        true
    }
}
