use super::{
    ClientKey, Completion, Gateway, LoginError, ParticipantId, PreparedAccount, Ticket,
    TracedCompletion,
};
use blowfish::Blowfish;
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::OwnedSemaphorePermit;
use tracing::{Instrument, Span, field::Empty};

const LOGIN_TO_OTHER_GAME: u8 = 1;
const REPLACED_REASON: &str = "#system_messages:login_to_other_game_wot";

pub(super) struct LoginAttempt {
    pub addr: SocketAddr,
    pub generation: u64,
    pub blowfish: Arc<Blowfish>,
}

pub(super) struct DeferredLogin {
    attempt: LoginAttempt,
    account_id: i64,
    parent: Span,
}

impl Gateway {
    pub(super) fn complete_credentials(
        &mut self,
        attempt: LoginAttempt,
        result: anyhow::Result<Option<i64>>,
        permit: OwnedSemaphorePermit,
    ) {
        if !self
            .admissions
            .is_pending(attempt.addr, attempt.generation, Instant::now())
        {
            Span::current().record("outcome", "admission_expired");
            return;
        }
        match result {
            Ok(Some(account_id)) => {
                self.read_admission_snapshot(attempt, account_id, permit, Span::current())
            }
            Ok(None) => {
                Span::current().record("outcome", "rejected");
                self.reject_login(&attempt, LoginError::InvalidPassword);
            }
            Err(error) => self.reject_account_lookup(&attempt, error),
        }
    }

    pub(super) fn complete_login(
        &mut self,
        attempt: LoginAttempt,
        result: anyhow::Result<Box<PreparedAccount>>,
    ) {
        if !self
            .admissions
            .is_pending(attempt.addr, attempt.generation, Instant::now())
        {
            Span::current().record("outcome", "admission_expired");
            return;
        }
        match result {
            Ok(account) => {
                let span = Span::current();
                span.record("outcome", "authenticated");
                if !account.snapshot.display_name().is_empty() {
                    span.record("user.name", account.snapshot.display_name());
                }
                self.admit(attempt, *account, span);
            }
            Err(error) => self.reject_account_lookup(&attempt, error),
        }
    }

    fn reject_account_lookup(&mut self, attempt: &LoginAttempt, error: anyhow::Error) {
        let span = Span::current();
        span.record("otel.status_code", "ERROR");
        span.record("outcome", "error");
        tracing::error!(%error, "Account lookup failed");
        self.reject_login(attempt, LoginError::DatabaseGeneralFailure);
    }

    #[tracing::instrument(name = "player_sessions.admit", skip_all, fields(ddd.bounded_context.name = "player_sessions", user.id = account.snapshot.id(), input.revision = account.snapshot.revision(), output.outcome = Empty, otel.status_code = Empty))]
    fn admit(&mut self, attempt: LoginAttempt, account: PreparedAccount, parent: Span) {
        let account_id = account.snapshot.id();
        let span = Span::current();
        let previous = self
            .sessions
            .iter()
            .find(|(_, session)| session.account.snapshot.id() == account_id)
            .map(|(&client, session)| (client, session.generation));
        let ticket = self
            .tickets
            .iter()
            .find(|(_, ticket)| ticket.account.snapshot.id() == account_id)
            .map(|(&key, ticket)| (key, ticket.generation));
        if previous.is_some_and(|(_, generation)| generation > attempt.generation)
            || ticket.is_some_and(|(_, generation)| generation > attempt.generation)
        {
            span.record("output.outcome", "superseded");
            self.reject_login(&attempt, LoginError::AlreadyLoggedIn);
            return;
        }
        if self.account_writes.is_pending(account_id) {
            span.record("output.outcome", "waiting_for_write");
            self.deferred_logins.insert(
                attempt.addr,
                DeferredLogin {
                    attempt,
                    account_id,
                    parent,
                },
            );
            return;
        }
        if self
            .admissions
            .snapshot_changed(attempt.addr, attempt.generation)
        {
            span.record("output.outcome", "refreshing_snapshot");
            self.refresh_admission(attempt, account_id, parent);
            return;
        }
        let LoginAttempt {
            addr,
            generation,
            blowfish,
            ..
        } = attempt;
        if !self.admissions.complete(addr, generation, Instant::now()) {
            span.record("output.outcome", "expired");
            return;
        }
        if previous.is_none()
            && ticket.is_none()
            && self.admitted_count() >= self.config.max_clients
        {
            span.record("output.outcome", "full");
            self.login
                .answer_login_error(addr, LoginError::BaseAppOverload, String::new());
            return;
        }
        let destination = match self.base.addr().and_then(|bound| {
            super::super::endpoint::advertised_base(self.config.advertised_base, bound, addr)
        }) {
            Ok(destination) => destination,
            Err(error) => {
                span.record("output.outcome", "destination_unavailable");
                span.record("otel.status_code", "ERROR");
                tracing::error!(%error, "Resolve client-facing BaseApp address");
                self.login
                    .answer_login_error(addr, LoginError::NoBaseApp, String::new());
                return;
            }
        };
        let Some(key) = self.fresh_ticket_key() else {
            span.record("output.outcome", "ticket_unavailable");
            self.login
                .answer_login_error(addr, LoginError::BaseAppOverload, String::new());
            return;
        };
        if self
            .login
            .answer_login_success(addr, destination, key, String::new())
            .is_none()
        {
            span.record("output.outcome", "reply_unavailable");
            return;
        }
        if let Some((client, _)) = previous {
            self.replace_session(client, account_id);
        }
        if let Some((previous_key, _)) = ticket {
            self.tickets.remove(&previous_key);
        }
        self.tickets.insert(
            key,
            Ticket {
                addr,
                generation,
                blowfish,
                account,
                expires: Instant::now() + Duration::from_secs(30),
            },
        );
        span.record(
            "output.outcome",
            if previous.is_some() || ticket.is_some() {
                "replaced"
            } else {
                "admitted"
            },
        );
    }

