//! One admission per reserved seat. Only the gateway can bind a reservation to a live channel.
use super::super::endpoint::direct_endpoint;
use super::*;
use crate::{application::connectors::Reservation, contract::TrainingBattleError};
use rsa::{
    RsaPublicKey,
    pkcs1::EncodeRsaPublicKey,
    rand_core::{OsRng, RngCore},
};
use subtle::ConstantTimeEq;
use tokio::sync::watch;
use tracing::Span;
use wot_battles::contract::{BattlePreparation, PreparedBattle};

const RESET_ACK_TIMEOUT: Duration = Duration::from_secs(2);
const INVITATION_TIMEOUT: Duration = Duration::from_secs(12);
// Gameface player models carry account IDs as JavaScript numbers.
const MAX_ROSTER_ID: i64 = (1 << 53) - 1;
const LOGIN_SPACING: Duration = Duration::from_millis(160);

#[derive(Clone, Copy)]
pub(super) struct Identity {
    pub id: ParticipantId,
    pub public_id: i64,
}

enum Admission {
    Reserved,
    Invited {
        username: String,
        password: String,
    },
    Ticket {
        key: u32,
        addr: SocketAddr,
        cipher: Arc<Blowfish>,
    },
    Connected {
        client: ClientKey,
        enabled: bool,
    },
    Failed(&'static str),
}

pub(super) struct Seat {
    pub identity: Identity,
    remote: Option<Reservation>,
    local: Option<watch::Sender<bool>>,
    admission: Admission,
    deadline: Option<Instant>,
    parent: Span,
}

impl Seat {
    fn authenticates(&self, user: &str, secret: &str, now: Instant) -> bool {
        let Admission::Invited { username, password } = &self.admission else {
            return false;
        };
        username == user
            && bool::from(password.as_bytes().ct_eq(secret.as_bytes()))
            && !self.failed(now)
    }

    fn client(&self) -> Option<ClientKey> {
        match self.admission {
            Admission::Connected { client, .. } => Some(client),
            _ => None,
        }
    }

    fn ready(&self) -> bool {
        matches!(self.admission, Admission::Connected { enabled: true, .. })
    }

    fn failed(&self, now: Instant) -> bool {
        matches!(self.admission, Admission::Failed(_))
            || self.local.as_ref().is_some_and(|sender| sender.is_closed())
            || (!self.ready()
                && (self.remote.as_ref().is_some_and(Reservation::failed)
                    || self.deadline.is_some_and(|deadline| deadline <= now)))
    }

    fn stage(&self) -> &'static str {
        match self.admission {
            Admission::Reserved => "invitation",
            Admission::Invited { .. } => "login_app",
            Admission::Ticket { .. } => "base_app",
            Admission::Connected { enabled: false, .. } => "enable_entities",
            Admission::Connected { enabled: true, .. } => "ready",
            Admission::Failed(stage) => stage,
        }
    }

    fn fail(&mut self) {
        self.admission = Admission::Failed(self.stage());
    }

    #[tracing::instrument(name = "player_sessions.bot.accept_ticket", parent = &self.parent,
        skip_all, fields(
            ddd.bounded_context.name = "player_sessions",
            input.participant.id = self.identity.id.0,
            output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty
        )
    )]
    fn accept_ticket(&mut self, addr: SocketAddr, base: &mut base::App) -> Option<ClientKey> {
        let Admission::Ticket {
            addr: origin,
            cipher,
            ..
        } = &self.admission
        else {
            return None;
        };
        let span = Span::current();
        if addr.ip() != origin.ip() {
            span.record("output.outcome", "peer_mismatch");
            tracing::warn!("Temporary BaseApp ticket came from a different IP than LoginApp");
            return None;
        }
        if self.failed(Instant::now()) {
            span.record("output.outcome", "inactive");
            return None;
        }
        let Some(client) = base.answer_login_success(addr, Arc::clone(cipher)) else {
            self.fail();
            span.record("output.outcome", "reply_failed");
            span.record("otel.status_code", "ERROR");
            error!("Could not establish temporary BaseApp session");
            return None;
        };
        span.record("output.outcome", "accepted");
        self.admission = Admission::Connected {
            client,
            enabled: false,
        };
        Some(client)
    }

    fn cancel(&mut self, base: &mut base::App) {
        if !matches!(self.admission, Admission::Reserved) {
            let stage = self.stage();
            self.parent.record("output.stage", stage);
            if self.failed(Instant::now()) {
                self.parent.record("output.outcome", "admission_failed");
                self.parent.record("otel.status_code", "ERROR");
                error!(parent: &self.parent, stage, "Bot could not join the prepared arena");
            } else {
                self.parent.record("output.outcome", "cancelled");
            }
        }
        if let Some(client) = self.client() {
            base.disconnect_client(client);
        }
        self.admission = Admission::Reserved;
        self.deadline = None;
        self.remote = None;
        if let Some(stop) = self.local.take() {
            let _ = stop.send(true);
        }
    }
}

