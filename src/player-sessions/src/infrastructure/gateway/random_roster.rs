use super::{battles::vehicle_loadout, *};
use crate::domain::matchmaking::{Teams, TierWindow};
use wot_accounts::contract::{CustomBattleLoadout, MatchmakingVehicle};
use wot_battles::contract::{
    BattleLaunch, BattleMode, BattleParameters, BattleParticipant, BotBehavior, RANDOM_TEAM_SIZE,
    bots::{BotAssignment, BotId},
};

pub(super) const RANDOM_BATTLE_SEATS: usize = 2 * RANDOM_TEAM_SIZE;

struct BotSeat {
    id: BotId,
    name: String,
    behavior: BotBehavior,
}

impl Gateway {
    pub(super) fn prepare_random_roster(
        &mut self,
        players: Vec<BattleParticipant>,
    ) -> Result<(BattlePreparationId, Vec<BotAssignment>)> {
        anyhow::ensure!(
            (1..=RANDOM_BATTLE_SEATS).contains(&players.len()),
            "Invalid Random Battle player count"
        );
        let (arena, duration) = self
            .battle_worker
            .random_map()
            .context("No playable Standard Battle map")?;
        let ids: Vec<_> = (0..RANDOM_BATTLE_SEATS)
            .map(|_| self.reserve_battle_entity_ids())
            .collect();
        let connectors = self.battle_worker.bot_connectors();
        let mut assignments = Vec::new();
        let mut name_counts = HashMap::new();
        let bots = ids
            .iter()
            .skip(players.len())
            .map(|entities| {
                let id = BotId(entities.vehicle);
                let (controller, behavior) = match connectors.reserve_random(id) {
                    Some((name, assignment)) => {
                        assignments.push(assignment);
                        (name, BotBehavior::Connector)
                    }
                    None => ("Stationary".to_owned(), BotBehavior::Stationary),
                };
                let name = numbered_name(&mut name_counts, controller);
                BotSeat { id, name, behavior }
            })
            .collect();
        let catalog = self.catalog.clone();
        let id = self.battle_worker.prepare_with_roster(
            move || form_random_battle(&catalog, arena, duration, players, bots),
            ids,
        )?;
        Ok((id, assignments))
    }
}

fn numbered_name(counts: &mut HashMap<String, usize>, controller: String) -> String {
    let count = counts.entry(controller.clone()).or_default();
    *count += 1;
    format!("{controller} {count}")
}

#[tracing::instrument(name = "player_sessions.form_random_battle", skip_all, fields(
    ddd.bounded_context.name = "player_sessions", input.arena_type_id = arena_type,
    input.round_length.seconds = duration.as_secs(), input.players.count = players.len(), input.bots.count = bots.len(),
    output.battle.level = tracing::field::Empty, output.bots.unavailable_vehicle_count = tracing::field::Empty,
    output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
), err)]
fn form_random_battle(
    catalog: &GarageQueries,
    arena_type: i32,
    duration: Duration,
    players: Vec<BattleParticipant>,
    bots: Vec<BotSeat>,
) -> Result<BattleLaunch> {
    let result = assemble_teams(catalog, players, bots);
    let span = tracing::Span::current();
    match result {
        Ok((participants, battle_level)) => {
            span.record("output.battle.level", battle_level);
            span.record("output.outcome", "prepared");
            Ok(BattleLaunch {
                arena_type,
                duration,
                mode: BattleMode::Random { battle_level },
                parameters: BattleParameters::random_battle(),
                participants,
            })
        }
        Err(error) => {
            span.record("output.outcome", "unavailable_roster");
            span.record("otel.status_code", "ERROR");
            Err(error)
        }
    }
}

fn assemble_teams(
    catalog: &GarageQueries,
    players: Vec<BattleParticipant>,
    bots: Vec<BotSeat>,
) -> Result<(Vec<BattleParticipant>, u8)> {
    let mut assessed_players = Vec::with_capacity(players.len());
    for player in players {
        let tank = player
            .vehicle
            .vehicle_type_id
            .and_then(|id| i32::try_from(id).ok())
            .and_then(|id| catalog.matchmaking_vehicle(id))
            .context("Random Battle player's vehicle has no tier or class")?;
        assessed_players.push((player, tank));
    }
    let mut rng = fastrand::Rng::new();
    rng.shuffle(&mut assessed_players);
    assessed_players.sort_by_key(|(_, tank)| std::cmp::Reverse(tank.tier));
    let tiers = TierWindow::from_players(assessed_players.iter().map(|(_, tank)| tank.tier));
    let mut teams = Teams::default();
    let mut participants = Vec::with_capacity(RANDOM_BATTLE_SEATS);
    let mut battle_level = 0;
    for (mut player, tank) in assessed_players {
        player.team = teams.next(Some(tank.class_tag), &mut rng).add(tank);
        battle_level = battle_level.max(tank.tier);
        participants.push(player);
    }
    let mut candidates: Vec<MatchmakingVehicle> = catalog.matchmaking_bot_vehicles().collect();
    let mut unavailable = 0;
    for bot in bots {
        let team = teams.next(None, &mut rng);
        let (tank, vehicle) = loop {
            let tank = team
                .choose_bot(&mut candidates, tiers, &mut rng)
                .context("No playable matchmaking bot vehicle")?;
            let loadout = CustomBattleLoadout::stock(tank.id);
            match catalog.custom_battle_vehicle(&loadout, None) {
                Ok(Some(vehicle)) => break (tank, vehicle),
                Ok(None) => {
                    tracing::warn!(vehicle.id = tank.id, "Stock bot vehicle is unavailable")
                }
                Err(error) => {
                    tracing::warn!(vehicle.id = tank.id, %error, "Could not project stock bot vehicle")
                }
            }
            candidates.retain(|candidate| candidate.id != tank.id);
            unavailable += 1;
            tracing::Span::current().record("output.bots.unavailable_vehicle_count", unavailable);
        };
        participants.push(BattleParticipant {
            id: ParticipantId::bot(bot.id.0),
            account_id: 0,
            name: bot.name,
            team: team.add(tank),
            tactical_unit: None,
            is_host: false,
            observer: false,
            bot_behavior: Some(bot.behavior),
            customization_display_type: 2,
            vehicle: vehicle_loadout(vehicle),
        });
        battle_level = battle_level.max(tank.tier);
    }
    tracing::Span::current().record("output.bots.unavailable_vehicle_count", unavailable);
    Ok((participants, battle_level))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn numbers_are_per_controller_and_include_stationary_seats() {
        let mut matchmaker = Actor::named("Matchmaker").who_can(HashMap::new());
        let names = ["Quickybaby", "Other", "Quickybaby", "Stationary", "Other"]
            .map(|name| matchmaker.attempts_to(|counts| numbered_name(counts, name.into())));
        assert_eq!(
            names,
            [
                "Quickybaby 1",
                "Other 1",
                "Quickybaby 2",
                "Stationary 1",
                "Other 2"
            ]
        );
    }
}
