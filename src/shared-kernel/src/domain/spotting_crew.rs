use super::vehicle_performance::VehicleSpotting;

/// Perk coefficients at full training. Percentages are represented as fractions.
#[derive(Clone, Copy, Debug, Default)]
pub struct SpottingPerks {
    pub recon: f32,
    pub mentor: f32,
    pub damaged_optics: f32,
    pub awareness: f32,
    pub designated_target: f32,
    pub jamming: f32,
    pub interception: f32,
    pub threat_search: f32,
}

#[derive(Clone, Debug, Default)]
pub struct SpottingSeat {
    pub material: Option<u32>,
    pub occupied: bool,
    pub commander: bool,
    pub radio_operator: bool,
    pub gunner: bool,
    pub efficiency: f32,
    pub brothers_in_arms: f32,
    pub camouflage: f32,
    pub can_use_camouflage_directive: bool,
    pub can_use_designated_directive: bool,
    pub training: SpottingPerks,
}

#[derive(Clone, Debug)]
pub struct SpottingCrew {
    pub seats: Vec<SpottingSeat>,
    pub equipment_bonus: f32,
    pub camouflage_directive: f32,
    pub designated_directive: Option<f32>,
    pub coefficients: SpottingPerks,
    /// Fitted optics, equipment and module stats before crew training.
    pub equipment: VehicleSpotting,
}

impl SpottingCrew {
    pub fn effective_profile(
        &self,
        unavailable: impl Fn(u32) -> bool,
        on_fire: bool,
    ) -> VehicleSpotting {
        let mut profile = self.equipment;
        let active = |seat: &&SpottingSeat| {
            seat.occupied && !on_fire && !seat.material.is_some_and(&unavailable)
        };
        let members = self.seats.iter().filter(active);
        let crew_count = self.seats.len().max(1) as f32;
        let brothers = members.clone().map(|m| m.brothers_in_arms).sum::<f32>() / crew_count;
        let common_bonus = self.equipment_bonus + 0.05 * brothers;
        let commander = members.clone().any(|m| m.commander);
        let commander_bonus = if commander {
            0.1 * (1.0 + common_bonus)
        } else {
            0.0
        };
        let bonus =
            |m: &SpottingSeat| common_bonus + if m.commander { 0.0 } else { commander_bonus };
        let trained = |m: &SpottingSeat, level: f32| {
            if level > 0.0 {
                level + bonus(m) * m.efficiency
            } else {
                0.0
            }
        };
        let skill = |get: fn(&SpottingSeat) -> f32, seats: f32| {
            members.clone().map(|m| trained(m, get(m))).sum::<f32>() / seats
        };
        let average = members.clone().map(|m| m.camouflage).sum::<f32>() / crew_count;
        let mut camouflage_level = members
            .clone()
            .map(|m| trained(m, m.camouflage))
            .sum::<f32>()
            / crew_count;
        if self.camouflage_directive > 0.0 {
            if average < 1.0 {
                camouflage_level += members
                    .clone()
                    .filter(|m| m.can_use_camouflage_directive)
                    .map(|m| 1.0 - m.camouflage)
                    .sum::<f32>()
                    / crew_count;
            } else {
                camouflage_level *= self.camouflage_directive;
            }
        }
        let camouflage = 0.57 + 0.43 * camouflage_level;
        profile.still_concealment *= camouflage;
        profile.moving_concealment *= camouflage;
        let radio_count = self
            .seats
            .iter()
            .filter(|m| m.radio_operator)
            .count()
            .max(1) as f32;
        let gunner_count = self.seats.iter().filter(|m| m.gunner).count().max(1) as f32;
        let unavailable = self.seats.len() - members.clone().count();
        let radio_unavailable =
            radio_count - members.clone().filter(|m| m.radio_operator).count() as f32;
        let mentor = if unavailable > 0 {
            self.coefficients.mentor * skill(|m| m.training.mentor, 1.0) * radio_unavailable
                / unavailable as f32
        } else {
            0.0
        };
        let radio_level = (members
            .clone()
            .filter(|m| m.radio_operator)
            .map(|m| 1.0 + bonus(m))
            .sum::<f32>()
            + mentor)
            / radio_count;
        profile.radio_range *= 0.57 + 0.43 * radio_level;
        let commander_level = if commander { 1.0 + common_bonus } else { 0.0 };
        let whole_percent = |level: f32| (level * 100.0).round() / 100.0;
        let recon = whole_percent(skill(|m| m.training.recon, 1.0));
        let awareness = whole_percent(skill(|m| m.training.awareness, radio_count));
        let view = (0.57 + 0.43 * commander_level)
            * (1.0 + self.coefficients.recon * recon + self.coefficients.awareness * awareness);
        profile.view_range *= view;
        profile.modifiers.stationary_view_range *= view;
        let target = skill(|m| m.training.designated_target, gunner_count);
        let target = self.designated_directive.map_or(target, |multiplier| {
            let gunners = members.clone().filter(|m| m.can_use_designated_directive);
            let learned = gunners
                .clone()
                .map(|m| m.training.designated_target)
                .sum::<f32>();
            if learned >= gunner_count {
                target * multiplier
            } else {
                target
                    + gunners
                        .map(|m| (1.0 - trained(m, m.training.designated_target)).max(0.0))
                        .sum::<f32>()
                        / gunner_count
            }
        });
        profile.modifiers.designated_target_seconds = self.coefficients.designated_target * target;
        profile.modifiers.recon_damage_mitigation = self.coefficients.damaged_optics * recon;
        profile.modifiers.own_spotted_seconds +=
            self.coefficients.jamming * skill(|m| m.training.jamming, radio_count);
        profile.modifiers.sixth_sense_seconds +=
            self.coefficients.interception * skill(|m| m.training.interception, radio_count);
        profile.modifiers.threat_search_view_bonus =
            self.coefficients.threat_search * skill(|m| m.training.threat_search, radio_count);
        profile
    }
}
