use super::{battles::GarageHandoff, random_roster::RANDOM_BATTLE_SEATS, *};

pub(super) const ENQUEUE: i16 = 700;
pub(super) const DEQUEUE: i16 = 701;
pub(super) const QUEUE_INFO: i16 = 502;
pub(super) const RANDOMS: u8 = 1;

const ACCOUNT_LOCK: u8 = 3;
const WRONG_VEHICLE: u8 = 4;
const WRONG_ARGS: u8 = 6;
const EVENT_DISABLED: u8 = 14;
const QUEUE_FULL: u8 = 17;
const QUEUE_FAILURE: u8 = 18;

const VEHICLE_CLASSES: [&str; 5] = ["lightTank", "mediumTank", "heavyTank", "SPG", "AT-SPG"];

pub(super) struct RandomSelection {
    pub(super) handoff: GarageHandoff,
    pub(super) inventory: i64,
    pub(super) vehicle: wot_accounts::contract::BattleVehicle,
    class: usize,
    pub(super) wait: tracing::Span,
}

pub(super) type QueuedPlayer = Arc<RandomSelection>;

impl Gateway {
    #[tracing::instrument(name = "player_sessions.enqueue_random_battle", skip_all, fields(
        ddd.bounded_context.name = "player_sessions", input.entity_id = entity.id().0,
        input.args.count = args.len(), input.inventory_id = tracing::field::Empty, user.id = tracing::field::Empty, user.name = tracing::field::Empty,
        output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ), err)]
    pub(super) fn enqueue_random_battle(
        &mut self,
        client: ClientKey,
        entity: EntityKey<Account>,
        args: &[i32],
    ) -> Result<()> {
        let span = tracing::Span::current();
        let reject = |base: &mut base::App, reason: u8, outcome: &'static str| -> Result<()> {
            span.record("output.outcome", outcome);
            base.entity(entity)?
                .onEnqueueFailure(RANDOMS, reason, String::new())?;
            Ok(())
        };
        let [_, inventory, _, _] = args else {
            return reject(&mut self.base, WRONG_ARGS, "invalid_arguments");
        };
        let inventory = i64::from(*inventory);
        span.record("input.inventory_id", inventory);
        let Some(session) = self.sessions.get(&client) else {
            return Ok(());
        };
        let account = &session.account.snapshot;
        span.record("user.id", account.id());
        span.record("user.name", account.display_name());
        if self.random_queue.get(&client).is_some() {
            self.base.entity(entity)?.onEnqueued(RANDOMS)?;
            span.record("output.outcome", "already_queued");
            return Ok(());
        }
        if self.battle_unavailable_reason(&client, session).is_some() {
            return reject(&mut self.base, ACCOUNT_LOCK, "player_unavailable");
        }
        if self.config.max_clients < RANDOM_BATTLE_SEATS {
            return reject(&mut self.base, EVENT_DISABLED, "insufficient_capacity");
        }
        if !self.battle_worker.has_random_map() {
            return reject(&mut self.base, EVENT_DISABLED, "map_unavailable");
        }
        let vehicle = match self.catalog.admin_battle_vehicle(account, inventory, None) {
            Ok(Ok(vehicle)) => vehicle,
            Ok(Err(reason)) => return reject(&mut self.base, WRONG_VEHICLE, reason.outcome()),
            Err(error) => {
                span.record("otel.status_code", "ERROR");
                error!(%error, "Could not load Random Battle vehicle");
                return reject(&mut self.base, QUEUE_FAILURE, "vehicle_projection_failed");
            }
        };
        let class = i32::try_from(vehicle.vehicle_type_id)
            .ok()
            .and_then(|id| self.catalog.matchmaking_vehicle(id))
            .and_then(|vehicle| {
                VEHICLE_CLASSES
                    .iter()
                    .position(|&tag| tag == vehicle.class_tag)
            });
        let Some(class) = class else {
            return reject(&mut self.base, WRONG_VEHICLE, "vehicle_unavailable");
        };
        let selection = Arc::new(RandomSelection {
            handoff: GarageHandoff {
                client,
                participant: ParticipantId(session.generation),
                entity,
                revision: account.revision(),
            },
            inventory,
            vehicle,
            class,
            wait: tracing::info_span!(
                "player_sessions.wait_for_random_battle",
                ddd.bounded_context.name = "player_sessions",
                user.id = account.id(),
                input.inventory_id = inventory,
                output.outcome = tracing::field::Empty,
                otel.status_code = tracing::field::Empty
            ),
        });
        if !self.random_queue.join(client, selection, Instant::now()) {
            return reject(&mut self.base, QUEUE_FULL, "queue_full");
        }
        if let Err(error) = self
            .base
            .entity(entity)
            .and_then(|mut account| account.onEnqueued(RANDOMS))
        {
            if let Some(player) = self.random_queue.leave(&client) {
                player.wait.record("output.outcome", "delivery_failed");
            }
            span.record("output.outcome", "delivery_failed");
            span.record("otel.status_code", "ERROR");
            self.base.disconnect_client(client);
            return Err(error.into());
        }
        span.record("output.outcome", "enqueued");
        Ok(())
    }

    #[tracing::instrument(name = "player_sessions.dequeue_random_battle", skip_all, fields(
        ddd.bounded_context.name = "player_sessions", input.entity_id = entity.id().0,
        output.outcome = tracing::field::Empty,
    ), err)]
    pub(super) fn dequeue_random_battle(
        &mut self,
        client: ClientKey,
        entity: EntityKey<Account>,
    ) -> Result<()> {
        let span = tracing::Span::current();
        if let Some(player) = self.random_queue.leave(&client) {
            span.follows_from(player.wait.id());
            player.wait.record("output.outcome", "cancelled");
            span.record("output.outcome", "dequeued");
        } else {
            span.record("output.outcome", "already_left");
        }
        self.base.entity(entity)?.onDequeued(RANDOMS)?;
        Ok(())
    }

    #[tracing::instrument(name = "player_sessions.random_queue_info", skip_all, fields(
        ddd.bounded_context.name = "player_sessions", input.entity_id = entity.id().0, output.players.count = tracing::field::Empty,
    ), err)]
    pub(super) fn send_random_queue_info(&mut self, entity: EntityKey<Account>) -> Result<()> {
        let mut classes = [0i64; VEHICLE_CLASSES.len()];
        for player in self.random_queue.players() {
            if let Some(count) = classes.get_mut(player.class) {
                *count += 1;
            }
        }
        let count = classes.iter().sum::<i64>();
        tracing::Span::current().record("output.players.count", count);
        let classes = Value::List(classes.into_iter().map(Value::from).collect());
        self.base
            .entity(entity)?
            .receiveQueueInfo(Pickle(wot_platform::pickle!({
                "classes": classes, "players": count
            })))?;
        Ok(())
    }

    pub(super) fn match_random_queue(&mut self, now: Instant) {
        let mut matches = Vec::new();
        loop {
            let players = self
                .random_queue
                .take_due(now, RANDOM_BATTLE_SEATS, |player| {
                    self.sessions
                        .get(&player.handoff.client)
                        .is_none_or(|session| {
                            !session.crew_running
                                && !self
                                    .account_writes
                                    .is_pending(session.account.snapshot.id())
                        })
                });
            if players.is_empty() {
                break;
            }
            matches.push(players);
        }
        for players in matches {
            let Some((first, rest)) = players.split_first() else {
                continue;
            };
            let span = tracing::info_span!(parent: &first.wait, "player_sessions.match_random_battle",
                ddd.bounded_context.name = "player_sessions", input.players.count = players.len());
            for player in rest {
                span.follows_from(player.wait.id());
            }
            span.in_scope(|| self.prepare_random_battle(&players));
        }
    }

    pub(super) fn is_random_ticket_current(&self, player: &QueuedPlayer) -> bool {
        self.random_queue
            .get(&player.handoff.client)
            .is_some_and(|current| Arc::ptr_eq(current, player))
    }

    pub(super) fn retry_random_queue(&mut self, players: &[QueuedPlayer]) {
        for player in players {
            if self.is_random_ticket_current(player) {
                self.random_queue.retry(&player.handoff.client);
            }
        }
    }

    pub(super) fn finish_random_queue(&mut self, players: &[QueuedPlayer], launched: bool) {
        for player in players {
            if !self.is_random_ticket_current(player) {
                continue;
            }
            let client = player.handoff.client;
            self.random_queue.leave(&client);
            let outcome = if !launched {
                "preparation_failed"
            } else if self
                .battle_clients
                .contains_key(&player.handoff.participant)
            {
                "matched"
            } else {
                "handoff_failed"
            };
            player.wait.record("output.outcome", outcome);
            if !launched
                && let Err(error) = self
                    .base
                    .entity(player.handoff.entity)
                    .and_then(|mut entity| entity.onKickedFromQueue(RANDOMS))
            {
                player.wait.record("output.outcome", "delivery_failed");
                player.wait.record("otel.status_code", "ERROR");
                error!(%error, "Could not notify player of Random Battle cancellation");
                self.base.disconnect_client(client);
            }
        }
    }
}
