use super::Tank;
use wot_shared_kernel::{Device, VehiclePerformance};

impl Tank {
    fn gunner_efficiency(&self) -> f64 {
        let Some(profile) = &self.performance else {
            return 1.0;
        };
        let seats = profile.gunner_materials.len();
        if seats == 0 {
            return 1.0;
        }
        let injured = profile
            .gunner_materials
            .iter()
            .filter(|&&id| self.condition.disabled(Device::Crew(id)))
            .count();
        ((seats - injured) as f64
            + injured as f64 * f64::from(self.parameters.injured_gunner_efficiency))
            / seats as f64
    }

    pub(crate) fn dispersion_multiplier(&self) -> f32 {
        if !self.parameters.combat_rng {
            return 0.0;
        }
        let Some(profile) = &self.performance else {
            return 1.0;
        };
        let damage = if self.condition.damage_state(Device::Gun).is_some() {
            profile.gun.dispersion_while_damaged
        } else {
            1.0
        };
        (f64::from(profile.gun.dispersion_multiplier)
            * f64::from(damage)
            * f64::from(self.posture_factors().dispersion)
            / self.gunner_efficiency())
        .min(f64::from(f32::MAX)) as f32
    }

    pub(crate) fn aiming_time(&self) -> f32 {
        self.performance.as_ref().map_or(1.0, |p| {
            (f64::from(p.gun.aiming_time) * f64::from(self.posture_factors().aiming_time)
                / self.gunner_efficiency())
            .clamp(f64::from(f32::from_bits(1)), f64::from(f32::MAX)) as f32
        })
    }

    pub(crate) fn traverse_rates(&self) -> [f32; 2] {
        let Some(profile) = &self.performance else {
            return [0.0; 2];
        };
        let factor = self.gunner_efficiency()
            * f64::from(self.stun_traverse.unwrap_or(1.0))
            * f64::from(self.impact_crew_traverse.unwrap_or(1.0));
        let side = self.posture_factors();
        [
            (profile.gun.turret_traverse, side.turret_rotation),
            (profile.gun.gun_traverse, side.gun_rotation),
        ]
        .map(|(rate, posture)| {
            (f64::from(rate) * factor * f64::from(posture)).min(f64::from(f32::MAX)) as f32
        })
    }

    pub(crate) fn targeting_modifiers(&self) -> [f32; 4] {
        let [turret_rate, gun_rate] = self.traverse_rates();
        [
            self.dispersion_multiplier(),
            self.aiming_time(),
            turret_rate,
            gun_rate,
        ]
    }

    fn ideal_dispersion_factor(&self, profile: &VehiclePerformance, after_shot: f32) -> f64 {
        let movement =
            f64::from(self.drive.speed) * f64::from(profile.mobility.dispersion_movement);
        let hull = f64::from(self.drive.yaw_rate) * f64::from(profile.mobility.dispersion_rotation);
        let turret =
            f64::from(self.turret_yaw_rate) * f64::from(profile.gun.dispersion_turret_rotation);
        let squared =
            movement * movement + hull * hull + turret * turret + f64::from(after_shot).powi(2);
        let additive = f64::from(profile.gun.dispersion_additive_multiplier);
        f64::from(self.dispersion_multiplier()) * (1.0 + squared * additive * additive).sqrt()
    }

    pub(super) fn advance_dispersion(&mut self, seconds: f32, after_shot: f32) {
        let Some(profile) = &self.performance else {
            return;
        };
        let ideal = self.ideal_dispersion_factor(profile, after_shot);
        let retained = if seconds == 0.0 {
            self.dispersion_factor
        } else {
            self.dispersion_factor * (-f64::from(seconds) / f64::from(self.aiming_time())).exp()
        };
        self.dispersion_factor = ideal.max(retained);
    }

    pub(crate) fn dispersion_is_settling(&self) -> bool {
        self.parameters.combat_rng
            && self
                .performance
                .as_ref()
                .is_some_and(|p| self.dispersion_factor > self.ideal_dispersion_factor(p, 0.0))
    }

    pub(crate) fn dispersion_angle(&self) -> Option<f32> {
        let profile = self.performance.as_ref()?;
        let base = profile.gun.base_dispersion_angle?;
        if !self.parameters.combat_rng {
            return Some(0.0);
        }
        let factor = self
            .dispersion_factor
            .max(self.ideal_dispersion_factor(profile, 0.0));
        Some((f64::from(base) * factor).min(f64::from(f32::MAX)) as f32)
    }
}
