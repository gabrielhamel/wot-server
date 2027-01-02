//! Private garage history and the service channel link to a single native report.
use super::*;
use crate::infrastructure::schema::ChatAction;
use wot_platform::mercury::app::entity::EntityId;

pub(in crate::infrastructure::gateway) const GET: i16 = 1500;
pub(in crate::infrastructure::gateway) const ACK: i16 = 1501;
pub(in crate::infrastructure::gateway) const REQUEST_LAST: u8 = 22;
const PERSONAL_SYS_MESSAGE: u8 = 22;
const BATTLE_RESULTS: i32 = 2;

#[derive(Clone, Copy)]
pub(in crate::infrastructure::gateway) enum Request {
    Read(u64),
    Acknowledge(u64),
    Notifications(i64),
}

impl Request {
    pub(in crate::infrastructure::gateway) fn notifications(
        request: i64,
        channel: EntityId,
        int_arg: i64,
        short_arg: i16,
        first: &[u8],
        second: &[u8],
    ) -> Option<Self> {
        (channel.0 == 0 && int_arg == 0 && short_arg == 0 && first.is_empty() && second.is_empty())
            .then_some(Self::Notifications(request))
    }
}

pub(super) struct Query {
    parent: Span,
    client: ClientKey,
    entity: EntityKey<Account>,
    account_id: i64,
    request_id: i16,
    request: Request,
}

enum Reply {
    Report(Option<BattleReport>),
    Acknowledged(bool),
    Notifications(i64, Vec<(u64, Vec<u8>)>),
}

pub(in crate::infrastructure::gateway) struct Response {
    client: ClientKey,
    entity: EntityKey<Account>,
    account_id: i64,
    request_id: i16,
    result: Result<Reply>,
}

