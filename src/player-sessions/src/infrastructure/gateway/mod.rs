use super::{
    bootstrap,
    schema::{Account, AccountBase, AccountBootstrap, ServerStats},
};
use crate::domain::{AccountWrites, Admissions, SessionLocation};
use anyhow::{Context, Result};
use blowfish::{Blowfish, cipher::KeyInit};
use rsa::RsaPrivateKey;
use wot_accounts::contract::{
    GameAccounts, PreparedAccount,
    garage::{GarageCommands, GarageQueries},
};
use wot_battles::{
    contract::{BattlePreparationId, BattleRuntime, BattleWorker, ParticipantId},
    mercury::MercuryArena,
};
mod account_updates;
mod admin_battles;
mod admission;
mod ammunition;
mod battles;
mod commands;
mod cosmetics;
mod crew;
mod expendables;
mod garage_bootstrap;
mod garage_response;
mod grants;
mod metrics;
mod premium;
mod progression;
mod random_battle;
mod random_queue;
mod random_roster;
mod settings;
mod social;
mod sockets;
mod store;
mod temporary;
mod training;
use crate::application::store::StoreToken;
use admission::{DeferredLogin, LoginAttempt};
use battles::PendingBattle;
use wot_social::contract::{Contact, Conversations, Player, SocialService};

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    net::{SocketAddr, SocketAddrV4},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::Semaphore};
use tracing::{Instrument, error, info};
use wot_platform::client_formats::pickle::{self, Value};
use wot_platform::mercury::app::{
    base::{self, ClientKey},
    entity::{EntityKey, Pickle},
    login::{self, element::LoginError},
};
use wot_platform::mercury::script;
use wot_resources::ResourceBundle;

const SYNC_DATA: i16 = 100;
const SYNC_SHOP: i16 = 300;
const SYNC_DOSSIERS: i16 = 600;
const SERVER_STATS: i16 = 501;
const ADD_SETTINGS: i16 = 1600;
const STREAM: i16 = 1;
const SUCCESS: i16 = 0;
const CACHE: i16 = 2;
const FAILURE: i16 = -1;
const SET_ACTIVE_VEHICLE_SEASON: i16 = 121;
const RESET_SESSION_STATS: i16 = 10035;
const REQUEST_NO_RESPONSE: i16 = 202;
const MAINTENANCE_INTERVAL: Duration = Duration::from_millis(100);

/// Attaches the Battles adapter once the shared BaseApp is ready.
pub type BindBattles = fn(&mut base::App, &ResourceBundle) -> Result<BattleRuntime>;

pub struct GatewayAccounts {
    pub accounts: GameAccounts,
    pub catalog: GarageQueries,
    pub garage: GarageCommands,
}

pub struct GatewayConfig {
    pub login_bind: SocketAddrV4,
    pub base_bind: SocketAddrV4,
    pub advertised_base: Option<SocketAddrV4>,
    pub private_key: Option<Arc<RsaPrivateKey>>,
    pub max_clients: usize,
    pub max_pending: usize,
    pub training_room_visible: bool,
    pub periphery_id: u32,
}

struct Ticket {
    generation: u64,
    addr: SocketAddr,
    blowfish: Arc<Blowfish>,
    account: PreparedAccount,
    expires: Instant,
}
struct Session {
    generation: u64,
    account: Arc<PreparedAccount>,
    location: SessionLocation<EntityKey<Account>>,
    training_invite_next: Instant,
    garage_return: Option<tracing::Span>,
    reported_premium_expiry: Option<u32>,
    store_token: Option<StoreToken>,
    crew_running: bool,
    crew_queue: VecDeque<crew::QueuedCrewCommand>,
    social_pending: Option<social::PendingOperation>,
    social_ready: bool,
    social_budget: wot_social::contract::RequestBudget,
    contacts: social::PresenceRoster,
    social_next: Instant,
    message_next: Instant,
}

struct TracedCompletion {
    parent: tracing::Span,
    value: Completion,
}

