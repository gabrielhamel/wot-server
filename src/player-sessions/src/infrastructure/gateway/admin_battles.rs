use super::{
    battles::{GarageHandoff, vehicle_loadout},
    *,
};
use crate::application::admin_battles::{
    AvailablePlayer, BattleChoice, BattleLaunchReceipt, BattleOptions, BattleRequest,
    TRAINING_BATTLE_LIMITS, TrainingBattleError, TrainingBattlePlayer, TrainingBattleSeat,
    TrainingBattleSetup,
};
use tokio::sync::oneshot;
use wot_battles::contract::{
    BattleLaunch, BattleLaunchRejection, BattleMode, BattleParameters, BattleParticipant,
    BattlePreparation, BattlePreparationId,
    bots::{BotConnectorId, BotId},
};
use wot_training_rooms::contract::TrainingRoomSettings;

const MAX_PENDING: usize = 4;

pub(super) struct PendingAdminBattle {
    roster: PendingRoster,
    reply: oneshot::Sender<Result<BattleLaunchReceipt, TrainingBattleError>>,
    span: tracing::Span,
}

struct PendingRoster {
    players: Vec<GarageHandoff>,
    connectors: Vec<(usize, BotConnectorId, BotId)>,
}

impl Gateway {
    pub(super) fn handle_admin_battle_request(&mut self, request: BattleRequest) {
        match request {
            BattleRequest::Options(span, reply) => span.in_scope(|| {
                if !reply.is_closed() {
                    let _ = reply.send(self.admin_battle_options());
                }
            }),
            BattleRequest::OwnedLoadout(span, account_id, inventory_id, reply) => {
                span.in_scope(|| {
                    if !reply.is_closed() {
                        let result =
                            self.selected_admin_session(account_id)
                                .and_then(|(_, session)| {
                                    self.catalog
                                        .owned_battle_loadout_options(
                                            &session.account.snapshot,
                                            inventory_id,
                                        )
                                        .map_err(projection_failed)?
                                        .map_err(TrainingBattleError::VehicleUnavailable)
                                });
                        let _ = reply.send(result);
                    }
                })
            }
            BattleRequest::Launch(span, setup, reply) => span.in_scope(|| {
                if reply.is_closed() {
                    return;
                }
                let launch = tracing::info_span!(
                    "player_sessions.start_admin_battle",
                    "ddd.bounded_context.name" = "player_sessions",
                    "input.arena_type_id" = setup.arena_type,
                    "input.round_length.seconds" = setup.duration_seconds,
                    "input.players.count" = setup.players.len(),
                    "input.bots.count" = setup.bots.len(),
                    "input.bots.connector_count" = setup
                        .bots
                        .iter()
                        .filter(|bot| bot.behavior == crate::contract::BotBehavior::Connector)
                        .count(),
                    "input.players.custom_loadout_count" = setup
                        .players
                        .iter()
                        .filter(|p| matches!(p.seat, TrainingBattleSeat::Custom(_)))
                        .count(),
                    "input.players.tactical_unit_member_count" = setup
                        .players
                        .iter()
                        .filter(|player| player.tactical_unit.is_some())
                        .count(),
                    "input.players.owned_override_count" = setup
                        .players
                        .iter()
                        .filter(|p| matches!(
                            p.seat,
                            TrainingBattleSeat::Owned {
                                overrides: Some(_),
                                ..
                            }
                        ))
                        .count(),
                    "input.battle.parameters.count" = setup.parameters.len(),
                    "output.battle.id" = tracing::field::Empty,
                    "output.players.handoff_count" = tracing::field::Empty,
                    "output.outcome" = tracing::field::Empty,
                    "otel.status_code" = tracing::field::Empty
                );
                let result = launch.in_scope(|| self.queue_admin_battle(setup));
                match result {
                    Ok((id, roster)) => {
                        self.pending_battles.insert(
                            id,
                            PendingBattle::Admin(PendingAdminBattle {
                                roster,
                                reply,
                                span: launch,
                            }),
                        );
                    }
                    Err(error) => {
                        launch.in_scope(|| record_launch_failure(error));
                        let _ = reply.send(Err(error));
                    }
                }
            }),
        }
    }

    fn pending_admin_battles(&self) -> impl Iterator<Item = &PendingAdminBattle> {
        self.pending_battles
            .values()
            .filter_map(|pending| match pending {
                PendingBattle::Admin(battle) => Some(battle),
                _ => None,
            })
    }

