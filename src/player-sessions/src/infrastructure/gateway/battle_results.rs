//! Connect a frozen arena to the participating garages and native Avatar streams.
mod codec;
mod notifications;

use super::garage_response::queue_response;
use super::*;
use tracing::Span;
use wot_accounts::contract::garage::{
    BattleParticipation, BattleReport, BattleSettlement, SettledBattle,
};
use wot_battles::contract::{BattleResults, ParticipantDeparture, PlayerScore};
use wot_resources::script::BattleResultLayout;

pub(super) use notifications::{ACK, GET, REQUEST_LAST, Request};

const AVATAR_STREAM: u16 = 100;

pub(super) struct Results {
    layout: Arc<BattleResultLayout>,
    active: HashMap<ParticipantId, u32>,
    accounts: HashMap<(u32, ParticipantId), Option<BattleParticipation>>,
    waiting: VecDeque<Job>,
    settling: usize,
    streams: HashMap<ParticipantId, Stream>,
    returning: VecDeque<Returning>,
    queries: VecDeque<notifications::Query>,
}

enum Stream {
    Preparing,
    Ready(Span, Vec<u8>),
}

struct Returning {
    participant: ParticipantId,
    parent: Span,
    deadline: Instant,
}

struct Job {
    parent: Span,
    results: Arc<BattleResults>,
    participant: ParticipantId,
    account_id: i64,
    seat: Seat,
}

enum Seat {
    Account(Option<BattleParticipation>),
    Temporary,
}

pub(super) enum Completion {
    Settlement {
        participant: ParticipantId,
        battle: u32,
        arena_id: u64,
        account_id: i64,
        result: Result<SettledBattle>,
    },
    Temporary {
        participant: ParticipantId,
        battle: u32,
        result: Result<BattleReport>,
    },
    Query(notifications::Response),
}

impl Results {
    pub(super) fn new(resources: &ResourceBundle) -> Result<Self> {
        Ok(Self {
            layout: Arc::new(
                resources
                    .battle_result_layout()
                    .context("Load native battle result layouts")?,
            ),
            active: HashMap::new(),
            accounts: HashMap::new(),
            waiting: VecDeque::new(),
            settling: 0,
            streams: HashMap::new(),
            returning: VecDeque::new(),
            queries: VecDeque::new(),
        })
    }

    pub(super) fn enter(&mut self, battle: u32, participant: ParticipantId) {
        self.active.insert(participant, battle);
    }

    pub(super) fn register(&mut self, battle: u32, participant: ParticipantId) {
        self.enter(battle, participant);
        self.accounts.insert((battle, participant), None);
    }

    pub(super) fn bind_loadout(
        &mut self,
        battle: u32,
        participant: ParticipantId,
        seat: BattleParticipation,
    ) {
        if let Some(capture) = self.accounts.get_mut(&(battle, participant)) {
            *capture = Some(seat);
        }
    }

    pub(super) fn depart(&mut self, participant: ParticipantId) {
        self.active.remove(&participant);
        self.returning
            .retain(|seat| seat.participant != participant);
        if let Some(Stream::Ready(parent, _)) = self.streams.remove(&participant) {
            parent.record("output.outcome", "departed");
        }
    }

    pub(super) fn backlogged(&self, capacity: usize) -> bool {
        self.waiting.len() >= capacity || self.accounts.len() >= 2 * capacity
    }

    #[tracing::instrument(name = "player_sessions.queue_battle_results", skip_all, fields(
        ddd.bounded_context.name = "player_sessions", input.battle.id = results.battle_id,
        input.arena.id = results.arena_unique_id, input.players.count = results.players.len(),
        output.players.count = tracing::field::Empty,
    ))]
    pub(super) fn enqueue(&mut self, results: Arc<BattleResults>) {
        let span = Span::current();
        let initial = self.waiting.len();
        for player in &results.players {
            let participant = player.participant;
            let loadout = self.accounts.remove(&(results.battle_id, participant));
            if player.observer || !player.has_entered {
                continue;
            }
            let seat = match loadout {
                Some(seat) => Seat::Account(
                    seat.filter(|_| results.battle_started && results.finish_reason != 5),
                ),
                None if self.active.get(&participant) == Some(&results.battle_id) => {
                    Seat::Temporary
                }
                None => continue,
            };
            if self.active.get(&participant) == Some(&results.battle_id) {
                self.streams.insert(participant, Stream::Preparing);
            }
            self.waiting.push_back(Job {
                parent: span.clone(),
                results: results.clone(),
                participant,
                account_id: player.account_id,
                seat,
            });
        }
        span.record("output.players.count", self.waiting.len() - initial);
    }
}