impl TracedCompletion {
    fn new(value: Completion) -> Self {
        Self {
            parent: tracing::Span::current(),
            value,
        }
    }
}

enum Completion {
    Social {
        client: ClientKey,
        entity: EntityKey<Account>,
        request: social::Request,
        result: Result<social::Reply>,
    },
    Credentials {
        attempt: LoginAttempt,
        result: Result<Option<i64>>,
        permit: tokio::sync::OwnedSemaphorePermit,
    },
    Login {
        attempt: LoginAttempt,
        result: Result<Box<PreparedAccount>>,
    },
    Ammunition(ammunition::Completion),
    Progression(progression::Completion),
    Settings(settings::Completion),
    Grant(grants::Completion),
    Store(store::Completion),
}

pub struct Gateway {
    xmpp: super::xmpp::XmppServer,
    social: SocialService,
    conversations: Conversations,
    login: login::App,
    base: base::App,
    config: GatewayConfig,
    catalog: GarageQueries,
    accounts: crate::application::ClientAccounts,
    garage: GarageCommands,
    admissions: Admissions,
    deferred_logins: HashMap<SocketAddr, DeferredLogin>,
    tickets: HashMap<u32, Ticket>,
    sessions: HashMap<ClientKey, Session>,
    connectors: crate::contract::BotConnectors,
    temporary: temporary::TemporarySessions,
    battle_worker: BattleWorker,
    pending_battles: HashMap<BattlePreparationId, PendingBattle>,
    admin_battle_requests:
        tokio::sync::mpsc::Receiver<crate::application::admin_battles::BattleRequest>,
    admin_battles: crate::contract::TrainingBattleLaunches,
    battle_departures: VecDeque<(ParticipantId, tracing::Span)>,
    battle_clients: HashMap<ParticipantId, ClientKey>,
    metrics: Option<metrics::GatewayMetrics>,
    #[cfg(feature = "integration-test-support")]
    handoff_disconnects: crate::test_support::HandoffDisconnects,
    account_bootstrap: AccountBootstrap,
    garage_bootstraps: garage_bootstrap::GarageJobs,
    training_rooms: training::Rooms,
    random_queue: crate::domain::RandomQueue<ClientKey, random_queue::QueuedPlayer>,
    account_writes: AccountWrites,
    grants: tokio::sync::mpsc::Receiver<crate::application::grants::GrantRequest>,
    grant_handle: crate::PlayerGrants,
    store: Option<store::StoreAccess>,
    completions: mpsc::Receiver<TracedCompletion>,
    sender: mpsc::SyncSender<TracedCompletion>,
    workers: Arc<Semaphore>,
    runtime: Handle,
}

