//! Player and per-target contributions frozen at the end of combat.

use super::parameters::BattleParameters;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub enum BattleMode {
    Random { battle_level: u8 },
    Training,
}

#[derive(Clone)]
pub struct BattleResults {
    pub battle_id: u32,
    pub arena_unique_id: u64,
    pub arena_type: i32,
    pub arena_create_time: u32,
    pub mode: BattleMode,
    pub parameters: BattleParameters,
    pub battle_started: bool,
    pub duration: u32,
    pub winner_team: u8,
    pub finish_reason: u8,
    pub players: Vec<PlayerScore>,
}

/// Identifies a live admission generation in the battle worker.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ParticipantId(pub u64);

#[derive(Clone, Debug, Default)]
pub struct PlayerScore {
    pub participant: ParticipantId,
    pub vehicle_id: u32,
    pub vehicle_type_id: i64,
    pub prebattle_id: u32,
    pub tier: u8,
    pub artillery: bool,
    pub account_id: i64,
    pub name: String,
    pub team: u8,
    pub observer: bool,
    pub has_entered: bool,
    pub watched_to_end: bool,
    pub left_early: bool,
    pub max_health: i16,
    pub health: i16,
    pub killer_id: u32,
    /// -1 for a survivor, otherwise the native attack reason.
    pub death_reason: i8,
    pub life_time: u32,
    pub shots: u32,
    pub direct_hits: u32,
    pub direct_enemy_hits: u32,
    pub damaging_direct_hits: u32,
    pub first_blood: bool,
    pub direct_team_hits: u32,
    pub piercings: u32,
    pub piercing_enemy_hits: u32,
    pub explosion_hits: u32,
    pub direct_hits_received: u32,
    pub piercings_received: u32,
    pub no_damage_direct_hits_received: u32,
    pub explosion_hits_received: u32,
    pub damage_blocked_by_armor: u32,
    pub damage_received: u32,
    pub potential_damage_received: u32,
    pub damage_received_from_invisibles: u32,
    pub damage_dealt: u32,
    pub sniper_damage_dealt: u32,
    pub close_range_damage: u32,
    pub ally_spotted_damage: u32,
    pub team_damage_dealt: u32,
    pub damaged: u32,
    pub damaged_hp: u32,
    pub kills: u32,
    pub team_kills: u32,
    pub spotted: u32,
    pub spotted_artillery: u32,
    pub critical_hits: u32,
    pub damage_assisted_radio: u32,
    pub damage_assisted_track: u32,
    pub damage_assisted_stun: u32,
    pub stun_num: u32,
    pub stun_duration: f32,
    pub stunned: u32,
    pub mileage: u32,
    pub spent_shells: Vec<(i32, u16)>,
    pub used_consumables: Vec<i32>,
    pub module_hp_lost: Vec<(wot_shared_kernel::Device, u16)>,
    /// Interactions by vehicle entity ID.
    pub details: BTreeMap<u32, TargetScore>,
}

#[derive(Clone, Debug, Default)]
pub struct TargetScore {
    pub spotted: bool,
    pub death_reason: Option<u8>,
    pub direct_hits: u32,
    pub explosion_hits: u32,
    pub piercings: u32,
    pub damage_dealt: u32,
    pub damage_assisted_track: u32,
    pub damage_assisted_radio: u32,
    pub damage_assisted_stun: u32,
    pub crits: u32,
    pub fire: u32,
    pub stun_num: u32,
    pub stun_duration: f32,
    pub damage_blocked_by_armor: u32,
    pub damage_received: u32,
    pub ricochets_received: u32,
    pub no_damage_direct_hits_received: u32,
    pub target_kills: u32,
    pub direct_hits_received: u32,
    pub damage_ramming: u32,
}

#[derive(Clone, Copy)]
pub(crate) enum Contact {
    Direct {
        pierced: bool,
        nominal_damage: u16,
        blocked: bool,
        ricochet: bool,
    },
    Splash,
    Stun,
    Ramming,
    Fire,
}

#[derive(Clone, Copy)]
pub(crate) struct Hit {
    pub contact: Contact,
    pub hp: u16,
    pub crits: u32,
    pub ignited: bool,
    pub stun_seconds: f32,
}

#[derive(Clone, Copy)]
pub(crate) enum Assist {
    Radio,
    Track,
    Stun,
}

impl PlayerScore {
    pub(crate) fn fire(&mut self, shell: i32, unlimited: bool) {
        self.shots = self.shots.saturating_add(1);
        if unlimited {
            return;
        }
        if let Some((_, count)) = self.spent_shells.iter_mut().find(|(id, _)| *id == shell) {
            *count = count.saturating_add(1);
        } else {
            self.spent_shells.push((shell, 1));
        }
    }

    pub(crate) fn detect(&mut self, vehicle: u32, artillery: bool) {
        let detail = self.details.entry(vehicle).or_default();
        if !detail.spotted {
            detail.spotted = true;
            self.spotted = self.spotted.saturating_add(1);
            self.spotted_artillery = self.spotted_artillery.saturating_add(u32::from(artillery));
        }
    }

    pub(crate) fn assist(&mut self, vehicle: u32, amount: u32, kind: Assist) {
        if amount == 0 {
            return;
        }
        let detail = self.details.entry(vehicle).or_default();
        let (total, target) = match kind {
            Assist::Radio => (
                &mut self.damage_assisted_radio,
                &mut detail.damage_assisted_radio,
            ),
            Assist::Track => (
                &mut self.damage_assisted_track,
                &mut detail.damage_assisted_track,
            ),
            Assist::Stun => (
                &mut self.damage_assisted_stun,
                &mut detail.damage_assisted_stun,
            ),
        };
        *total = total.saturating_add(amount);
        *target = target.saturating_add(amount);
    }

