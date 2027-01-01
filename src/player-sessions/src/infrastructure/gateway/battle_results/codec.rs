//! The native Avatar stream and the garage's history command use the same compact form.
mod details;
mod economics;
#[cfg(test)]
mod tests;

use anyhow::{Result, ensure};
use flate2::{Compression, write::ZlibEncoder};
use std::collections::BTreeMap;
use wot_accounts::contract::{BattlePayout, garage::BattleReport};
use wot_battles::contract::{BattleMode, BattleResults, PlayerScore};
use wot_platform::client_formats::pickle::{self, Value};
use wot_resources::script::{BattleResultLayout, ResultRow};

pub(super) fn base_payout(results: &BattleResults, player: &PlayerScore) -> BattlePayout {
    let (xp, credits) = results.base_rewards(player);
    let crew_xp = xp.saturating_sub(results.achievement_bonus(player).0);
    let mut payout = BattlePayout {
        base_xp: xp,
        original_crew_xp: crew_xp,
        base_credits: credits,
        xp,
        credits,
        crew_xp,
        ..Default::default()
    };
    payout.free_xp = payout.original_free_xp();
    payout
}

fn compress(value: Value) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    pickle::to_writer(&mut encoder, &value)?;
    Ok(encoder.finish()?)
}

fn row(layout: &ResultRow, mut field: impl FnMut(&str) -> Result<Value>) -> Result<Value> {
    let mut values = vec![Value::from(layout.checksum)];
    for name in &layout.fields {
        values.push(field(name)?);
    }
    Ok(Value::List(values))
}

fn mode_id(mode: BattleMode) -> i32 {
    match mode {
        BattleMode::Random { .. } => 1,
        BattleMode::Training => 2,
    }
}

fn common(layout: &BattleResultLayout, results: &BattleResults) -> Result<Value> {
    let mut health: BTreeMap<Value, i64> = BTreeMap::new();
    for player in results.players.iter().filter(|p| !p.observer) {
        let total = health.entry(i32::from(player.team).into()).or_default();
        *total = total.saturating_add(i64::from(player.max_health));
    }
    row(&layout.common, |name| {
        Ok(match name {
            "arenaTypeID" => results.arena_type.into(),
            "arenaCreateTime" => results.arena_create_time.into(),
            "winnerTeam" => i32::from(results.winner_team).into(),
            "finishReason" => i32::from(results.finish_reason).into(),
            "gasAttackWinnerTeam" => 0.into(),
            "duration" => results.duration.into(),
            "bonusType" | "guiType" => mode_id(results.mode).into(),
            "teamHealth" => Value::Dict(
                health
                    .iter()
                    .map(|(team, hp)| (team.clone(), (*hp).into()))
                    .collect(),
            ),
            _ => Value::None,
        })
    })
}

fn achievement_records(results: &BattleResults, player: &PlayerScore) -> Value {
    Value::List(
        results
            .achievements(player)
            .into_iter()
            .map(|id| wot_platform::pickle!(((i32::from(id)), 1)))
            .collect(),
    )
}

fn vehicle(
    layout: &BattleResultLayout,
    results: &BattleResults,
    p: &PlayerScore,
    personal: Option<&BattlePayout>,
) -> Result<Value> {
    let fields = if personal.is_some() {
        &layout.personal_vehicle
    } else {
        &layout.vehicle
    };
    let (base_xp, base_credits) = results.base_rewards(p);
    let (bonus_xp, bonus_credits) = results.achievement_bonus(p);
    row(fields, |name| {
        Ok(match name {
            "accountDBID" => p.account_id.into(),
            "typeCompDescr" => p.vehicle_type_id.into(),
            "team" => i32::from(p.team).into(),
            "health" => i32::from(p.health).into(),
            "maxHealth" => i32::from(p.max_health).into(),
            "lifeTime" => p.life_time.into(),
            "mileage" => p.mileage.into(),
            "rolloutsCount" => i32::from(p.has_entered).into(),
            "deathReason" => i32::from(p.death_reason).into(),
            "deathCount" => i32::from(p.death_reason >= 0).into(),
            "killerID" => p.killer_id.into(),
            "shots" => p.shots.into(),
            "directHits" => p.direct_hits.into(),
            "directEnemyHits" => p.direct_enemy_hits.into(),
            "directTeamHits" => p.direct_team_hits.into(),
            "explosionHits" => p.explosion_hits.into(),
            "piercings" => p.piercings.into(),
            "piercingEnemyHits" => p.piercing_enemy_hits.into(),
            "damageDealt" => p.damage_dealt.into(),
            "sniperDamageDealt" => p.sniper_damage_dealt.into(),
            "damageAssistedRadio" => p.damage_assisted_radio.into(),
            "damageAssistedTrack" => p.damage_assisted_track.into(),
            "damageAssistedStun" => p.damage_assisted_stun.into(),
            "stunNum" => p.stun_num.into(),
            "stunDuration" => f64::from(p.stun_duration).into(),
            "damageReceived" => p.damage_received.into(),
            "potentialDamageReceived" => p.potential_damage_received.into(),
            "isFirstBlood" => p.first_blood.into(),
            "damageReceivedFromInvisibles" => p.damage_received_from_invisibles.into(),
            "damageBlockedByArmor" => p.damage_blocked_by_armor.into(),
            "directHitsReceived" => p.direct_hits_received.into(),
            "noDamageDirectHitsReceived" => p.no_damage_direct_hits_received.into(),
            "explosionHitsReceived" => p.explosion_hits_received.into(),
            "piercingsReceived" => p.piercings_received.into(),
            "tdamageDealt" => p.team_damage_dealt.into(),
            "tkills" => p.team_kills.into(),
            "kills" => p.kills.into(),
            "spotted" => p.spotted.into(),
            "damaged" => p.damaged.into(),
            "damagedHp" => p.damaged_hp.into(),
            "stunned" => p.stunned.into(),
            "achievements" => Value::List(
                results
                    .achievements(p)
                    .into_iter()
                    .map(|id| i32::from(id).into())
                    .collect(),
            ),
            "achievementXP" => bonus_xp.into(),
            "achievementCredits" => bonus_credits.into(),
            "achievementFreeXP" => ((i64::from(bonus_xp) * 5 + 50) / 100).into(),
            "xp" if personal.is_none() => base_xp.into(),
            "credits" if personal.is_none() => base_credits.into(),
            "details" => details::interactions(p),
            "dossierPopUps" | "dossierLogRecords" => achievement_records(results, p),
            _ => {
                if let Some(payout) = personal {
                    economics::field(layout, payout, name)?
                } else {
                    Value::None
                }
            }
        })
    })
}