impl Gateway {
    #[tracing::instrument(name = "player_sessions.request_battle_report", skip_all, fields(
        ddd.bounded_context.name = "player_sessions", input.request_id = request_id,
        input.entity_id = entity.id().0, user.id = tracing::field::Empty, input.arena.id = tracing::field::Empty,
        output.notifications.count = tracing::field::Empty, output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    ), err)]
    pub(in crate::infrastructure::gateway) fn request_result(
        &mut self,
        client: ClientKey,
        entity: EntityKey<Account>,
        request_id: i16,
        request: Request,
    ) -> Result<()> {
        let span = Span::current();
        let Some(session) = self.sessions.get_mut(&client) else {
            return Ok(());
        };
        let account_id = session.account.snapshot.id();
        span.record("user.id", account_id);
        match request {
            Request::Read(arena) | Request::Acknowledge(arena) => {
                span.record("input.arena.id", arena);
            }
            Request::Notifications(request) => {
                span.record("input.request_id", request);
            }
        }
        if self.results.queries.len() >= 2 * self.config.max_clients
            || !session.result_requests.admit(Instant::now())
        {
            span.record("output.outcome", "busy");
            if request_id != REQUEST_NO_RESPONSE {
                self.base
                    .entity(entity)?
                    .onCmdResponse(request_id, FAILURE, String::new())?;
            }
            return Ok(());
        };
        self.results.queries.push_back(Query {
            parent: span,
            client,
            entity,
            account_id,
            request_id,
            request,
        });
        Ok(())
    }

    pub(super) fn start_result_queries(&mut self) {
        while !self.results.queries.is_empty() {
            let Ok(permit) = self.workers.clone().try_acquire_owned() else {
                break;
            };
            let Some(Query {
                parent,
                client,
                entity,
                account_id,
                request_id,
                request,
            }) = self.results.queries.pop_front()
            else {
                break;
            };
            let garage = self.garage.clone();
            let sender = self.sender.clone();
            self.runtime.spawn(
                async move {
                    let result = match request {
                        Request::Read(arena) => garage
                            .battle_report(account_id, arena)
                            .await
                            .map(Reply::Report),
                        Request::Acknowledge(arena) => garage
                            .acknowledge_battle_notification(account_id, arena)
                            .await
                            .map(Reply::Acknowledged),
                        Request::Notifications(request) => garage
                            .unread_battle_notifications(account_id)
                            .await
                            .map(|messages| Reply::Notifications(request, messages)),
                    };
                    let response = Response {
                        client,
                        entity,
                        account_id,
                        request_id,
                        result,
                    };
                    queue_response(
                        sender,
                        permit,
                        super::super::Completion::BattleResults(Completion::Query(response)),
                    )
                    .await;
                }
                .instrument(parent),
            );
        }
    }

    pub(super) fn complete_query(&mut self, response: Response) {
        let span = Span::current();
        let Response {
            client,
            entity,
            account_id,
            request_id,
            result,
        } = response;
        if !self.sessions.get(&client).is_some_and(|s| {
            s.account.snapshot.id() == account_id && s.location.garage_entity() == Some(entity)
        }) {
            span.record("output.outcome", "stale");
            return;
        }
        let deliver = || -> Result<&'static str> {
            let (outcome, status) = match result {
                Ok(Reply::Report(Some(report))) => {
                    self.stream(client, entity, request_id, &report.details)?;
                    return Ok("streamed");
                }
                Ok(Reply::Report(None)) => ("missing", FAILURE),
                Ok(Reply::Acknowledged(accepted)) => (
                    if accepted {
                        "acknowledged"
                    } else {
                        "unchanged"
                    },
                    SUCCESS,
                ),
                Ok(Reply::Notifications(request, messages)) => {
                    let empty = messages.is_empty();
                    let mut sent = 0_usize;
                    for (arena, data) in messages {
                        sent +=
                            usize::from(self.notify_result(client, entity, request, arena, &data)?);
                    }
                    span.record("output.notifications.count", sent);
                    return Ok(if empty {
                        "empty"
                    } else if sent == 0 {
                        "unchanged"
                    } else {
                        "notified"
                    });
                }
                Err(error) => {
                    span.record("otel.status_code", "ERROR");
                    error!(%error, "Could not read battle history");
                    ("failed", FAILURE)
                }
            };
            if request_id != REQUEST_NO_RESPONSE {
                self.base
                    .entity(entity)?
                    .onCmdResponse(request_id, status, String::new())?;
            }
            Ok(outcome)
        };
        match deliver() {
            Ok(outcome) => {
                span.record("output.outcome", outcome);
            }
            Err(error) => {
                span.record("otel.status_code", "ERROR");
                span.record("output.outcome", "delivery_failed");
                error!(%error, "Could not deliver battle history");
            }
        }
    }

    pub(super) fn notify_returned_player(&mut self, account_id: i64, arena: u64, data: &[u8]) {
        let target = self.sessions.iter().find_map(|(&client, s)| {
            (s.account.snapshot.id() == account_id)
                .then_some((client, s.location.synchronized_entity()?))
        });
        if let Some((client, entity)) = target
            && let Err(error) = self.notify_result(client, entity, -1, arena, data)
        {
            error!(%error, "Could not send garage battle result notification");
        }
    }

    #[tracing::instrument(name = "player_sessions.notify_battle_result", skip_all, fields(
        ddd.bounded_context.name = "player_sessions", input.request_id = request,
        input.arena.id = arena, input.entity_id = entity.id().0, input.bytes = data.len(),
        output.delivery = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ), err)]
    fn notify_result(
        &mut self,
        client: ClientKey,
        entity: EntityKey<Account>,
        request: i64,
        arena: u64,
        data: &[u8],
    ) -> Result<bool> {
        let session = self
            .sessions
            .get_mut(&client)
            .context("Garage disconnected")?;
        if session.notified_results.contains(&arena) {
            Span::current().record("output.delivery", "duplicate");
            return Ok(false);
        }
        let details = pickle::from_bytes(data).context("Invalid stored battle summary")?;
        let now = std::time::UNIX_EPOCH.elapsed()?.as_secs_f64();
        self.base.entity(entity)?.onChatAction(ChatAction {
            requestID: request,
            action: PERSONAL_SYS_MESSAGE,
            actionResponse: 0,
            time: now,
            sentTime: now,
            channel: EntityId(0),
            originator: 0,
            originatorNickName: String::new(),
            group: 0,
            data: Pickle(wot_platform::pickle!({
                "messageID": (i64::try_from(arena)?), "user_id": (session.account.snapshot.id()),
                "type": BATTLE_RESULTS, "data": details
            })),
            flags: 0,
        })?;
        if session.notified_results.len() >= 50 {
            session.notified_results.pop_front();
        }
        session.notified_results.push_back(arena);
        Span::current().record("output.delivery", "sent");
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_history_accepts_only_the_personal_channel_and_no_arguments() {
        assert!(matches!(
            Request::notifications(i64::MAX, EntityId(0), 0, 0, b"", b""),
            Some(Request::Notifications(i64::MAX))
        ));
        for (channel, int, short, first, second) in [
            (1, 0, 0, "", ""),
            (0, 1, 0, "", ""),
            (0, 0, -1, "", ""),
            (0, 0, 0, "name", ""),
            (0, 0, 0, "", "message"),
        ] {
            assert!(
                Request::notifications(
                    1,
                    EntityId(channel),
                    int,
                    short,
                    first.as_bytes(),
                    second.as_bytes(),
                )
                .is_none()
            );
        }
    }
}