fn recipient(results: &BattleResults, participant: ParticipantId) -> Result<&PlayerScore> {
    results
        .players
        .iter()
        .find(|p| p.participant == participant)
        .context("Missing participant in completed battle")
}

fn settlement(
    results: &BattleResults,
    player: &PlayerScore,
    participation: Option<BattleParticipation>,
) -> BattleSettlement {
    let (base_xp, base_credits) = results.base_rewards(player);
    let hp = player.max_health.max(0);
    let remaining = if player.death_reason >= 0 || player.left_early {
        0
    } else {
        player.health.clamp(0, hp)
    };
    BattleSettlement {
        arena_id: results.arena_unique_id,
        started_at: results.arena_create_time,
        victory: results.winner_team == player.team && !player.left_early,
        base_xp,
        achievement_xp: results.achievement_bonus(player).0,
        base_credits,
        health_lost: (hp - remaining) as u32,
        module_hp_lost: player.module_hp_lost.clone(),
        shells_fired: player.spent_shells.clone(),
        consumables_used: player.used_consumables.clone(),
        participation,
    }
}

impl Gateway {
    pub(super) fn finish_round(
        &mut self,
        participant: ParticipantId,
        departure: ParticipantDeparture,
    ) {
        if matches!(departure, ParticipantDeparture::Entered)
            && self.results.streams.contains_key(&participant)
        {
            self.results.returning.push_back(Returning {
                participant,
                parent: Span::current(),
                deadline: Instant::now() + Duration::from_secs(2),
            });
        } else {
            self.return_from_battle(participant, departure);
        }
    }

    fn release_reports(&mut self) {
        let now = Instant::now();
        for _ in 0..self.results.returning.len() {
            let Some(mut seat) = self.results.returning.pop_front() else {
                break;
            };
            let participant = seat.participant;
            match self.results.streams.get(&participant) {
                Some(Stream::Ready(..)) => {
                    // The client exits on receipt. Preserve the results period and give
                    // its Avatar one maintenance interval to confirm before reset.
                    seat.deadline = now + MAINTENANCE_INTERVAL;
                    if let Some(Stream::Ready(span, bytes)) =
                        self.results.streams.remove(&participant)
                        && let Some(&client) = self.battle_clients.get(&participant)
                    {
                        span.in_scope(|| match self.send_avatar_report(client, &bytes) {
                            Ok(()) => {
                                span.record("output.outcome", "streamed");
                            }
                            Err(error) => {
                                span.record("output.outcome", "delivery_failed");
                                span.record("otel.status_code", "ERROR");
                                error!(%error, "Could not deliver a battle report");
                            }
                        });
                    }
                }
                _ if now >= seat.deadline => {
                    seat.parent.in_scope(|| {
                        self.return_from_battle(participant, ParticipantDeparture::Entered)
                    });
                    continue;
                }
                _ => {}
            }
            self.results.returning.push_back(seat);
        }
    }

    pub(super) fn finish_settlements(&mut self) -> Result<()> {
        self.results.active.clear();
        self.results.returning.clear();
        self.results.queries.clear();
        self.results
            .waiting
            .retain(|job| matches!(job.seat, Seat::Account(_)));
        self.battle_worker.drain_results(|results, parent| {
            parent.in_scope(|| self.results.enqueue(Arc::from(results)));
        });
        let until = Instant::now() + Duration::from_secs(10);
        while !self.results.waiting.is_empty() || self.results.settling != 0 {
            self.start_results();
            let remaining = until.saturating_duration_since(Instant::now());
            anyhow::ensure!(
                !remaining.is_zero(),
                "Battle settlement shutdown timed out with {} queued and {} in progress",
                self.results.waiting.len(),
                self.results.settling
            );
            if let Ok(TracedCompletion { parent, value }) = self
                .completions
                .recv_timeout(remaining.min(MAINTENANCE_INTERVAL))
            {
                parent.in_scope(|| self.complete(value));
            }
        }
        Ok(())
    }