fn shared(
    layout: &BattleResultLayout,
    results: &BattleResults,
    avatar: &ResultRow,
) -> Result<Value> {
    let mut players = BTreeMap::new();
    let mut vehicles = BTreeMap::new();
    let mut avatars = BTreeMap::new();
    for p in results.players.iter().filter(|p| !p.observer) {
        let player = row(&layout.player, |name| {
            Ok(match name {
                "name" | "realName" => p.name.as_str().into(),
                "prebattleID" => p.prebattle_id.into(),
                "team" => i32::from(p.team).into(),
                _ => Value::None,
            })
        })?;
        players.insert(p.account_id.into(), player);
        let stats = vehicle(layout, results, p, None)?;
        vehicles.insert(
            p.vehicle_id.into(),
            wot_platform::pickle!({(p.vehicle_type_id): stats}),
        );
        avatars.insert(
            p.account_id.into(),
            row(avatar, |name| {
                Ok(match name {
                    "totalDamaged" => p.damaged.into(),
                    _ => Value::None,
                })
            })?,
        );
    }
    Ok(Value::Tuple(vec![
        common(layout, results)?,
        Value::Dict(players),
        Value::Dict(vehicles),
        Value::Dict(avatars),
    ]))
}

fn notification(
    arena: i64,
    results: &BattleResults,
    player: &PlayerScore,
    payout: &BattlePayout,
) -> Vec<u8> {
    let winner = match results.winner_team {
        0 => 0,
        team if team == player.team => 1,
        _ => -1,
    };
    let records = achievement_records(results, player);
    let vehicle = wot_platform::pickle!({"popUpRecords": records});
    let message = wot_platform::pickle!({
        "arenaUniqueID": arena,
        "arenaTypeID": (results.arena_type),
        "arenaCreateTime": (results.arena_create_time),
        "isWinner": winner,
        "team": (i32::from(player.team)),
        "guiType": (mode_id(results.mode)),
        "bonusType": (mode_id(results.mode)),
        "playerVehicles": {(player.vehicle_type_id): vehicle},
        "xp": (payout.xp), "credits": (payout.credits), "freeXP": (payout.free_xp),
        "dailyXPFactor": (if payout.first_victory { 2 } else { 1 }),
    });
    pickle::to_bytes(&message)
}

#[tracing::instrument(name = "player_sessions.encode_battle_results", skip_all, fields(
    ddd.bounded_context.name = "player_sessions", user.id = player.account_id,
    user.name = %player.name, input.arena.id = results.arena_unique_id,
    input.players.count = results.players.len(), output.bytes = tracing::field::Empty,
), err)]
pub(super) fn encode(
    layout: &BattleResultLayout,
    results: &BattleResults,
    player: &PlayerScore,
    payout: &BattlePayout,
) -> Result<BattleReport> {
    let arena = i64::try_from(results.arena_unique_id)?;
    ensure!(
        arena > 0 && !player.observer && player.vehicle_type_id > 0,
        "Invalid battle report seat"
    );
    let rows = match results.mode {
        BattleMode::Random { .. } => &layout.random,
        BattleMode::Training => &layout.training,
    };
    let personal = row(&rows.personal, |name| {
        Ok(match name {
            "accountDBID" => player.account_id.into(),
            "team" => i32::from(player.team).into(),
            "totalDamaged" => player.damaged.into(),
            "isPrematureLeave" => player.left_early.into(),
            "watchedBattleToTheEnd" => player.watched_to_end.into(),
            "dogTags" => wot_platform::pickle!({"unlockedComps": [], "upgradedComps": []}),
            _ => economics::field(layout, payout, name)?,
        })
    })?;
    let stats = vehicle(layout, results, player, Some(payout))?;
    let compact = Value::Tuple(vec![
        Value::I64(arena),
        Value::Bytes(compress(personal)?),
        Value::Bytes(compress(
            wot_platform::pickle!({(player.vehicle_type_id): stats}),
        )?),
        Value::Bytes(compress(shared(layout, results, &rows.avatar)?)?),
    ]);
    let details = compress(compact)?;
    let notification = notification(arena, results, player, payout);
    tracing::Span::current().record("output.bytes", details.len());
    Ok(BattleReport {
        details,
        notification,
    })
}
