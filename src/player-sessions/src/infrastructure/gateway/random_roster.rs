use super::{battles::vehicle_loadout, *};
use crate::{
    application::connectors::Reservation,
    contract::BotConnectors,
    domain::matchmaking::{Teams, TierWindow},
};
use wot_accounts::contract::{CustomBattleLoadout, MatchmakingVehicle};
use wot_battles::contract::{
    BattleLaunch, BattleMode, BattleParameters, BattleParticipant, RANDOM_TEAM_SIZE,
};

pub(super) const RANDOM_BATTLE_SEATS: usize = 2 * RANDOM_TEAM_SIZE;

struct BotSeat {
    identity: temporary::Identity,
    name: String,
}

impl Gateway {
    pub(super) fn prepare_random_roster(
        &mut self,
        players: Vec<BattleParticipant>,
    ) -> Result<(BattlePreparationId, usize)> {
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
        let mut seats = Vec::new();
        let mut bots = Vec::new();
        let mut assignments = 0;
        for (name, remote) in bot_controllers(players.len(), self.connectors.clone()) {
            assignments += usize::from(remote.is_some());
            let seat = self.reserve_seat(remote)?;
            bots.push(BotSeat {
                identity: seat.identity,
                name,
            });
            seats.push(seat);
        }
        let catalog = self.catalog.clone();
        let id = self.battle_worker.prepare_with_roster(
            move || form_random_battle(&catalog, arena, duration, players, bots),
            ids,
        )?;
        self.temporary.begin(id, seats, true);
        Ok((id, assignments))
    }
}

fn bot_controllers(
    players: usize,
    connectors: BotConnectors,
) -> impl Iterator<Item = (String, Option<Reservation>)> {
    let mut counts = HashMap::<String, usize>::new();
    (players..RANDOM_BATTLE_SEATS).map(move |_| {
        let (controller, remote) = match connectors.reserve_random() {
            Some((name, reservation)) => (name, Some(reservation)),
            None => ("Stationary".to_owned(), None),
        };
        let count = counts.entry(controller.clone()).or_default();
        *count += 1;
        (format!("{controller} {count}"), remote)
    })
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
            id: bot.identity.id,
            account_id: bot.identity.public_id,
            name: bot.name,
            team: team.add(tank),
            tactical_unit: None,
            is_host: false,
            observer: false,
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
    use crate::domain::RandomQueue;
    use wot_bot_protocol::MAX_SEATS_PER_CONNECTOR;
    use wot_screenplay::Actor;

    #[test]
    fn solo_driver_gets_29_stationary_teammates_and_opponents_at_the_queue_deadline() {
        let entered = Instant::now();
        let deadline = entered + Duration::from_secs(30);
        let mut matchmaker = Actor::named("Matchmaker").who_can(RandomQueue::new(30));
        assert!(matchmaker.attempts_to(|queue| queue.join(1, "Solo Driver", entered)));
        let due = |now| {
            move |queue: &mut RandomQueue<_, _>| queue.take_due(now, RANDOM_BATTLE_SEATS, |_| true)
        };
        assert!(
            matchmaker
                .attempts_to(due(deadline - Duration::from_millis(1)))
                .is_empty()
        );
        let players = matchmaker.attempts_to(due(deadline));
        assert_eq!(players, ["Solo Driver"]);
        let names = bot_controllers(players.len(), BotConnectors::default())
            .map(|(name, reservation)| {
                assert!(reservation.is_none());
                name
            })
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            (1..=29)
                .map(|id| format!("Stationary {id}"))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn each_connector_and_the_stationary_fallback_number_their_own_seats() {
        let registry = BotConnectors::default();
        let (sender, _inbox) = tokio::sync::mpsc::channel(1);
        let connectors = ["First", "Second"].map(|name| {
            registry
                .register(name, "127.0.0.1:20018".parse().unwrap(), sender.clone())
                .unwrap()
        });
        let mut occupied = Vec::new();
        for connector in &connectors {
            occupied.extend(
                (0..MAX_SEATS_PER_CONNECTOR - 2).map(|_| registry.reserve(&connector.id).unwrap()),
            );
        }
        let matchmaker = Actor::named("Matchmaker").who_can(registry);
        let seats =
            matchmaker.asks(|registry| bot_controllers(24, registry.clone()).collect::<Vec<_>>());
        let mut names = seats
            .iter()
            .map(|(name, remote)| (name.as_str(), remote.is_some()))
            .collect::<Vec<_>>();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                ("First 1", true),
                ("First 2", true),
                ("Second 1", true),
                ("Second 2", true),
                ("Stationary 1", false),
                ("Stationary 2", false),
            ]
        );
    }
}
