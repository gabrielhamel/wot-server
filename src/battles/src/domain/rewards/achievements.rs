//! Native dossier record IDs and conditions from arena_achievements and dossiers2.custom.records.
use super::{BattleResults, PlayerScore};

const TOP_GUN: u16 = 34;
const STEEL_WALL: u16 = 38;
const CONFEDERATE: u16 = 39;
const KAMIKAZE: u16 = 64;
const SCOUT: u16 = 40;
const PATROL_DUTY: u16 = 72;
const RADLEY_WALTERS: u16 = 73;
const POOL: u16 = 74;
const PASCUCCI: u16 = 77;
const DUMITRU: u16 = 78;
const RASEINIAI: u16 = 110;
const TANK_SNIPER: u16 = 227;
const HIGH_CALIBER: u16 = 228;
const FIRE_FOR_EFFECT: u16 = 521;
const FIGHTER: u16 = 522;
const DUELIST: u16 = 523;
const ARSONIST: u16 = 525;
const BRUISER: u16 = 526;
const HAND_OF_GOD: u16 = 527;

impl BattleResults {
    pub(super) fn courageous_resistance(&self, player: &PlayerScore) -> bool {
        self.honors(player).next().is_some()
    }

    pub fn achievements(&self, player: &PlayerScore) -> Vec<u16> {
        if !self.eligible(player) {
            return Vec::new();
        }
        let mut awards: Vec<_> = self.honors(player).collect();
        let mut duelists = 0;
        let mut attackers = 0;
        let mut burned = false;
        let mut rammed = false;
        for target in self
            .players
            .iter()
            .filter(|target| target.team != player.team)
        {
            let Some(details) = player.details.get(&target.vehicle_id) else {
                continue;
            };
            if details.damage_received > 0 {
                attackers += 1;
                if target.killer_id == player.vehicle_id {
                    duelists += 1;
                }
            }
            if target.killer_id == player.vehicle_id {
                burned |= target.death_reason == 1;
                rammed |= target.death_reason == 2 && target.tier > player.tier;
            }
        }
        for (condition, id) in [
            (
                player.damage_dealt >= u32::from(player.max_health.unsigned_abs())
                    && player.max_health > 0,
                FIRE_FOR_EFFECT,
            ),
            ((4..=5).contains(&player.kills), FIGHTER),
            (duelists >= 2, DUELIST),
            (burned, ARSONIST),
            (rammed, KAMIKAZE),
            (player.critical_hits >= 5, BRUISER),
            (player.death_reason < 0 && attackers >= 4, HAND_OF_GOD),
        ] {
            if condition {
                awards.push(id);
            }
        }
        awards
    }

    fn honors(&self, player: &PlayerScore) -> impl Iterator<Item = u16> {
        let enemies = self
            .players
            .iter()
            .filter(|target| target.team != player.team && !target.observer);
        let enemy_hp: u64 = enemies
            .clone()
            .map(|target| u64::from(target.max_health.max(0) as u16))
            .sum();
        let destroyed_artillery = enemies
            .filter(|target| target.artillery && target.killer_id == player.vehicle_id)
            .count();
        let radio_targets = |p: &PlayerScore| {
            p.details
                .values()
                .filter(|d| d.damage_assisted_radio > 0)
                .count() as u32
        };
        let assisted_kills = |p: &PlayerScore| {
            self.players
                .iter()
                .filter(|target| {
                    target.team != p.team
                        && target.killer_id != p.vehicle_id
                        && target.killer_id != 0
                        && p.details
                            .get(&target.vehicle_id)
                            .is_some_and(|d| d.damage_dealt > 0)
                })
                .count() as u32
        };
        let sniper_damage = |p: &PlayerScore| {
            if !p.artillery
                && p.shots >= 8
                && p.direct_team_hits == 0
                && u64::from(p.direct_enemy_hits) * 100 >= u64::from(p.shots) * 85
                && u64::from(p.damaging_direct_hits) * 100 >= u64::from(p.direct_enemy_hits) * 80
                && p.sniper_damage_dealt >= u32::from(p.max_health.max(1000) as u16)
            {
                p.sniper_damage_dealt
            } else {
                0
            }
        };
        [
            (
                player.kills >= 6 && self.leads(player, |p| p.kills),
                TOP_GUN,
            ),
            (
                sniper_damage(player) > 0 && self.leads(player, sniper_damage),
                TANK_SNIPER,
            ),
            (
                player.damage_dealt >= 1000
                    && u64::from(player.damage_dealt) * 5 >= enemy_hp
                    && player.direct_team_hits == 0
                    && self.leads(player, |p| p.damage_dealt),
                HIGH_CALIBER,
            ),
            (
                player.death_reason < 0
                    && player.direct_hits_received >= 11
                    && player.potential_damage_received >= 1000
                    && self.leads(player, |p| {
                        if p.death_reason < 0 && p.potential_damage_received >= 1000 {
                            p.direct_hits_received
                        } else {
                            0
                        }
                    }),
                STEEL_WALL,
            ),
            (
                assisted_kills(player) >= 6
                    && self.leads(player, |p| {
                        if p.team == player.team {
                            assisted_kills(p)
                        } else {
                            0
                        }
                    }),
                CONFEDERATE,
            ),
            (
                player.spotted >= 9 && self.leads(player, |p| p.spotted),
                SCOUT,
            ),
            (
                radio_targets(player) >= 6 && self.leads(player, radio_targets),
                PATROL_DUTY,
            ),
            (
                player.tier >= 5 && (8..=9).contains(&player.kills),
                RADLEY_WALTERS,
            ),
            (player.tier >= 5 && (10..=13).contains(&player.kills), POOL),
            (player.kills >= 14, RASEINIAI),
            (destroyed_artillery == 2, PASCUCCI),
            (destroyed_artillery >= 3, DUMITRU),
        ]
        .into_iter()
        .filter_map(|(earned, id)| earned.then_some(id))
    }
}