struct Launch {
    seats: Vec<Seat>,
    reserved_at: Instant,
    fallback: bool,
    prepared: Option<Box<PreparedBattle>>,
}

struct ActiveSeat {
    participant: ParticipantId,
    _reservation: Option<Reservation>,
    _local: Option<watch::Sender<bool>>,
    reset: Option<(Instant, Span)>,
}

#[derive(Default)]
pub(super) struct TemporarySessions {
    pending: HashMap<BattlePreparationId, Launch>,
    active: HashMap<ClientKey, ActiveSeat>,
    next_login: Option<Instant>,
}

impl TemporarySessions {
    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    pub fn len(&self) -> usize {
        self.active.len()
            + self
                .pending
                .values()
                .map(|launch| launch.seats.len())
                .sum::<usize>()
    }

    pub fn invitation_parent(&self, username: &str) -> Option<tracing::Id> {
        self.pending
            .values()
            .flat_map(|launch| &launch.seats)
            .find_map(|seat| match &seat.admission {
                Admission::Invited { username: user, .. } if user == username => seat.parent.id(),
                _ => None,
            })
    }

    pub fn enable_parent(&self, client: ClientKey) -> Option<tracing::Id> {
        self.pending
            .values()
            .flat_map(|launch| &launch.seats)
            .find(|seat| seat.client() == Some(client))
            .and_then(|seat| seat.parent.id())
    }

    fn pending_seats(&mut self) -> impl Iterator<Item = &mut Seat> {
        self.pending
            .values_mut()
            .flat_map(|launch| &mut launch.seats)
    }

    pub fn begin(&mut self, request: BattlePreparationId, seats: Vec<Seat>, fallback: bool) {
        if !seats.is_empty() {
            self.pending.insert(
                request,
                Launch {
                    seats,
                    reserved_at: Instant::now(),
                    fallback,
                    prepared: None,
                },
            );
        }
    }

    pub fn cancel(&mut self, request: BattlePreparationId, base: &mut base::App) {
        if let Some(mut launch) = self.pending.remove(&request) {
            for seat in &mut launch.seats {
                seat.cancel(base);
            }
        }
    }

    pub fn contains_ticket(&self, key: u32) -> bool {
        self.pending
            .values()
            .flat_map(|launch| &launch.seats)
            .any(|s| matches!(s.admission, Admission::Ticket { key: k, .. } if key == k))
    }

    pub fn defer(
        &mut self,
        request: BattlePreparationId,
        result: Result<BattlePreparation>,
    ) -> Option<Result<BattlePreparation>> {
        match (self.pending.get_mut(&request), result) {
            (Some(launch), Ok(BattlePreparation::Ready(battle))) if launch.prepared.is_none() => {
                launch.prepared = Some(battle);
                None
            }
            (_, result) => Some(result),
        }
    }

    pub fn take_ticket(
        &mut self,
        key: u32,
        addr: SocketAddr,
        base: &mut base::App,
    ) -> Option<ClientKey> {
        self.pending_seats()
            .find(|seat| matches!(seat.admission, Admission::Ticket { key: k, .. } if key == k))?
            .accept_ticket(addr, base)
    }

    pub fn enable(&mut self, client: ClientKey) -> Option<ParticipantId> {
        let seat = self.pending_seats().find(|s| s.client() == Some(client))?;
        if seat.failed(Instant::now()) {
            return None;
        }
        seat.admission = Admission::Connected {
            client,
            enabled: true,
        };
        Some(seat.identity.id)
    }

    pub fn participant(&self, client: ClientKey) -> Option<ParticipantId> {
        self.active
            .get(&client)
            .filter(|seat| seat.reset.is_none())
            .map(|seat| seat.participant)
    }

