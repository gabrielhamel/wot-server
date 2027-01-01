use super::*;
use crate::domain::{
    round::RoundOutcome,
    score::{Assist, BattleResults, Hit, PlayerScore},
};

pub(super) fn arena_unique_id(battle_id: u32, arena_create_time: u32) -> u64 {
    // Native replay/result caches date the arena by the low word. Use a fresh
    // high-word namespace on restart while keeping the result positive in INT64.
    static OFFSET: std::sync::LazyLock<u32> =
        std::sync::LazyLock::new(|| fastrand::u32(0..i32::MAX as u32));
    let sequence = 1 + (u64::from(*OFFSET) + u64::from(battle_id)) % (i32::MAX as u64);
    (sequence << 32) | u64::from(arena_create_time)
}

#[derive(Clone, Copy, Default)]
pub(super) struct Support {
    track: Option<u32>,
    stun: Option<u32>,
}

impl Participant {
    pub(super) fn support(&self, now: Instant) -> Support {
        Support {
            track: self.active_track_attacker(now),
            stun: self.stunned_by.filter(|_| {
                self.pending_stun
                    .as_ref()
                    .is_some_and(|(until, _)| *until > now)
            }),
        }
    }

    fn artillery(&self) -> bool {
        self.tank.performance.as_ref().is_some_and(|p| p.artillery)
    }

    fn take_score(
        &mut self,
        participant: ParticipantId,
        start: Instant,
        now: Instant,
    ) -> PlayerScore {
        let death = self.death;
        PlayerScore {
            participant,
            account_id: self.account_id,
            name: self.name.clone(),
            team: self.team,
            vehicle_id: self.vehicle.entity_id,
            observer: self.observer,
            artillery: self.artillery(),
            has_entered: self.entered || self.score.has_entered,
            watched_to_end: self.entered,
            max_health: self.tank.max_health,
            health: self.visible_health(),
            killer_id: death.map_or(0, |d| d.attacker),
            death_reason: death.map_or(-1, |d| d.reason as i8),
            life_time: self
                .destroyed_at
                .unwrap_or(now)
                .min(now)
                .saturating_duration_since(start)
                .as_secs() as u32,
            mileage: self.mileage_metres.round() as u32,
            module_hp_lost: self.tank.condition.module_hp_lost(),
            ..std::mem::take(&mut self.score)
        }
    }
}

impl Battle {
    pub(super) fn score_detections(&mut self, pairs: &[(u32, u32)]) {
        for &(scout, target) in pairs {
            let artillery = self
                .players
                .values()
                .find(|p| p.vehicle.entity_id == target)
                .is_some_and(Participant::artillery);
            if let Some(player) = self
                .players
                .values_mut()
                .find(|p| p.vehicle.entity_id == scout)
            {
                player.score.detect(target, artillery);
            }
        }
    }

    pub(super) fn score_hit(
        &mut self,
        attacker: u32,
        victim: ParticipantId,
        hit: Hit,
        support: Support,
    ) {
        let Some((source, shooter)) = self
            .players
            .iter()
            .find(|(_, p)| p.vehicle.entity_id == attacker)
        else {
            return;
        };
        let source = *source;
        if source == victim || shooter.observer {
            return;
        }
        let [Some(shooter), Some(target)] = self.players.get_disjoint_mut([&source, &victim])
        else {
            return;
        };
        let vehicle = target.vehicle.entity_id;
        let team = shooter.team;
        let enemy = team != target.team;
        let range = shooter.tank.position.distance(target.tank.position);
        shooter
            .score
            .deal(vehicle, enemy, hit, range, &self.parameters);
        if !enemy && !self.parameters.friendly_fire {
            return;
        }
        target
            .score
            .receive(attacker, hit, target.visible_vehicles.contains(&attacker));
        if !enemy || hit.hp == 0 {
            return;
        }
        for (helper, kind) in [(support.track, Assist::Track), (support.stun, Assist::Stun)] {
            if let Some(id) = helper.filter(|id| *id != attacker)
                && let Some(scout) = self
                    .players
                    .values_mut()
                    .find(|p| p.team == team && p.vehicle.entity_id == id)
            {
                scout.score.assist(vehicle, u32::from(hit.hp), kind);
            }
        }
    }

    pub(super) fn score_death(&mut self, victim: u32, victim_team: u8, attacker: u32, reason: u8) {
        let first = self.players.values().all(|p| p.score.kills == 0);
        if victim != attacker
            && let Some(player) = self
                .players
                .values_mut()
                .find(|p| p.vehicle.entity_id == attacker)
        {
            let enemy = player.team != victim_team;
            player.score.first_blood |= first && enemy;
            player.score.destroy(victim, reason, enemy);
        }
    }

    #[tracing::instrument(name = "battles.publish_results", skip_all, fields(
        ddd.bounded_context.name = "battles",
        input.battle.id = battle_id, input.players.count = self.players.len(),
        input.arena.id = self.arena_unique_id,
        output.battle.winner_team = tracing::field::Empty,
        output.battle.finish_reason = tracing::field::Empty,
        output.battle.duration_seconds = tracing::field::Empty,
        output.battle.damage_hp = tracing::field::Empty,
        output.battle.kills = tracing::field::Empty,
        output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ))]
    pub(super) fn publish_results(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        battle_id: u32,
        now: Instant,
        outcome: RoundOutcome,
    ) {
        let span = tracing::Span::current();
        let start = self.combat_started.unwrap_or(now);
        let duration = now.saturating_duration_since(start).as_secs_f64().round() as u32;
        let (winner_team, finish_reason) = wire::round_outcome_fields(outcome);
        let mut roster: Vec<_> = self.players.iter_mut().collect();
        roster.sort_unstable_by_key(|(_, player)| player.roster_row);
        let players: Vec<_> = roster
            .into_iter()
            .map(|(&id, player)| player.take_score(id, start, now))
            .collect();
        span.record("output.battle.winner_team", winner_team);
        span.record("output.battle.finish_reason", finish_reason);
        span.record("output.battle.duration_seconds", duration);
        span.record(
            "output.battle.damage_hp",
            players
                .iter()
                .map(|p| u64::from(p.damage_dealt))
                .sum::<u64>(),
        );
        span.record(
            "output.battle.kills",
            players.iter().map(|p| u64::from(p.kills)).sum::<u64>(),
        );
        let results = BattleResults {
            battle_id,
            arena_unique_id: self.arena_unique_id,
            arena_create_time: self.arena_create_time,
            arena_type: self.arena_type,
            mode: self.mode,
            parameters: self.parameters,
            battle_started: self.combat_started.is_some(),
            duration,
            winner_team: winner_team as u8,
            finish_reason,
            players,
        };
        if let Err(error) = delivery.results(results) {
            span.record("output.outcome", "delivery_failed");
            span.record("otel.status_code", "ERROR");
            error!(%error, "Could not queue battle results");
        } else {
            span.record("output.outcome", "queued");
        }
    }
}