    pub(super) fn start_results(&mut self) {
        self.release_reports();
        for _ in 0..self.results.waiting.len() {
            if self.workers.available_permits() == 0 {
                break;
            }
            let Some(job) = self.results.waiting.pop_front() else {
                break;
            };
            let permit = match job.seat {
                Seat::Account(_) => self.reserve_worker_write(job.account_id),
                Seat::Temporary => self.workers.clone().try_acquire_owned().ok(),
            };
            let Some(permit) = permit else {
                self.results.waiting.push_back(job);
                continue;
            };
            let Job {
                parent,
                results,
                participant,
                account_id,
                seat,
            } = job;
            if matches!(seat, Seat::Account(_)) {
                self.results.settling += 1;
            }
            let battle = results.battle_id;
            let arena_id = results.arena_unique_id;
            let layout = self.results.layout.clone();
            let garage = self.garage.clone();
            let sender = self.sender.clone();
            let span = tracing::info_span!(parent: &parent, "player_sessions.prepare_battle_report",
                ddd.bounded_context.name = "player_sessions", input.battle.id = battle,
                input.arena.id = arena_id, input.participant.id = participant.0, user.id = account_id,
                output.outcome = tracing::field::Empty, output.cache_recovery = tracing::field::Empty,
                otel.status_code = tracing::field::Empty);
            self.runtime.spawn(
                async move {
                    let _queue = parent;

                    let completion = match seat {
                        Seat::Account(loadout) => {
                            let result = async {
                                let player = recipient(&results, participant)?;
                                let input = settlement(&results, player, loadout);
                                garage
                                    .settle_battle(account_id, input, move |payout| {
                                        let player = recipient(&results, participant)?;
                                        codec::encode(&layout, &results, player, &payout)
                                    })
                                    .await
                            }
                            .await;
                            Completion::Settlement {
                                participant,
                                battle,
                                arena_id,
                                account_id,
                                result,
                            }
                        }
                        Seat::Temporary => {
                            let result = tokio::task::spawn_blocking(
                                wot_platform::observability::in_current_span(move || {
                                    let player = recipient(&results, participant)?;
                                    codec::encode(
                                        &layout,
                                        &results,
                                        player,
                                        &codec::base_payout(&results, player),
                                    )
                                }),
                            )
                            .await
                            .map_err(anyhow::Error::from)
                            .and_then(|report| report);
                            Completion::Temporary {
                                participant,
                                battle,
                                result,
                            }
                        }
                    };
                    queue_response(sender, permit, super::Completion::BattleResults(completion))
                        .await;
                }
                .instrument(span),
            );
        }
        self.start_result_queries();
    }

    pub(super) fn complete_result(&mut self, completion: Completion) {
        let span = Span::current();
        let (participant, battle, report) = match completion {
            Completion::Settlement {
                participant,
                battle,
                arena_id,
                account_id,
                result,
            } => {
                self.results.settling = self.results.settling.saturating_sub(1);
                self.finish_account_write(account_id);
                let report = result.map(|settled| {
                    if let Some(prepared) = settled.recovery {
                        span.record(
                            "output.cache_recovery",
                            self.recover_replayed_garage(*prepared),
                        );
                    }
                    if let Some(change) = settled.change {
                        self.publish_account_change(*change);
                    }
                    self.notify_returned_player(account_id, arena_id, &settled.report.notification);
                    settled.report
                });
                (participant, battle, report)
            }
            Completion::Temporary {
                participant,
                battle,
                result,
            } => (participant, battle, result),
            Completion::Query(response) => return self.complete_query(response),
        };
        let current = self.results.active.get(&participant) == Some(&battle);
        match report {
            Ok(report) if current => {
                self.results
                    .streams
                    .insert(participant, Stream::Ready(span, report.details));
            }
            Ok(_) => {
                span.record("output.outcome", "departed");
            }
            Err(error) => {
                if current {
                    self.results.streams.remove(&participant);
                }
                span.record("output.outcome", "failed");
                span.record("otel.status_code", "ERROR");
                error!(%error, "Could not prepare a battle report");
            }
        }
    }

    #[tracing::instrument(name = "player_sessions.avatar_report", skip_all, fields(
        ddd.bounded_context.name = "player_sessions", input.request_id = AVATAR_STREAM,
        output.bytes = data.len(), output.delivery = tracing::field::Empty,
    ), err)]
    fn send_avatar_report(&mut self, client: ClientKey, data: &[u8]) -> Result<()> {
        self.base.push_resource(
            client,
            AVATAR_STREAM,
            super::commands::resource_description(data),
            data,
        )?;
        Span::current().record("output.delivery", "sent");
        Ok(())
    }
}