    pub fn await_reset(&mut self, client: ClientKey, span: Span) {
        if let Some(seat) = self.active.get_mut(&client) {
            seat.reset = Some((Instant::now() + RESET_ACK_TIMEOUT, span));
        }
    }

    pub fn finish_resets(&mut self, base: &mut base::App, now: Instant) {
        self.active.retain(|&client, seat| {
            let Some((deadline, span)) = &seat.reset else {
                return true;
            };
            if base.has_pending_reliable(client) {
                if now < *deadline {
                    return true;
                }
                span.record("output.outcome", "reset_timeout");
                span.record("otel.status_code", "ERROR");
                tracing::warn!(parent: span, "Final arena reset was not acknowledged");
            } else {
                span.record("output.outcome", "temporary_closed");
            }
            base.disconnect_client(client);
            false
        });
    }

    pub fn remove(&mut self, client: ClientKey) -> Option<ParticipantId> {
        if let Some(seat) = self.pending_seats().find(|s| s.client() == Some(client)) {
            seat.fail();
        }
        let seat = self.active.remove(&client)?;
        if let Some((_, span)) = seat.reset {
            span.record("output.outcome", "temporary_disconnected");
        }
        Some(seat.participant)
    }
}

const SECRET_BYTES: usize = 24;
const SECRET_LENGTH: usize = SECRET_BYTES * 4 / 3;