    pub(super) fn resume_logins(&mut self) {
        let now = Instant::now();
        self.deferred_logins.retain(|&addr, login| {
            let pending = self
                .admissions
                .is_pending(addr, login.attempt.generation, now);
            if !pending {
                login.parent.record("outcome", "admission_expired");
            }
            pending
        });
        let ready: Vec<_> = self
            .deferred_logins
            .extract_if(|_, login| !self.account_writes.is_pending(login.account_id))
            .map(|(_, login)| login)
            .collect();
        for DeferredLogin {
            attempt,
            account_id,
            parent,
        } in ready
        {
            self.refresh_admission(attempt, account_id, parent);
        }
    }

    fn reject_login(&mut self, attempt: &LoginAttempt, error: LoginError) {
        self.admissions
            .complete(attempt.addr, attempt.generation, Instant::now());
        self.login
            .answer_login_error(attempt.addr, error, String::new());
    }

    fn refresh_admission(&mut self, attempt: LoginAttempt, account_id: i64, authentication: Span) {
        let Ok(permit) = self.workers.clone().try_acquire_owned() else {
            authentication.record("outcome", "refresh_busy");
            authentication.in_scope(|| self.reject_login(&attempt, LoginError::RateLimited));
            return;
        };
        self.read_admission_snapshot(attempt, account_id, permit, authentication);
    }

    fn read_admission_snapshot(
        &mut self,
        attempt: LoginAttempt,
        account_id: i64,
        permit: OwnedSemaphorePermit,
        authentication: Span,
    ) {
        if !self.admissions.start_snapshot(
            attempt.addr,
            attempt.generation,
            account_id,
            Instant::now(),
        ) {
            authentication.record("outcome", "admission_expired");
            return;
        }
        let accounts = self.accounts.clone();
        let catalog = self.catalog.clone();
        let sender = self.sender.clone();
        self.runtime.spawn(
            async move {
                let _permit = permit;
                let result = async {
                    let snapshot = accounts.snapshot(account_id).await?;
                    tokio::task::spawn_blocking(wot_platform::observability::in_current_span(
                        move || catalog.prepare(snapshot),
                    ))
                    .await?
                    .map(Box::new)
                }
                .await;
                if sender
                    .try_send(TracedCompletion::new(Completion::Login { attempt, result }))
                    .is_err()
                {
                    Span::current().record("outcome", "completion_unavailable");
                    tracing::error!("Login snapshot completion queue unavailable");
                }
            }
            .instrument(authentication),
        );
    }

    #[tracing::instrument(name = "player_sessions.replace_session", skip_all, fields(ddd.bounded_context.name = "player_sessions", user.id = account_id, output.delivery = Empty, otel.status_code = Empty))]
    fn replace_session(&mut self, client: ClientKey, account_id: i64) {
        let span = Span::current();
        if let Some(entity) = self
            .sessions
            .get(&client)
            .and_then(|session| session.location.garage_entity())
        {
            let result = self
                .base
                .entity(entity)
                .and_then(|mut account| {
                    account.onKickedFromServer(REPLACED_REASON.to_owned(), LOGIN_TO_OTHER_GAME, 0)
                })
                .and_then(|()| self.base.flush_client(client));
            match result {
                Ok(()) => {
                    span.record("output.delivery", "sent");
                }
                Err(error) => {
                    span.record("output.delivery", "failed");
                    span.record("otel.status_code", "ERROR");
                    tracing::warn!(%error, "Could not send replacement notice");
                }
            }
        } else {
            span.record("output.delivery", "unavailable");
        }
        self.base.disconnect_client(client);
        self.remove_session(client);
    }

    pub(super) fn remove_session(&mut self, client: ClientKey) {
        if let Some(participant) = self.temporary.remove(client) {
            self.results.depart(participant);
            if self.battle_clients.remove(&participant).is_some() {
                self.battle_departures
                    .push_back((participant, tracing::Span::current()));
            }
            return;
        }
        if let Some(session) = self.sessions.get(&client) {
            let participant = ParticipantId(session.generation);
            self.xmpp.revoke(session.account.snapshot.id());
            if let Some(player) = self.random_queue.leave(&client) {
                player.wait.record("output.outcome", "disconnected");
            }
            self.remove_training_member(client);
            self.results.depart(participant);
            if self.battle_clients.remove(&participant).is_some() {
                self.battle_departures
                    .push_back((participant, tracing::Span::current()));
            }
            self.sessions.remove(&client);
        }
    }
}