impl Gateway {
    pub fn bind(
        bind_battles: BindBattles,
        config: GatewayConfig,
        resources: &ResourceBundle,
        GatewayAccounts {
            accounts,
            catalog,
            garage,
        }: GatewayAccounts,
        social: SocialService,
        runtime: Handle,
    ) -> Result<Self> {
        anyhow::ensure!(
            (1..=256).contains(&config.max_clients) && (1..=256).contains(&config.max_pending),
            "Client and pending limits must be between 1 and 256"
        );
        anyhow::ensure!(
            config
                .advertised_base
                .is_none_or(|address| !address.ip().is_unspecified() && address.port() != 0),
            "Advertised BaseApp address must have a reachable IP and nonzero port"
        );
        let mut login =
            login::App::new(config.login_bind.into()).context("Bind login UDP socket")?;
        if let Some(key) = &config.private_key {
            login.set_encryption(key.clone());
        }
        let script =
            script::load(resources).context("Load client script ABI from resource bundle")?;
        let (base_socket, xmpp_listener) = sockets::bind_base(config.base_bind.into())?;
        let mut base = base::App::from_socket(base_socket, script);
        base.register::<Account>()
            .context("Bind garage Account schema")?;
        let account_bootstrap =
            AccountBootstrap::bind(base.dispatch()).context("Bind garage Account creation data")?;
        let battles = bind_battles(&mut base, resources)?;
        let (sender, completions) = mpsc::sync_channel(config.max_pending + 2 * config.max_clients);
        let workers = Arc::new(Semaphore::new(config.max_pending));
        let (grant_handle, grants) = crate::PlayerGrants::channel();
        let admissions = Admissions::new(config.max_pending);
        let xmpp = super::xmpp::XmppServer::from_listener(
            xmpp_listener,
            social.clone(),
            config.max_clients,
            &runtime,
        )?;
        let SocketAddr::V4(base_address) = base.addr()? else {
            anyhow::bail!("Arena replication requires an IPv4 BaseApp");
        };
        info!(login = %login.addr()?, base = %base_address, advertised_base = ?config.advertised_base, "Garage gateway ready");
        let battle_worker = battles.spawn_worker(&runtime, base_address);
        let connectors = crate::contract::BotConnectors::default();
        let (admin_battles, admin_battle_requests) =
            crate::contract::TrainingBattleLaunches::channel(connectors.clone());
        if config.training_room_visible && !battle_worker.has_maps() {
            tracing::warn!(
                "Training Room creation is unavailable. Re-extract the resource bundle with arena definitions."
            );
        }
        let garage_bootstraps =
            garage_bootstrap::GarageJobs::new(config.max_clients, garage_bootstrap::CONCURRENCY);
        let random_queue = crate::domain::RandomQueue::new(config.max_clients);
        Ok(Self {
            xmpp,
            random_queue,
            social,
            conversations: Conversations::default(),
            login,
            base,
            config,
            garage,
            catalog,
            accounts: crate::application::ClientAccounts::new(accounts),
            admissions,
            deferred_logins: HashMap::new(),
            tickets: HashMap::new(),
            sessions: HashMap::new(),
            connectors,
            temporary: Default::default(),
            battle_worker,
            pending_battles: HashMap::new(),
            admin_battles,
            admin_battle_requests,
            battle_departures: VecDeque::new(),
            battle_clients: HashMap::new(),
            metrics: None,
            #[cfg(feature = "integration-test-support")]
            handoff_disconnects: Default::default(),
            account_bootstrap,
            garage_bootstraps,
            training_rooms: training::Rooms::default(),
            account_writes: AccountWrites::default(),
            grants,
            grant_handle,
            store: None,
            completions,
            sender,
            workers,
            runtime,
        })
    }

    #[cfg(feature = "integration-test-support")]
    #[doc(hidden)]
    pub fn handoff_disconnects(&self) -> crate::test_support::HandoffDisconnects {
        self.handoff_disconnects.clone()
    }

    pub fn addresses(&self) -> Result<(SocketAddr, SocketAddr)> {
        Ok((self.login.addr()?, self.base.addr()?))
    }

    pub fn bot_connectors(&self) -> crate::contract::BotConnectors {
        self.connectors.clone()
    }

    pub fn training_battle_launches(&self) -> crate::contract::TrainingBattleLaunches {
        self.admin_battles.clone()
    }

    pub fn player_grants(&self) -> crate::PlayerGrants {
        self.grant_handle.clone()
    }

    pub fn configure_metrics(&mut self, meter: &opentelemetry::metrics::Meter) {
        self.login.configure_metrics(meter);
        self.base.configure_metrics(meter);
        let metrics = metrics::GatewayMetrics::new(meter);
        metrics.record_counts(
            self.sessions.len(),
            self.temporary.active_count(),
            self.battle_worker.active_count(),
        );
        self.metrics = Some(metrics);
    }