fn is_temporary_username(username: &str) -> bool {
    username.strip_prefix("seat-").is_some_and(|id| {
        id.len() == SECRET_LENGTH
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

fn secret() -> Result<String> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let mut bytes = [0; SECRET_BYTES];
    OsRng
        .try_fill_bytes(&mut bytes)
        .context("Generate temporary admission")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Gateway {
    pub(super) fn arena_participant(&self, client: ClientKey) -> Option<ParticipantId> {
        self.sessions
            .get(&client)
            .filter(|s| s.location == SessionLocation::Arena)
            .map(|s| ParticipantId(s.generation))
            .or_else(|| self.temporary.participant(client))
    }

    pub(super) fn admitted_count(&self) -> usize {
        self.sessions.len() + self.tickets.len() + self.temporary.len()
    }

    pub(super) fn reserve_seat(&mut self, remote: Option<Reservation>) -> Result<Seat> {
        let id = ParticipantId(
            self.admissions
                .allocate()
                .context("Admission IDs exhausted")?,
        );
        let public_id = MAX_ROSTER_ID
            .checked_sub(i64::try_from(id.0)?)
            .filter(|v| *v > 0)
            .context("Temporary identity range exhausted")?;
        anyhow::ensure!(
            !self
                .sessions
                .values()
                .any(|session| session.account.snapshot.id() == public_id),
            "Duplicate public identity"
        );
        Ok(Seat {
            identity: Identity { id, public_id },
            remote,
            local: None,
            admission: Admission::Reserved,
            deadline: None,
            parent: Span::current(),
        })
    }

    #[tracing::instrument(name = "player_sessions.bot.assign", skip_all, fields(
        ddd.bounded_context.name = "player_sessions", input.participant.id = seat.identity.id.0,
        input.bot.slot = slot, input.remote = seat.remote.is_some(), output.outcome = tracing::field::Empty,
        output.stage = tracing::field::Empty,
        otel.status_code = tracing::field::Empty
    ), err)]
    fn invite(&self, seat: &mut Seat, slot: usize) -> Result<()> {
        seat.parent = Span::current();
        let username = format!("seat-{}", secret()?);
        let password = secret()?;
        let key = self.config.private_key.as_deref().map(RsaPublicKey::from);
        let peer = seat
            .remote
            .as_ref()
            .map(|r| r.endpoint)
            .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 0)));
        let address = direct_endpoint(self.login.addr()?, peer)?.into();
        if let Some(remote) = &mut seat.remote {
            let der = key
                .as_ref()
                .map(|key| key.to_pkcs1_der().map(|k| k.as_bytes().to_vec()))
                .transpose()?
                .unwrap_or_default();
            anyhow::ensure!(
                remote.connect(address, username.clone(), password.clone(), der),
                "Connector unavailable"
            );
        } else {
            let client = wot_client::Client::new(self.base.shared_dispatch());
            let login = wot_client::Login {
                address,
                username: username.clone(),
                password: password.clone(),
                public_key: key.map(Arc::new),
            };
            let (stop, cancel) = watch::channel(false);
            seat.local = Some(stop);
            self.runtime.spawn(
                async move {
                    if let Err(error) = client.stationary(login, cancel).await {
                        Span::current().record("otel.status_code", "ERROR");
                        tracing::error!(%error,"Stationary client failed");
                    }
                }
                .instrument(Span::current()),
            );
        }
        seat.admission = Admission::Invited { username, password };
        seat.deadline = Some(Instant::now() + INVITATION_TIMEOUT);
        Ok(())
    }

    pub(super) fn try_invitation(
        &mut self,
        username: &str,
        password: &str,
        addr: SocketAddr,
    ) -> bool {
        if !is_temporary_username(username) {
            return false;
        }
        let span = Span::current();
        let ticket_key = self.fresh_ticket_key();
        let now = Instant::now();
        let Some(seat) = self
            .temporary
            .pending_seats()
            .find(|seat| seat.authenticates(username, password, now))
        else {
            span.record("outcome", "rejected");
            self.login
                .answer_login_error(addr, LoginError::InvalidPassword, String::new());
            return true;
        };
        let destination = self
            .base
            .addr()
            .and_then(|bound| direct_endpoint(bound, addr));
        let Ok(destination) = destination else {
            self.login
                .answer_login_error(addr, LoginError::NoBaseApp, String::new());
            span.record("outcome", "destination_unavailable");
            span.record("otel.status_code", "ERROR");
            error!("Temporary BaseApp route unavailable");
            seat.fail();
            return true;
        };
        let Some(key) = ticket_key else {
            self.login
                .answer_login_error(addr, LoginError::BaseAppOverload, String::new());
            span.record("outcome", "ticket_unavailable");
            return true;
        };
        if let Some(cipher) = self
            .login
            .answer_login_success(addr, destination, key, String::new())
        {
            seat.admission = Admission::Ticket { key, addr, cipher };
            span.record("outcome", "temporary_admission");
        } else {
            span.record("outcome", "reply_unavailable");
        }
        true
    }

    pub(super) fn fresh_ticket_key(&self) -> Option<u32> {
        (0..16).find_map(|_| {
            let mut bytes = [0; 4];
            OsRng.try_fill_bytes(&mut bytes).ok()?;
            let key = u32::from_ne_bytes(bytes);
            (key != 0 && !self.tickets.contains_key(&key) && !self.temporary.contains_ticket(key))
                .then_some(key)
        })
    }

    pub(super) fn poll_temporary_launches(&mut self) {
        if self.temporary.pending.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut requests: Vec<_> = self
            .temporary
            .pending
            .iter()
            .filter_map(|(id, launch)| launch.prepared.as_ref().map(|_| (launch.reserved_at, *id)))
            .collect();
        requests.sort_unstable_by_key(|(reserved_at, _)| *reserved_at);
        for (_, request) in requests {
            let Some(mut launch) = self.temporary.pending.remove(&request) else {
                continue;
            };
            let cancelled = match self.pending_battles.get(&request) {
                Some(PendingBattle::Admin(battle)) => battle.reply.is_closed(),
                Some(PendingBattle::Random(battle)) => battle
                    .players
                    .iter()
                    .any(|player| !self.is_random_ticket_current(player)),
                _ => false,
            };
            if cancelled && let Some(battle) = launch.prepared.take() {
                self.temporary.pending.insert(request, launch);
                self.finish_preparation(request, Ok(BattlePreparation::Ready(battle)));
                continue;
            }
            let mut failed = None;
            for (index, seat) in launch.seats.iter_mut().enumerate() {
                let slot = index + 1;
                if seat.failed(now) {
                    if launch.fallback && seat.remote.is_some() {
                        seat.cancel(&mut self.base);
                    } else {
                        failed = Some(if matches!(seat.admission, Admission::Reserved) {
                            TrainingBattleError::BotConnectorUnavailable(slot)
                        } else {
                            TrainingBattleError::BotAdmissionFailed(slot)
                        });
                        break;
                    }
                }
                if matches!(seat.admission, Admission::Reserved)
                    && self.temporary.next_login.is_none_or(|next| now >= next)
                {
                    let parent = seat.parent.clone();
                    if let Err(error) = parent.in_scope(|| self.invite(seat, slot)) {
                        seat.parent.record("otel.status_code", "ERROR");
                        tracing::error!(parent: &seat.parent, %error, "Could not issue temporary admission");
                        seat.fail();
                    }
                    self.temporary.next_login = Some(now + LOGIN_SPACING);
                }
            }
            let result = if let Some(error) = failed {
                Some(Err(error.into()))
            } else if launch.seats.iter().all(Seat::ready) {
                launch
                    .prepared
                    .take()
                    .map(|battle| Ok(BattlePreparation::Ready(battle)))
            } else {
                None
            };
            self.temporary.pending.insert(request, launch);
            if let Some(result) = result {
                self.finish_preparation(request, result);
            }
        }
    }

    pub(super) fn activate_temporary(
        &mut self,
        request: BattlePreparationId,
    ) -> Vec<(ParticipantId, ClientKey)> {
        let Some(launch) = self.temporary.pending.remove(&request) else {
            return vec![];
        };
        let mut clients = Vec::with_capacity(launch.seats.len());
        for mut seat in launch.seats {
            if let Some(client) = seat.client() {
                seat.parent.record("output.stage", "ready");
                seat.parent.record("output.outcome", "invited");
                let participant = seat.identity.id;
                if let Some(reservation) = &mut seat.remote {
                    reservation.activate();
                }
                self.temporary.active.insert(
                    client,
                    ActiveSeat {
                        participant,
                        _reservation: seat.remote,
                        _local: seat.local,
                        reset: None,
                    },
                );
                self.battle_clients.insert(participant, client);
                clients.push((participant, client));
            }
        }
        clients
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    fn pending(admission: Admission, expiry: Instant) -> Seat {
        Seat {
            identity: Identity {
                id: ParticipantId(1),
                public_id: MAX_ROSTER_ID - 1,
            },
            remote: None,
            local: None,
            admission,
            deadline: Some(expiry),
            parent: Span::none(),
        }
    }

    #[test]
    fn a_different_ip_cannot_consume_the_temporary_ticket() {
        use opentelemetry::trace::TracerProvider;
        use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
        use tracing_subscriber::prelude::*;

        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("ticket-test")));
        let _capture = tracing::subscriber::set_default(subscriber);
        let mut base = base::App::new("127.0.0.1:0".parse().unwrap(), Default::default()).unwrap();
        let ticket = Admission::Ticket {
            key: 42,
            addr: "10.0.1.2:41000".parse().unwrap(),
            cipher: Arc::new(Blowfish::new_from_slice(&[42; 56]).unwrap()),
        };
        let mut bot =
            Actor::named("Bot").who_can(pending(ticket, Instant::now() + INVITATION_TIMEOUT));
        let other = "10.0.1.3:41000".parse().unwrap();
        assert!(
            bot.attempts_to(|seat| seat.accept_ticket(other, &mut base))
                .is_none()
        );
        assert!(bot.asks(|seat| matches!(seat.admission, Admission::Ticket { key: 42, .. })));
        let spans = exporter.get_finished_spans().unwrap();
        let rejection = spans
            .iter()
            .find(|s| s.name == "player_sessions.bot.accept_ticket")
            .unwrap();
        assert!(
            rejection
                .attributes
                .iter()
                .any(|a| a.key.as_str() == "output.outcome"
                    && a.value.to_string() == "peer_mismatch")
        );
    }

    #[test]
    fn only_a_current_invitation_authenticates_the_reserved_seat() {
        let issued = Instant::now();
        let password = secret().unwrap();
        let username = format!("seat-{}", secret().unwrap());
        assert!(is_temporary_username(&username));
        let account = "seat-aaaaaaaaaaaaaaaaaaaa@example.org";
        assert_eq!(account.len(), username.len());
        assert!(!is_temporary_username(account));
        let expiry = issued + INVITATION_TIMEOUT;
        let mut gateway = Actor::named("LoginApp").who_can(pending(
            Admission::Invited {
                username: username.clone(),
                password: password.clone(),
            },
            expiry,
        ));
        assert!(gateway.asks(|seat| seat.authenticates(&username, &password, issued)));
        assert!(!gateway.asks(|seat| seat.authenticates(&username, "incorrect", issued)));
        assert!(!gateway.asks(|seat| seat.authenticates("other", &password, issued)));
        assert!(!gateway.asks(|seat| seat.authenticates(&username, &password, expiry)));
        gateway.attempts_to(Seat::fail);
        assert!(!gateway.asks(|seat| seat.authenticates(&username, &password, issued)));
    }
}