    pub(super) fn battle_unavailable_reason(
        &self,
        client: &ClientKey,
        session: &Session,
    ) -> Option<&'static str> {
        if session.location == SessionLocation::Arena {
            return Some("In battle");
        }
        if self.random_queue.get(client).is_some() {
            return Some("In the Random Battle queue");
        }
        if self.training_rooms.room_for(client).is_some() {
            return Some("In a Training Room");
        }
        if self.pending_admin_battles().any(|pending| {
            pending
                .roster
                .players
                .iter()
                .any(|player| player.participant == ParticipantId(session.generation))
        }) {
            return Some("Battle is being prepared");
        }
        if session.location.synchronized_entity().is_none() {
            return Some("Garage is loading");
        }
        if session.crew_running
            || self
                .account_writes
                .is_pending(session.account.snapshot.id())
        {
            return Some("Garage update in progress");
        }
        None
    }

    fn admin_training_maps(&self) -> impl Iterator<Item = (i32, &str)> {
        self.battle_worker
            .maps()
            .filter(|_| self.config.training_room_visible)
    }

    #[tracing::instrument(name = "player_sessions.admin_battle_options", skip_all, fields(
        ddd.bounded_context.name = "player_sessions", input.sessions.count = self.sessions.len(),
        output.maps.count = tracing::field::Empty, output.players.count = tracing::field::Empty,
        output.max_entrants = TRAINING_BATTLE_LIMITS.max_entrants,
        output.round_length.min.seconds = TRAINING_BATTLE_LIMITS.min_duration_seconds,
        output.round_length.max.seconds = TRAINING_BATTLE_LIMITS.max_duration_seconds,
        output.round_length.step.seconds = TRAINING_BATTLE_LIMITS.duration_step_seconds,
        output.round_length.default.seconds = TRAINING_BATTLE_LIMITS.default_duration_seconds,
    ))]
    fn admin_battle_options(&self) -> BattleOptions {
        let mut maps: Vec<_> = self
            .admin_training_maps()
            .map(|(id, name)| BattleChoice {
                id,
                name: name.into(),
            })
            .collect();
        maps.sort_unstable_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        let mut players: Vec<_> = self
            .sessions
            .iter()
            .map(|(client, session)| {
                let account = &session.account.snapshot;
                let mut vehicles = self.catalog.battle_vehicle_choices(account);
                vehicles.sort_unstable_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
                AvailablePlayer {
                    id: account.id(),
                    name: account.display_name().into(),
                    unavailable_reason: self.battle_unavailable_reason(client, session),
                    vehicles,
                }
            })
            .collect();
        players.sort_unstable_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        let span = tracing::Span::current();
        span.record("output.maps.count", maps.len());
        span.record("output.players.count", players.len());
        BattleOptions {
            maps,
            players,
            observer_available: self.catalog.training_observer_descriptor().is_some(),
            parameters: BattleParameters::definitions(),
            limits: TRAINING_BATTLE_LIMITS,
        }
    }

    fn queue_admin_battle(
        &mut self,
        setup: TrainingBattleSetup,
    ) -> Result<(BattlePreparationId, PendingRoster), TrainingBattleError> {
        use TrainingBattleError::*;
        let parameters =
            BattleParameters::from_overrides(&setup.parameters).map_err(|_| InvalidParameters)?;
        if !self
            .admin_training_maps()
            .any(|(id, _)| id == setup.arena_type)
            || !TrainingRoomSettings::accepts_duration(setup.duration_seconds)
            || !valid_roster(&setup)
        {
            return Err(InvalidSetup);
        }
        if self.pending_admin_battles().count() >= MAX_PENDING
            || self.reserved_battle_seats() + setup.players.len() > self.config.max_clients
        {
            return Err(Unavailable);
        }
        let mut participants = Vec::new();
        let mut players = Vec::new();
        for player in setup.players {
            let (selected, participant) = self.select_admin_battle_player(player)?;
            players.push(selected);
            participants.push(participant);
        }
        let mut ids = (0..participants.len())
            .map(|_| self.reserve_battle_entity_ids())
            .collect::<Vec<_>>();
        let mut connectors = Vec::new();
        for (index, bot) in setup.bots.into_iter().enumerate() {
            let vehicle = self
                .catalog
                .custom_battle_vehicle(&bot.loadout, None)
                .map_err(projection_failed)?
                .ok_or(InvalidBot)?;
            let entities = self.reserve_battle_entity_ids();
            match (bot.behavior, bot.connector_id) {
                (crate::contract::BotBehavior::Connector, Some(connector_id)) => {
                    let connector_id = BotConnectorId::parse(&connector_id).ok_or(InvalidBot)?;
                    connectors.push((index + 1, connector_id, BotId(entities.vehicle)));
                }
                (crate::contract::BotBehavior::Stationary, None) => {}
                _ => return Err(InvalidBot),
            }
            participants.push(BattleParticipant {
                id: ParticipantId::bot(entities.vehicle),
                account_id: 0,
                name: format!("Bot {}", index + 1),
                team: bot.team,
                tactical_unit: None,
                is_host: false,
                observer: false,
                bot_behavior: Some(bot.behavior),
                customization_display_type: 2,
                vehicle: vehicle_loadout(vehicle),
            });
            ids.push(entities);
        }
        let id = self
            .battle_worker
            .prepare(
                BattleLaunch {
                    arena_type: setup.arena_type,
                    duration: Duration::from_secs(
                        u64::try_from(setup.duration_seconds).map_err(|_| InvalidSetup)?,
                    ),
                    mode: BattleMode::Training,
                    parameters,
                    participants,
                },
                ids,
            )
            .map_err(|_| Unavailable)?;
        Ok((
            id,
            PendingRoster {
                players,
                connectors,
            },
        ))
    }

    fn selected_admin_session(
        &self,
        account_id: i64,
    ) -> Result<(ClientKey, &Session), TrainingBattleError> {
        self.sessions
            .iter()
            .find(|(client, session)| {
                session.account.snapshot.id() == account_id
                    && self.battle_unavailable_reason(client, session).is_none()
            })
            .map(|(&client, session)| (client, session))
            .ok_or(TrainingBattleError::PlayerUnavailable)
    }

    fn select_admin_battle_player(
        &self,
        player: TrainingBattlePlayer,
    ) -> Result<(GarageHandoff, BattleParticipant), TrainingBattleError> {
        use TrainingBattleError::PlayerUnavailable;
        let (client, session) = self.selected_admin_session(player.account_id)?;
        let entity = session.location.garage_entity().ok_or(PlayerUnavailable)?;
        let account = &session.account.snapshot;
        let (vehicle, observer) = match player.seat {
            TrainingBattleSeat::Observer => (
                self.observer_battle_loadout().ok_or(PlayerUnavailable)?,
                true,
            ),
            TrainingBattleSeat::Custom(loadout) => {
                let custom = self
                    .catalog
                    .custom_battle_vehicle(&loadout, Some(account.id()))
                    .map_err(projection_failed)?
                    .ok_or(TrainingBattleError::InvalidPlayerLoadout)?;
                (vehicle_loadout(custom), false)
            }
            TrainingBattleSeat::Owned {
                inventory_id,
                overrides,
            } => {
                let owned = self
                    .catalog
                    .admin_battle_vehicle(account, inventory_id, overrides.as_ref())
                    .map_err(projection_failed)?
                    .map_err(TrainingBattleError::VehicleUnavailable)?;
                (vehicle_loadout(owned), false)
            }
        };
        Ok((
            GarageHandoff {
                client,
                entity,
                participant: ParticipantId(session.generation),
                revision: account.revision(),
            },
            BattleParticipant {
                id: ParticipantId(session.generation),
                account_id: account.id(),
                name: account.display_name().to_owned(),
                team: player.team,
                tactical_unit: player.tactical_unit,
                is_host: false,
                observer,
                bot_behavior: None,
                customization_display_type: account.customization_display_type(),
                vehicle,
            },
        ))
    }

    pub(super) fn complete_admin_battle(
        &mut self,
        pending: PendingAdminBattle,
        result: Result<BattlePreparation>,
    ) {
        pending.span.in_scope(|| {
            let result = self.activate_admin_battle(&pending.roster, result);
            match &result {
                Ok(receipt) => {
                    pending.span.record(
                        "output.outcome",
                        if receipt.players_handed_off < pending.roster.players.len() {
                            "launched_partial"
                        } else {
                            "launched"
                        },
                    );
                }
                Err(error) => record_launch_failure(*error),
            };
            let _ = pending.reply.send(result);
        });
    }

    fn activate_admin_battle(
        &mut self,
        roster: &PendingRoster,
        result: Result<BattlePreparation>,
    ) -> Result<BattleLaunchReceipt, TrainingBattleError> {
        use TrainingBattleError::*;
        let span = tracing::Span::current();
        let battle = match result.map_err(projection_failed)? {
            BattlePreparation::Ready(battle) => battle,
            BattlePreparation::Rejected(BattleLaunchRejection::InvalidRoundLength) => {
                return Err(InvalidParameters);
            }
            BattlePreparation::Rejected(
                BattleLaunchRejection::ArenaUnavailable | BattleLaunchRejection::InvalidRoster,
            ) => return Err(InvalidSetup),
        };
        let players = &roster.players;
        if !players.iter().all(|player| {
            self.sessions.get(&player.client).is_some_and(|session| {
                player.matches(session)
                    && self
                        .battle_unavailable_reason(&player.client, session)
                        .is_none()
            })
        }) {
            return Err(PlayerUnavailable);
        }
        let start = self
            .battle_worker
            .reserve_start()
            .map_err(|_| Unavailable)?;
        let registry = self.battle_worker.bot_connectors();
        let assignments = roster
            .connectors
            .iter()
            .map(|(row, connector, bot)| {
                registry
                    .reserve(connector, *bot)
                    .ok_or(BotConnectorUnavailable(*row))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let handoff = self.handoff_roster(players.iter().copied(), None);
        if handoff.handed_off == 0 {
            return Err(PreparationFailed);
        }
        let id = battle.id();
        span.record("output.battle.id", id);
        let handed_off = self.activate_battle(*battle, start, assignments, handoff);
        Ok(BattleLaunchReceipt {
            battle_id: id,
            players_handed_off: handed_off,
        })
    }
}

fn valid_roster(setup: &TrainingBattleSetup) -> bool {
    let mut accounts = HashSet::new();
    let valid_team = |team| matches!(team, 1 | 2);
    !setup.players.is_empty()
        && setup.players.len() + setup.bots.len() <= TRAINING_BATTLE_LIMITS.max_entrants
        && setup
            .players
            .iter()
            .all(|player| valid_team(player.team) && accounts.insert(player.account_id))
        && setup.bots.iter().all(|bot| valid_team(bot.team))
        && [1, 2].into_iter().all(|team| {
            setup.players.iter().any(|player| {
                player.team == team && !matches!(player.seat, TrainingBattleSeat::Observer)
            }) || setup.bots.iter().any(|bot| bot.team == team)
        })
}

fn projection_failed(error: anyhow::Error) -> TrainingBattleError {
    tracing::Span::current().record("otel.status_code", "ERROR");
    error!(%error, "Could not prepare admin battle");
    TrainingBattleError::PreparationFailed
}

fn record_launch_failure(error: TrainingBattleError) {
    let span = tracing::Span::current();
    span.record("output.outcome", error.outcome());
    if matches!(
        error,
        TrainingBattleError::Unavailable | TrainingBattleError::PreparationFailed
    ) {
        span.record("otel.status_code", "ERROR");
        error!(outcome = error.outcome(), "Admin battle launch failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::gateway::battles::take_preparation;

    #[test]
    fn unknown_and_duplicate_preparation_results_leave_other_replies_pending() {
        let bundle = tempfile::tempdir().unwrap();
        ResourceBundle::write_manifest(bundle.path(), Default::default()).unwrap();
        let resources = ResourceBundle::open(bundle.path()).unwrap();
        let address: SocketAddrV4 = "127.0.0.1:0".parse().unwrap();
        let mut base = base::App::new(address.into(), Default::default()).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut worker = wot_battles::mercury::bind(&mut base, &resources)
            .unwrap()
            .spawn_worker(runtime.handle(), address);
        let [first, second, unknown] = std::array::from_fn(|_| {
            worker
                .prepare_with_roster(|| anyhow::bail!("no roster"), vec![])
                .unwrap()
        });
        let mut pending = HashMap::new();
        let [first_reply, mut second_reply] = [first, second].map(|id| {
            let (reply, result) = oneshot::channel();
            pending.insert(
                id,
                PendingBattle::Admin(PendingAdminBattle {
                    roster: PendingRoster {
                        players: vec![],
                        connectors: vec![],
                    },
                    reply,
                    span: tracing::Span::none(),
                }),
            );
            result
        });
        let log = bundle.path().join("preparation.log");
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(std::fs::File::create(&log).unwrap())
            .finish();
        let _capture = tracing::subscriber::set_default(subscriber);
        assert!(take_preparation(&mut pending, unknown).is_none());
        let Some(PendingBattle::Admin(battle)) = take_preparation(&mut pending, first) else {
            panic!("missing pending dashboard launch");
        };
        assert!(
            battle
                .reply
                .send(Err(TrainingBattleError::PreparationFailed))
                .is_ok()
        );
        assert!(matches!(
            first_reply.blocking_recv(),
            Ok(Err(TrainingBattleError::PreparationFailed))
        ));
        assert!(take_preparation(&mut pending, first).is_none());
        assert!(matches!(
            second_reply.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(matches!(
            take_preparation(&mut pending, second),
            Some(PendingBattle::Admin(_))
        ));
        let warnings = std::fs::read_to_string(log).unwrap();
        for id in [unknown, first] {
            assert!(warnings.contains(&format!("preparation_id={id:?}")));
        }
        assert_eq!(warnings.lines().count(), 2);
        worker.shutdown(runtime.handle()).unwrap();
    }
}