    pub fn run(mut self, stop: Arc<AtomicBool>) -> Result<()> {
        let interval = MAINTENANCE_INTERVAL;
        let mut tick = Instant::now() + interval;
        while !stop.load(Ordering::Relaxed) {
            for client in self.base.take_disconnected_clients() {
                self.remove_session(client);
            }
            self.poll_battles();
            self.poll_temporary_launches();
            self.poll_garage_bootstraps();
            if let Ok(request) = self.admin_battle_requests.try_recv() {
                self.handle_admin_battle_request(request);
            }
            while let Ok(completion) = self.completions.try_recv() {
                let TracedCompletion { parent, value } = completion;
                parent.in_scope(|| self.complete(value));
            }
            self.resume_logins();
            if let Ok(request) = self.grants.try_recv() {
                self.start_grant(request);
            }
            if let Some(request) = self
                .store
                .as_mut()
                .and_then(|store| store.requests.try_recv().ok())
            {
                self.handle_store(request);
            }
            self.tickets
                .retain(|_, ticket| ticket.expires > Instant::now());
            match self
                .login
                .poll_until(Instant::now() + Duration::from_millis(1))
            {
                login::Event::Login(event) => self.authenticate(event),
                login::Event::IoError(error) => {
                    error!(client = ?error.addr, error = %error.error, "Login packet failed")
                }
                _ => {}
            }
            match self
                .base
                .poll_until(Instant::now() + Duration::from_millis(1))
            {
                base::Event::Login(event) => self.enter(event),
                base::Event::EnableEntities(event) => {
                    if let Err(error) = self.enable(event.client) {
                        error!(%error, "Garage bootstrap failed");
                        self.base.disconnect_client(event.client);
                    }
                }
                base::Event::BaseMethod(event) => self.handle_base_method(event),
                base::Event::CellMethod(event) => self.handle_battle_control(event),
                base::Event::IoError(error) => error!(error = %error.error, "Base packet failed"),
                _ => {}
            }
            if Instant::now() >= tick {
                self.match_random_queue(Instant::now());
                self.admissions.expire(Instant::now());
                self.expire_premium();
                self.temporary.finish_resets(&mut self.base, Instant::now());
                self.base.disconnect_idle_clients(Duration::from_secs(120));
                let now = Instant::now();
                if let Some(metrics) = &self.metrics {
                    metrics.record_counts(
                        self.sessions.len(),
                        self.temporary.active_count(),
                        self.battle_worker.active_count(),
                    );
                }
                tick += interval;
                if tick <= now {
                    tick = now + interval;
                }
            }
        }
        if let Some(metrics) = &self.metrics {
            metrics.record_counts(0, 0, 0);
        }
        if let Err(error) = self.battle_worker.shutdown(&self.runtime) {
            error!(%error, "Battle worker failed");
        }
        info!("Garage gateway stopped");
        Ok(())
    }

    fn authenticate(&mut self, event: login::LoginEvent) {
        let addr = event.addr;
        let language = serde_json::from_str::<serde_json::Value>(&event.request.context)
            .ok()
            .and_then(|value| {
                value
                    .get("lang_id")?
                    .as_str()
                    .filter(|language| language.len() <= 32)
                    .map(str::to_owned)
            });
        let digest = event.request.digest.map(|digest| {
            digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        });
        let username = super::credentials::account_username(&event.request.username);
        let parent = username
            .as_ref()
            .ok()
            .and_then(|name| self.temporary.invitation_parent(name));
        let span = tracing::info_span!(
            parent: parent, "game.authenticate",
            "ddd.bounded_context.name" = "player_sessions",
            outcome = tracing::field::Empty,
            "otel.status_code" = tracing::field::Empty,
            "user.id" = tracing::field::Empty,
            "user.name" = tracing::field::Empty,
            "user.email" = tracing::field::Empty,
            "wot.client.protocol_version" = event.request.protocol,
            "wot.client.resource_digest" = digest.as_deref(),
            "wot.client.language" = language.as_deref(),
            "network.protocol.name" = "mercury",
            "client.address" = %addr.ip(),
            "client.port" = addr.port(),
            "network.peer.address" = %addr.ip(),
            "network.peer.port" = addr.port(),
            "network.transport" = "udp",
        );
        span.in_scope(|| self.start_authentication(event, username));
    }

