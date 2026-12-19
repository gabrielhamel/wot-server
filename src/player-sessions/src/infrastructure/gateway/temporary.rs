//! One admission per reserved seat. Only the gateway can bind a reservation to a live channel.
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

const INVITATION_TIMEOUT: Duration = Duration::from_secs(12);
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
    Failed,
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
        matches!(self.admission, Admission::Failed)
            || self.local.as_ref().is_some_and(|sender| sender.is_closed())
            || (!self.ready()
                && (self.remote.as_ref().is_some_and(Reservation::failed)
                    || self.deadline.is_some_and(|deadline| deadline <= now)))
    }

    fn cancel(&mut self, base: &mut base::App) {
        if let Some(client) = self.client() {
            base.disconnect_client(client);
        }
        self.admission = Admission::Failed;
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
}

#[derive(Default)]
pub(super) struct TemporarySessions {
    pending: HashMap<BattlePreparationId, Launch>,
    active: HashMap<ClientKey, ActiveSeat>,
    next_login: Option<Instant>,
    owners: HashMap<ParticipantId, (u32, Option<u8>)>,
    teams: HashMap<ParticipantId, (u32, u8)>,
    closing: VecDeque<(u32, Span)>,
}

impl TemporarySessions {
    pub fn round_ended(&mut self, participant: ParticipantId) {
        self.owners.remove(&participant);
    }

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
        let seat = self.pending_seats().find(|seat| {
            matches!(seat.admission, Admission::Ticket { key: k, addr: origin, .. }
                if key == k && addr.ip() == origin.ip())
        })?;
        if seat.failed(Instant::now()) {
            return None;
        }
        let Admission::Ticket { cipher, .. } =
            std::mem::replace(&mut seat.admission, Admission::Failed)
        else {
            return None;
        };
        let client = base.answer_login_success(addr, cipher)?;
        seat.admission = Admission::Connected {
            client,
            enabled: false,
        };
        Some(client)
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
        self.active.get(&client).map(|seat| seat.participant)
    }

    pub fn remove(&mut self, client: ClientKey) -> Option<ParticipantId> {
        if let Some(seat) = self.pending_seats().find(|s| s.client() == Some(client)) {
            seat.admission = Admission::Failed;
        }
        let seat = self.active.remove(&client)?;
        self.teams.remove(&seat.participant);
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
        let public_id = i64::MAX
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
        input.remote = seat.remote.is_some(), output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty
    ), err)]
    fn invite(&self, seat: &mut Seat) -> Result<()> {
        seat.parent = Span::current();
        let username = format!("seat-{}", secret()?);
        let password = secret()?;
        let key = self.config.private_key.as_deref().map(RsaPublicKey::from);
        let peer = seat
            .remote
            .as_ref()
            .map(|r| r.endpoint)
            .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 0)));
        let address =
            super::super::endpoint::advertised_base(None, self.login.addr()?, peer)?.into();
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
        Span::current().record("output.outcome", "invited");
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
        let destination = self.base.addr().and_then(|bound| {
            super::super::endpoint::advertised_base(self.config.advertised_base, bound, addr)
        });
        let Ok(destination) = destination else {
            self.login
                .answer_login_error(addr, LoginError::NoBaseApp, String::new());
            span.record("outcome", "destination_unavailable");
            span.record("otel.status_code", "ERROR");
            error!("Temporary BaseApp route unavailable");
            seat.admission = Admission::Failed;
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
                if seat.failed(now) {
                    if launch.fallback && seat.remote.is_some() {
                        seat.cancel(&mut self.base);
                        seat.deadline = None;
                        seat.admission = Admission::Reserved;
                    } else {
                        failed = Some(index + 1);
                        break;
                    }
                }
                if matches!(seat.admission, Admission::Reserved)
                    && self.temporary.next_login.is_none_or(|next| now >= next)
                {
                    let parent = seat.parent.clone();
                    if let Err(error) = parent.in_scope(|| self.invite(seat)) {
                        seat.parent.record("otel.status_code", "ERROR");
                        seat.parent.record("output.outcome", "failed");
                        tracing::error!(parent: &seat.parent, %error, "Could not issue temporary admission");
                        seat.admission = Admission::Failed;
                    }
                    self.temporary.next_login = Some(now + LOGIN_SPACING);
                }
            }
            let result = if let Some(row) = failed {
                Some(Err(TrainingBattleError::BotConnectorUnavailable(row).into()))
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
        battle: &PreparedBattle,
        owners: impl Iterator<Item = ParticipantId>,
    ) -> Vec<(ParticipantId, ClientKey)> {
        let Some(launch) = self.temporary.pending.remove(&request) else {
            return vec![];
        };
        let teams: HashMap<_, _> = battle.combatants().collect();
        for id in owners {
            self.temporary
                .owners
                .insert(id, (battle.id(), teams.get(&id).copied()));
        }
        let mut clients = Vec::with_capacity(launch.seats.len());
        for mut seat in launch.seats {
            if let Some(client) = seat.client() {
                let participant = seat.identity.id;
                if let Some(reservation) = &mut seat.remote {
                    reservation.activate();
                }
                if let Some(&team) = teams.get(&participant) {
                    self.temporary
                        .teams
                        .insert(participant, (battle.id(), team));
                }
                self.temporary.active.insert(
                    client,
                    ActiveSeat {
                        participant,
                        _reservation: seat.remote,
                        _local: seat.local,
                    },
                );
                self.battle_clients.insert(participant, client);
                clients.push((participant, client));
            }
        }
        clients
    }

    pub(super) fn release_owner(&mut self, participant: ParticipantId) {
        let Some((battle, team)) = self.temporary.owners.remove(&participant) else {
            return;
        };
        if !self.temporary.owners.values().any(|(id, _)| *id == battle) {
            self.temporary.closing.push_back((battle, Span::current()));
        } else if let Some(team) = team
            && !self
                .temporary
                .owners
                .values()
                .any(|entry| *entry == (battle, Some(team)))
        {
            for (id, seat) in &self.temporary.teams {
                if *seat == (battle, team)
                    && let Some(&client) = self.battle_clients.get(id)
                {
                    if let Err(error) = self
                        .base
                        .reset_player(client)
                        .and_then(|()| self.base.flush_client(client))
                    {
                        tracing::error!(%error, "Could not reset departing participant");
                    }
                    self.base.disconnect_client(client);
                }
            }
        }
    }

    pub(super) fn close_unattended(&mut self) {
        while let Some((id, parent)) = self.temporary.closing.front() {
            if parent
                .in_scope(|| self.battle_worker.close_arena(*id))
                .is_err()
            {
                break;
            }
            self.temporary.closing.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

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
        let mut gateway = Actor::named("LoginApp").who_can(Seat {
            identity: Identity {
                id: ParticipantId(1),
                public_id: i64::MAX - 1,
            },
            remote: None,
            local: None,
            admission: Admission::Invited {
                username: username.clone(),
                password: password.clone(),
            },
            deadline: Some(expiry),
            parent: Span::none(),
        });
        assert!(gateway.asks(|seat| seat.authenticates(&username, &password, issued)));
        assert!(!gateway.asks(|seat| seat.authenticates(&username, "incorrect", issued)));
        assert!(!gateway.asks(|seat| seat.authenticates("other", &password, issued)));
        assert!(!gateway.asks(|seat| seat.authenticates(&username, &password, expiry)));
        gateway.attempts_to(|seat| seat.admission = Admission::Failed);
        assert!(!gateway.asks(|seat| seat.authenticates(&username, &password, issued)));
    }
}