    pub(crate) fn destroy(&mut self, vehicle: u32, reason: u8, enemy: bool) {
        let detail = self.details.entry(vehicle).or_default();
        detail.death_reason = Some(reason);
        detail.target_kills = 1;
        if enemy {
            self.kills = self.kills.saturating_add(1);
        } else {
            self.team_kills = self.team_kills.saturating_add(1);
        }
    }

    pub(crate) fn friendly_contact(&mut self) {
        self.direct_hits = self.direct_hits.saturating_add(1);
        self.direct_team_hits = self.direct_team_hits.saturating_add(1);
    }

    pub(crate) fn deal(
        &mut self,
        vehicle: u32,
        enemy: bool,
        hit: Hit,
        range: f32,
        parameters: &BattleParameters,
    ) {
        let hp = u32::from(hit.hp);
        if matches!(hit.contact, Contact::Direct { .. }) {
            if enemy {
                self.direct_hits = self.direct_hits.saturating_add(1);
                self.direct_enemy_hits = self.direct_enemy_hits.saturating_add(1);
            } else {
                self.friendly_contact();
            }
        }
        if !enemy {
            self.team_damage_dealt = self.team_damage_dealt.saturating_add(hp);
            if hp == 0 && hit.crits == 0 {
                return;
            }
        }
        let detail = self.details.entry(vehicle).or_default();
        if enemy {
            if detail.damage_dealt == 0 && hp > 0 {
                self.damaged_hp = self.damaged_hp.saturating_add(1);
            }
            if detail.damage_dealt == 0 && detail.crits == 0 && (hp > 0 || hit.crits != 0) {
                self.damaged = self.damaged.saturating_add(1);
            }
            self.damage_dealt = self.damage_dealt.saturating_add(hp);
            if range <= parameters.score_close_range_metres {
                self.close_range_damage = self.close_range_damage.saturating_add(hp);
            }
            if range >= parameters.score_sniper_range_metres {
                self.sniper_damage_dealt = self.sniper_damage_dealt.saturating_add(hp);
            }
            self.critical_hits = self.critical_hits.saturating_add(hit.crits.count_ones());
            if hit.stun_seconds > 0.0 {
                if detail.stun_num == 0 {
                    self.stunned = self.stunned.saturating_add(1);
                }
                self.stun_num = self.stun_num.saturating_add(1);
                self.stun_duration += hit.stun_seconds;
                detail.stun_num = detail.stun_num.saturating_add(1);
                detail.stun_duration += hit.stun_seconds;
            }
        }
        detail.damage_dealt = detail.damage_dealt.saturating_add(hp);
        detail.crits |= hit.crits;
        detail.fire = detail.fire.saturating_add(u32::from(hit.ignited));
        match hit.contact {
            Contact::Direct { pierced, .. } => {
                if enemy && hp > 0 {
                    self.damaging_direct_hits = self.damaging_direct_hits.saturating_add(1);
                }
                detail.direct_hits = detail.direct_hits.saturating_add(1);
                if pierced {
                    self.piercings = self.piercings.saturating_add(1);
                    detail.piercings = detail.piercings.saturating_add(1);
                    if enemy {
                        self.piercing_enemy_hits = self.piercing_enemy_hits.saturating_add(1);
                    }
                }
            }
            Contact::Splash => {
                self.explosion_hits = self.explosion_hits.saturating_add(1);
                detail.explosion_hits = detail.explosion_hits.saturating_add(1);
            }
            Contact::Ramming => detail.damage_ramming = detail.damage_ramming.saturating_add(hp),
            Contact::Stun | Contact::Fire => {}
        }
    }

    pub(crate) fn receive(&mut self, attacker: u32, hit: Hit, visible: bool) {
        let hp = u32::from(hit.hp);
        if !visible {
            self.damage_received_from_invisibles =
                self.damage_received_from_invisibles.saturating_add(hp);
        }
        let detail = self.details.entry(attacker).or_default();
        detail.damage_received = detail.damage_received.saturating_add(hp);
        match hit.contact {
            Contact::Direct {
                pierced,
                nominal_damage,
                blocked,
                ricochet,
            } => {
                let nominal = u32::from(nominal_damage);
                self.potential_damage_received =
                    self.potential_damage_received.saturating_add(nominal);
                let blocked = if blocked { nominal } else { 0 };
                self.direct_hits_received = self.direct_hits_received.saturating_add(1);
                self.damage_blocked_by_armor = self.damage_blocked_by_armor.saturating_add(blocked);
                self.piercings_received =
                    self.piercings_received.saturating_add(u32::from(pierced));
                detail.direct_hits_received = detail.direct_hits_received.saturating_add(1);
                detail.ricochets_received = detail
                    .ricochets_received
                    .saturating_add(u32::from(ricochet));
                detail.damage_blocked_by_armor =
                    detail.damage_blocked_by_armor.saturating_add(blocked);
                if hp == 0 && hit.crits == 0 {
                    self.no_damage_direct_hits_received =
                        self.no_damage_direct_hits_received.saturating_add(1);
                    detail.no_damage_direct_hits_received =
                        detail.no_damage_direct_hits_received.saturating_add(1);
                }
            }
            Contact::Splash => {
                self.explosion_hits_received = self.explosion_hits_received.saturating_add(1)
            }
            Contact::Stun | Contact::Ramming | Contact::Fire => {}
        }
    }
}
