//! Base earnings before account-specific modifiers, first victory and service.
use super::score::{BattleMode, BattleResults, PlayerScore};
use std::cmp::Reverse;

mod achievements;

impl BattleResults {
    fn eligible(&self, player: &PlayerScore) -> bool {
        matches!(self.mode, BattleMode::Random { .. })
            && self.battle_started
            && self.finish_reason != 5
            && player.has_entered
            && !player.observer
            && !player.left_early
    }

    /// The public score includes Courageous Resistance on an otherwise unsuccessful team.
    pub fn base_rewards(&self, player: &PlayerScore) -> (u32, u32) {
        if !self.eligible(player) {
            return (0, 0);
        }
        let victory = self.winner_team == player.team || self.courageous_resistance(player);
        self.earnings(player, victory)
    }

    pub fn achievement_bonus(&self, player: &PlayerScore) -> (u32, u32) {
        if !self.eligible(player)
            || self.winner_team == player.team
            || !self.courageous_resistance(player)
        {
            return (0, 0);
        }
        let (xp, credits) = self.earnings(player, false);
        let (winning_xp, winning_credits) = self.earnings(player, true);
        (
            winning_xp.saturating_sub(xp),
            winning_credits.saturating_sub(credits),
        )
    }

    fn earnings(&self, player: &PlayerScore, victory: bool) -> (u32, u32) {
        let p = &self.parameters;
        let team_damage = self
            .players
            .iter()
            .filter(|other| other.team == player.team && !other.observer)
            .map(|other| f64::from(other.damage_dealt))
            .sum::<f64>();
        let up_tier_damage = self
            .players
            .iter()
            .filter(|target| target.team != player.team && target.tier > player.tier)
            .filter_map(|target| {
                let hits = player.details.get(&target.vehicle_id)?;
                Some(f64::from(hits.damage_dealt) * f64::from(target.tier - player.tier))
            })
            .sum::<f64>();
        let shared = player.ally_spotted_damage.min(player.damage_dealt);
        let damage = f64::from(player.damage_dealt - shared)
            + f64::from(shared) * f64::from(p.reward_shared_fraction);
        let assistance = f64::from(player.damage_assisted_radio)
            + f64::from(player.damage_assisted_track)
            + f64::from(player.damage_assisted_stun);
        let spots = f64::from(player.spotted.saturating_sub(player.spotted_artillery))
            + f64::from(player.spotted_artillery) * f64::from(p.reward_artillery_spot_factor);
        let mut xp = f64::from(p.reward_participation_xp)
            + team_damage * f64::from(p.reward_team_damage_xp)
            + (damage + up_tier_damage * f64::from(p.reward_tier_bonus))
                * f64::from(p.reward_damage_xp)
            + f64::from(player.close_range_damage) * f64::from(p.reward_close_xp)
            + assistance * f64::from(p.reward_assist_xp)
            + f64::from(player.kills) * f64::from(p.reward_kill_xp)
            + f64::from(player.critical_hits) * f64::from(p.reward_critical_xp)
            + spots * f64::from(p.reward_spot_xp);
        if player.death_reason < 0 {
            xp += f64::from(p.reward_survival_xp);
        }
        let mut credits = f64::from(player.tier) * f64::from(p.reward_participation_credits)
            + damage * f64::from(p.reward_damage_credits)
            + assistance * f64::from(p.reward_assist_credits)
            + spots * f64::from(p.reward_spot_credits);
        if victory {
            xp = (xp + f64::from(p.reward_victory_xp)) * f64::from(p.reward_win_xp_factor);
            credits += f64::from(player.tier) * f64::from(p.reward_victory_credits);
        }
        (xp.round() as u32, credits.round() as u32)
    }

    fn leads(&self, player: &PlayerScore, value: impl Fn(&PlayerScore) -> u32) -> bool {
        let score = value(player);
        let tie_break = |other: &PlayerScore| {
            (
                self.earnings(other, other.team == self.winner_team).0,
                Reverse(other.vehicle_id),
            )
        };
        self.players
            .iter()
            .filter(|other| other.vehicle_id != player.vehicle_id && self.eligible(other))
            .all(|other| match value(other).cmp(&score) {
                std::cmp::Ordering::Less => true,
                std::cmp::Ordering::Equal => tie_break(player) > tie_break(other),
                std::cmp::Ordering::Greater => false,
            })
    }
}

#[cfg(test)]
mod tests;