    fn start_authentication(
        &mut self,
        event: login::LoginEvent,
        username: Result<String, LoginError>,
    ) {
        let addr = event.addr;
        let span = tracing::Span::current();
        let username = match username {
            Ok(username) => username,
            Err(error) => {
                span.record("outcome", "invalid_username");
                self.login.answer_login_error(addr, error, String::new());
                return;
            }
        };
        if self.try_invitation(&username, &event.request.password, addr) {
            return;
        }
        let Ok(blowfish) = Blowfish::new_from_slice(&event.request.blowfish_key) else {
            span.record("outcome", "malformed_request");
            self.login
                .answer_login_error(addr, LoginError::MalformedRequest, String::new());
            return;
        };
        let Ok(permit) = self.workers.clone().try_acquire_owned() else {
            span.record("outcome", "rate_limited");
            self.login
                .answer_login_error(addr, LoginError::RateLimited, String::new());
            return;
        };
        let Some(generation) = self.admissions.begin(addr, Instant::now()) else {
            span.record("outcome", "admission_unavailable");
            return;
        };
        let accounts = self.accounts.clone();
        let sender = self.sender.clone();
        self.runtime.spawn(
            async move {
                let result = accounts
                    .authenticate(&username, event.request.password)
                    .await;
                if let Ok(Some(account_id)) = &result {
                    let span = tracing::Span::current();
                    span.record("user.id", account_id.to_string());
                    if let Some((local, domain)) = username.split_once('@')
                        && !local.is_empty()
                        && domain.contains('.')
                        && !username.chars().any(char::is_whitespace)
                    {
                        span.record("user.email", username.as_str());
                    }
                }
                if sender
                    .try_send(TracedCompletion::new(Completion::Credentials {
                        attempt: LoginAttempt {
                            addr,
                            generation,
                            blowfish: Arc::new(blowfish),
                        },
                        result,
                        permit,
                    }))
                    .is_err()
                {
                    tracing::Span::current().record("outcome", "completion_unavailable");
                    error!("Credential verification completion queue unavailable");
                }
            }
            .instrument(span),
        );
    }

    fn complete(&mut self, completion: Completion) {
        match completion {
            Completion::Social {
                client,
                entity,
                request,
                result,
            } => {
                if let Err(error) = self.social_complete(client, entity, request, result) {
                    error!(%error, "Social response failed");
                }
            }
            Completion::Credentials {
                attempt,
                result,
                permit,
            } => {
                self.complete_credentials(attempt, result, permit);
            }
            Completion::Login { attempt, result } => self.complete_login(attempt, result),
            Completion::Progression(completion) => self.complete_progression(completion),
            Completion::Ammunition(completion) => self.complete_ammunition(completion),
            Completion::Grant(completion) => self.complete_grant(completion),
            Completion::Store(completion) => self.complete_store(completion),
            Completion::Settings(completion) => self.complete_settings(completion),
        }
    }

    fn enter(&mut self, event: base::LoginEvent) {
        let Some(ticket) = self.tickets.get(&event.login_key) else {
            if let Some(client) =
                self.temporary
                    .take_ticket(event.login_key, event.addr, &mut self.base)
                && self.base.update_frequency(client, 10, 1, 0).is_err()
            {
                self.base.disconnect_client(client);
            }
            return;
        };
        if ticket.expires <= Instant::now() || ticket.addr.ip() != event.addr.ip() {
            return;
        }
        let Some(ticket) = self.tickets.remove(&event.login_key) else {
            return;
        };
        if let Some(client) = self.base.answer_login_success(event.addr, ticket.blowfish) {
            self.sessions.insert(
                client,
                Session {
                    generation: ticket.generation,
                    account: Arc::new(ticket.account),
                    location: SessionLocation::AwaitingGarage,
                    training_invite_next: Instant::now(),
                    garage_return: None,
                    reported_premium_expiry: None,
                    store_token: None,
                    crew_running: false,
                    crew_queue: VecDeque::new(),
                    social_pending: None,
                    social_ready: false,
                    social_budget: Default::default(),
                    contacts: social::PresenceRoster::default(),
                    social_next: Instant::now(),
                    message_next: Instant::now(),
                },
            );
            let _ = self.base.update_frequency(client, 10, 1, 0);
        }
    }
}
