use super::*;
use crate::infrastructure::schema::{ChatActionData, MessengerArgs};
mod presence;
pub(super) use presence::PresenceRoster;
use presence::refresh_presence;
use tokio::sync::oneshot;
use wot_platform::mercury::app::entity::{Bytes, EntityId};
use wot_social::contract::{
    ContactChange, ContactEdit, Conversation, EditedContact, PrivateChatEligibility,
};

pub(super) struct PendingOperation {
    entity: EntityKey<Account>,
    changes_contacts: bool,
}

mod command {
    pub const ADD_FRIEND: u8 = 3;
    pub const ADD_IGNORED: u8 = 4;
    pub const REMOVE_FRIEND: u8 = 5;
    pub const REMOVE_IGNORED: u8 = 6;
    pub const CREATE_PRIVATE: u8 = 7;
    pub const ROSTER: u8 = 9;
    pub const FRIEND_STATUS: u8 = 10;
    pub const SYSTEM_CHANNELS: u8 = 31;
    pub const MEMBERS: u8 = 36;
    pub const ENTER: u8 = 37;
    pub const LEAVE: u8 = 38;
    pub const BROADCAST: u8 = 39;
}

pub(super) enum Request {
    Search {
        request: u16,
        online: bool,
        limit: usize,
        prefix: String,
    },
    Roster {
        request: i64,
    },
    Change {
        request: i64,
        action: u8,
        peer: i64,
        change: ContactChange,
    },
    Private {
        request: i64,
        peer: i64,
        peer_entity: EntityKey<Account>,
        command: PrivateCommand,
    },
}
pub(super) enum PrivateCommand {
    Open,
    Enter { channel: u32 },
    Send { channel: u32, text: String },
}

impl PrivateCommand {
    fn response(&self) -> (u8, u32) {
        match self {
            Self::Open => (18, 0),
            Self::Enter { channel } => (7, *channel),
            Self::Send { channel, .. } => (1, *channel),
        }
    }

    fn blocked_code(&self) -> u8 {
        match self {
            Self::Open => 25,
            Self::Enter { .. } => 9,
            Self::Send { .. } => 19,
        }
    }
}

pub(super) enum Reply {
    Players(Vec<Player>),
    Contacts(Vec<Contact>),
    Edited(ContactEdit, oneshot::Receiver<Vec<Contact>>),
    Eligibility(PrivateChatEligibility),
}

fn action(request: i64, action: u8, channel: u32, data: Value) -> ChatActionData {
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    ChatActionData {
        requestID: request,
        action,
        actionResponse: 0,
        time,
        sentTime: time,
        channel: EntityId(channel),
        originator: -1,
        originatorNickName: String::new(),
        group: 0,
        data: Pickle(data),
        flags: 0,
    }
}

impl Gateway {
    #[tracing::instrument(name = "player_sessions.social.send_chat", skip_all, fields(ddd.bounded_context.name = "player_sessions", input.request_id = data.requestID, input.action = data.action, output.response = data.actionResponse), err)]
    fn send_chat(&mut self, entity: EntityKey<Account>, data: ChatActionData) -> Result<()> {
        self.base.entity(entity)?.onChatAction(data)?;
        Ok(())
    }

    #[tracing::instrument(name = "player_sessions.social.social_error", skip_all, fields(ddd.bounded_context.name = "player_sessions", input.request = request, input.event = event, input.channel = channel, input.response = response), err)]
    fn social_error(
        &mut self,
        entity: EntityKey<Account>,
        request: i64,
        event: u8,
        channel: u32,
        response: u8,
    ) -> Result<()> {
        let mut data = action(request, event, channel, Value::None);
        data.actionResponse = response;
        self.send_chat(entity, data)
    }

    fn online_player(&self, id: i64) -> Option<(EntityKey<Account>, Player)> {
        self.sessions.values().find_map(|s| {
            (s.account.snapshot.id() == id).then_some(s).and_then(|s| {
                s.location.garage_entity().map(|entity| {
                    (
                        entity,
                        Player {
                            id,
                            name: s.account.snapshot.display_name().to_owned(),
                        },
                    )
                })
            })
        })
    }

    fn private_chat_entity(&self, account_id: i64) -> Option<EntityKey<Account>> {
        self.sessions
            .values()
            .find(|session| {
                session.account.snapshot.id() == account_id
                    && session.social_ready
                    && !session
                        .social_pending
                        .as_ref()
                        .is_some_and(|pending| pending.changes_contacts)
            })
            .and_then(|session| session.location.garage_entity())
    }

    #[tracing::instrument(name = "player_sessions.social.social_command", skip_all, fields(ddd.bounded_context.name = "player_sessions", input.client.address = %client, input.request_id = tracing::field::Empty, input.action = tracing::field::Empty, input.channel = tracing::field::Empty, input.text.bytes = tracing::field::Empty, input.prefix.bytes = tracing::field::Empty, output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty), err)]
    pub(super) fn social_command(
        &mut self,
        client: ClientKey,
        entity: EntityKey<Account>,
        command: AccountBase,
    ) -> Result<()> {
        let Some(session) = self.sessions.get_mut(&client) else {
            return Ok(());
        };
        let span = tracing::Span::current();
        if !session.social_budget.admit(Instant::now()) {
            span.record("output.outcome", "rate_limited");
            return Ok(());
        }
        match command {
            AccountBase::MessengerOnActionByClientChat2 {
                action: command,
                request,
                args,
            } => {
                span.record("input.request_id", request);
                span.record("input.action", command);
                if command == training::CHAT_BROADCAST {
                    span.record("input.text.bytes", args.strArg1.0.len());
                    return self.broadcast_training_chat(client, entity, request, args.strArg1.0);
                }
                span.record("input.prefix.bytes", args.strArg1.0.len());
                if command != 2 {
                    span.record("output.outcome", "unimplemented");
                    span.record("otel.status_code", "ERROR");
                    error!(
                        request_id = request,
                        action = command,
                        "Chat action is not implemented"
                    );
                    return self.search_error(entity, request, 7);
                }
                let Ok(prefix) = String::from_utf8(args.strArg1.0) else {
                    span.record("output.outcome", "invalid_search_prefix");
                    return self.search_error(entity, request, 8);
                };
                self.social_job(
                    client,
                    entity,
                    Request::Search {
                        request,
                        online: args.int64Arg1 != 0,
                        limit: usize::try_from(args.int32Arg1).unwrap_or(0).min(50),
                        prefix,
                    },
                )?;
            }
            AccountBase::ChatCommandFromClient {
                request_id,
                action: command,
                channel,
                int_arg,
                short_arg: _,
                str_arg,
                str_arg2,
            } => {
                span.record("input.request_id", request_id);
                span.record("input.action", command);
                span.record("input.channel", channel.0);
                span.record("input.text.bytes", str_arg.len());
                let Some(session) = self.sessions.get(&client) else {
                    return Ok(());
                };
                let owner = session.account.snapshot.id();
                if str_arg.len() > 2048 || str_arg2.len() > 128 {
                    return self.social_error(
                        entity,
                        request_id,
                        event_for(command),
                        channel.0,
                        34,
                    );
                }
                match command {
                    command::ROSTER => self.social_job(
                        client,
                        entity,
                        Request::Roster {
                            request: request_id,
                        },
                    )?,
                    command::ADD_FRIEND
                    | command::ADD_IGNORED
                    | command::REMOVE_FRIEND
                    | command::REMOVE_IGNORED => {
                        let (event, change) = match command {
                            command::ADD_FRIEND => (15, ContactChange::Friend),
                            command::ADD_IGNORED => (14, ContactChange::Ignore),
                            command::REMOVE_FRIEND => (17, ContactChange::RemoveFriend),
                            _ => (16, ContactChange::RemoveIgnored),
                        };
                        self.social_job(
                            client,
                            entity,
                            Request::Change {
                                request: request_id,
                                action: event,
                                peer: int_arg,
                                change,
                            },
                        )?;
                    }
                    command::FRIEND_STATUS => self.send_presence(client, entity, int_arg)?,
                    command::CREATE_PRIVATE => {
                        if owner == int_arg {
                            return self.social_error(entity, request_id, 18, 0, 14);
                        }
                        self.check_private_chat(
                            client,
                            entity,
                            request_id,
                            int_arg,
                            PrivateCommand::Open,
                        )?;
                    }
                    command::MEMBERS => {
                        let Some(room) = self.conversations.joined(channel.0, owner).cloned()
                        else {
                            return self.social_error(entity, request_id, 3, channel.0, 9);
                        };
                        let members = room.participants.iter().filter_map(|id| self.online_player(*id)).map(|(_, p)| wot_platform::pickle!({"id": (p.id), "nickName": (p.name.as_str()), "status": 0})).collect();
                        self.send_chat(
                            entity,
                            action(request_id, 3, channel.0, Value::List(members)),
                        )?;
                    }
                    command::ENTER => {
                        if self.conversations.joined(channel.0, owner).is_some() {
                            return Ok(());
                        }
                        let Some(peer) = self.conversations.peer(channel.0, owner) else {
                            return self.social_error(entity, request_id, 7, channel.0, 9);
                        };
                        self.check_private_chat(
                            client,
                            entity,
                            request_id,
                            peer,
                            PrivateCommand::Enter { channel: channel.0 },
                        )?;
                    }
                    command::LEAVE => {
                        if self.conversations.close(channel.0, owner).is_some() {
                            self.send_chat(entity, action(request_id, 8, channel.0, Value::None))?;
                        }
                    }
                    command::BROADCAST => {
                        let Some(room) = self.conversations.joined(channel.0, owner).cloned()
                        else {
                            return self.social_error(entity, request_id, 1, channel.0, 9);
                        };
                        let Some(session) = self.sessions.get_mut(&client) else {
                            return Ok(());
                        };
                        if Instant::now() < session.message_next {
                            return self.social_error(entity, request_id, 1, channel.0, 26);
                        }
                        session.message_next = Instant::now() + Duration::from_millis(500);
                        if str_arg.trim().is_empty()
                            || str_arg.chars().any(|c| c.is_control() && c != '\n')
                        {
                            return self.social_error(entity, request_id, 1, channel.0, 34);
                        }
                        let Some(peer) = room.participants.iter().copied().find(|id| *id != owner)
                        else {
                            return self.social_error(entity, request_id, 1, channel.0, 9);
                        };
                        self.check_private_chat(
                            client,
                            entity,
                            request_id,
                            peer,
                            PrivateCommand::Send {
                                channel: channel.0,
                                text: str_arg,
                            },
                        )?;
                    }
                    0 | 22 | 23 => {}
                    command::SYSTEM_CHANNELS => {
                        self.send_chat(entity, action(-1, 6, 0, Value::List(Vec::new())))?
                    }
                    _ => {
                        span.record("output.outcome", "unimplemented");
                        span.record("otel.status_code", "ERROR");
                        error!(
                            request_id,
                            action = command,
                            "Chat action is not implemented"
                        );
                        self.social_error(entity, request_id, event_for(command), channel.0, 32)?
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn check_private_chat(
        &mut self,
        client: ClientKey,
        entity: EntityKey<Account>,
        request: i64,
        peer: i64,
        command: PrivateCommand,
    ) -> Result<()> {
        let peer_entity = self.private_chat_entity(peer);
        let Some(peer_entity) = peer_entity.filter(|_| {
            self.sessions
                .get(&client)
                .is_some_and(|session| session.social_ready)
        }) else {
            let (action, channel) = command.response();
            return self.social_error(entity, request, action, channel, command.blocked_code());
        };
        self.social_job(
            client,
            entity,
            Request::Private {
                request,
                peer,
                peer_entity,
                command,
            },
        )
    }

    fn complete_private_chat(
        &mut self,
        entity: EntityKey<Account>,
        owner: i64,
        peer: i64,
        request: i64,
        command: PrivateCommand,
    ) -> Result<()> {
        match command {
            PrivateCommand::Open => {
                let already_open = self
                    .conversations
                    .between(owner, peer)
                    .is_some_and(|room| room.is_subscribed(owner));
                let Some(room) = self.conversations.open(owner, peer) else {
                    return self.social_error(entity, request, 18, 0, 14);
                };
                if already_open {
                    self.send_chat(entity, action(-1, 4, room.id, Value::None))?;
                }
                self.announce_room(&room, owner, owner, request)
            }
            PrivateCommand::Enter { channel } => {
                if self.conversations.joined(channel, owner).is_some() {
                    return Ok(());
                }
                let Some(room) = self.conversations.subscribe(channel, owner) else {
                    return self.social_error(entity, request, 7, channel, 9);
                };
                self.announce_room(&room, owner, owner, request)
            }
            PrivateCommand::Send { channel, text } => {
                let Some(room) = self
                    .conversations
                    .joined(channel, owner)
                    .filter(|room| room.participants.contains(&peer))
                    .cloned()
                else {
                    return self.social_error(entity, request, 1, channel, 9);
                };
                let Some((_, player)) = self.online_player(owner) else {
                    return Ok(());
                };
                let mut message = action(request, 1, channel, Value::Bytes(text.into_bytes()));
                message.originator = owner;
                message.originatorNickName = player.name;
                for recipient in room.participants {
                    if let Err(error) =
                        self.deliver_private_message(&room, recipient, owner, &message)
                    {
                        tracing::Span::current().record("otel.status_code", "ERROR");
                        tracing::error!(%error, "Private message delivery failed");
                    }
                }
                Ok(())
            }
        }
    }

    fn search_error(&mut self, entity: EntityKey<Account>, request: u16, code: i32) -> Result<()> {
        self.base.entity(entity)?.messenger_onActionByServer_chat2(
            1,
            request,
            MessengerArgs {
                int32Arg1: code,
                ..Default::default()
            },
        )?;
        Ok(())
    }

    #[tracing::instrument(name = "player_sessions.social.social_job", skip_all, fields(ddd.bounded_context.name = "player_sessions", input.client.address = %client, output.outcome = tracing::field::Empty), err)]
    fn social_job(
        &mut self,
        client: ClientKey,
        entity: EntityKey<Account>,
        request: Request,
    ) -> Result<()> {
        let Some(session) = self.sessions.get_mut(&client) else {
            return Ok(());
        };
        let permit = self.workers.clone().try_acquire_owned();
        let use_cooldown = !matches!(&request, Request::Private { .. });
        if session.social_pending.is_some()
            || (use_cooldown && Instant::now() < session.social_next)
            || permit.is_err()
        {
            tracing::Span::current().record("output.outcome", "busy");
            return match request {
                Request::Private {
                    request, command, ..
                } => {
                    let (action, channel) = command.response();
                    self.social_error(entity, request, action, channel, 26)
                }
                Request::Search { request, .. } => self.search_error(entity, request, 6),
                Request::Roster { request } => self.social_error(entity, request, 13, 0, 26),
                Request::Change {
                    request, action, ..
                } => self.social_error(entity, request, action, 0, 26),
            };
        }
        tracing::Span::current().record("output.outcome", "started");
        session.social_pending = Some(PendingOperation {
            entity,
            changes_contacts: matches!(&request, Request::Change { .. }),
        });
        if use_cooldown {
            session.social_next = Instant::now() + Duration::from_millis(100);
        }
        let owner = session.account.snapshot.id();
        let online_ids: Vec<_> = if matches!(&request, Request::Search { online: true, .. }) {
            self.sessions
                .values()
                .filter(|s| s.location.garage_entity().is_some())
                .map(|s| s.account.snapshot.id())
                .collect()
        } else {
            Vec::new()
        };
        let social = self.social.clone();
        let sender = self.sender.clone();
        self.runtime
            .spawn(tracing::Instrument::in_current_span(async move {
                let _permit = permit;
                let mut refresh = None;
                let result = tokio::time::timeout(Duration::from_secs(10), async {
                    match &request {
                        Request::Private { peer, .. } => social
                            .private_chat_eligibility(owner, *peer)
                            .await
                            .map(Reply::Eligibility),
                        Request::Search { prefix, online, .. } => social
                            .search(prefix, online.then_some(online_ids.as_slice()))
                            .await
                            .map(Reply::Players),
                        Request::Roster { .. } => social.roster(owner).await.map(Reply::Contacts),
                        Request::Change { peer, change, .. } => {
                            let edit = social.change(owner, *peer, *change).await?;
                            let (sender, receiver) = oneshot::channel();
                            if !matches!(edit, ContactEdit::Rejected(_)) {
                                refresh = Some(sender);
                            }
                            Ok(Reply::Edited(edit, receiver))
                        }
                    }
                })
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Social operation timed out")));
                if sender
                    .try_send(super::TracedCompletion::new(Completion::Social {
                        client,
                        entity,
                        request,
                        result,
                    }))
                    .is_err()
                {
                    tracing::Span::current().record("output.outcome", "completion_unavailable");
                    tracing::error!("Social completion queue unavailable");
                    return;
                }
                if let Some(refresh) = refresh {
                    refresh_presence(&social, owner, refresh).await;
                }
            }));
        Ok(())
    }

    #[tracing::instrument(name = "player_sessions.social.social_complete", skip_all, fields(ddd.bounded_context.name = "player_sessions", input.client.address = %client, output.success = result.is_ok(), output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty), err)]
    pub(super) fn social_complete(
        &mut self,
        client: ClientKey,
        entity: EntityKey<Account>,
        request: Request,
        result: Result<Reply>,
    ) -> Result<()> {
        if let Err(error) = &result {
            let span = tracing::Span::current();
            span.record("otel.status_code", "ERROR")
                .record("output.outcome", "unavailable");
            tracing::error!(%error, "Social operation failed");
        }
        let Some(session) = self.sessions.get_mut(&client).filter(|session| {
            session
                .social_pending
                .as_ref()
                .is_some_and(|pending| pending.entity == entity)
        }) else {
            tracing::Span::current().record("output.outcome", "stale");
            return Ok(());
        };
        session.social_pending = None;
        if session.location.garage_entity() != Some(entity) {
            tracing::Span::current().record("output.outcome", "stale");
            return Ok(());
        }
        let owner = session.account.snapshot.id();
        match (request, result) {
            (
                Request::Private {
                    request,
                    peer,
                    peer_entity,
                    command,
                },
                Ok(Reply::Eligibility(eligibility)),
            ) => {
                let (action, channel) = command.response();
                let rejection = match eligibility {
                    PrivateChatEligibility::Blocked => Some("blocked"),
                    PrivateChatEligibility::Allowed
                        if self.private_chat_entity(peer) != Some(peer_entity) =>
                    {
                        Some("stale")
                    }
                    PrivateChatEligibility::Allowed => None,
                };
                if let Some(reason) = rejection {
                    tracing::Span::current().record("output.outcome", reason);
                    return self.social_error(
                        entity,
                        request,
                        action,
                        channel,
                        command.blocked_code(),
                    );
                }
                tracing::Span::current().record("output.outcome", "allowed");
                self.complete_private_chat(entity, owner, peer, request, command)?;
            }
            (
                Request::Search {
                    request,
                    online,
                    limit,
                    ..
                },
                Ok(Reply::Players(players)),
            ) => {
                let data = Value::List(
                    players
                        .into_iter()
                        .filter(|p| !online || self.online_player(p.id).is_some())
                        .take(limit)
                        .map(|p| wot_platform::pickle!(((p.name.as_str()), (p.id), "")))
                        .collect(),
                );
                self.base.entity(entity)?.messenger_onActionByServer_chat2(
                    0,
                    request,
                    MessengerArgs {
                        strArg1: Bytes(pickle::to_bytes(&data)),
                        ..Default::default()
                    },
                )?;
            }
            (Request::Roster { request }, Ok(Reply::Contacts(contacts))) => {
                let data = roster_data(&contacts);
                session.social_ready = true;
                session.contacts.replace(&contacts);
                self.send_chat(entity, action(request, 13, 0, data))?;
                self.send_presence(client, entity, -1)?;
            }
            (
                Request::Change {
                    request,
                    action: event,
                    ..
                },
                Ok(Reply::Edited(edit, refresh)),
            ) => {
                tracing::Span::current().record("output.outcome", edit.outcome());
                let (data, peer, friend) = match edit {
                    ContactEdit::Changed(edited) | ContactEdit::Unchanged(edited) => match edited {
                        EditedContact::Listed { player, ignored } => {
                            (contact_data(&player, ignored), player.id, !ignored)
                        }
                        EditedContact::Removal {
                            peer,
                            still_listed_as_friend,
                        } => (Value::I64(peer), peer, still_listed_as_friend),
                    },
                    ContactEdit::Rejected(_) => {
                        return self.social_error(entity, request, event, 0, 9);
                    }
                };
                session.social_ready = true;
                session.contacts.apply_edit(peer, friend, refresh);
                self.send_chat(entity, action(request, event, 0, data))?;
                self.send_presence(client, entity, peer)?;
            }
            (request, _) => match request {
                Request::Private {
                    request, command, ..
                } => {
                    let (action, channel) = command.response();
                    self.social_error(entity, request, action, channel, 26)?
                }

                Request::Search { request, .. } => self.search_error(entity, request, 8)?,
                Request::Roster { request } => self.social_error(entity, request, 13, 0, 1)?,
                Request::Change {
                    request, action, ..
                } => self.social_error(entity, request, action, 0, 9)?,
            },
        }
        Ok(())
    }

    fn send_presence(
        &mut self,
        client: ClientKey,
        entity: EntityKey<Account>,
        peer: i64,
    ) -> Result<()> {
        let Some(session) = self.sessions.get_mut(&client) else {
            return Ok(());
        };
        let friends = session.contacts.friends();
        let peers: Vec<_> = if peer == -1 {
            friends.iter().copied().collect()
        } else {
            friends.get(&peer).copied().into_iter().collect()
        };
        for peer in peers {
            self.send_chat(
                entity,
                action(
                    -1,
                    19,
                    0,
                    wot_platform::pickle!({(peer): (self.online_player(peer).is_some())}),
                ),
            )?;
        }
        Ok(())
    }

    pub(super) fn notify_presence(&mut self, id: i64, online: bool) {
        let targets: Vec<_> = self
            .sessions
            .values_mut()
            .filter_map(|s| {
                let entity = s.location.garage_entity()?;
                s.contacts.friends().contains(&id).then_some(entity)
            })
            .collect();
        for target in targets {
            let _ = self.send_chat(
                target,
                action(-1, 19, 0, wot_platform::pickle!({(id): online})),
            );
        }
    }

    fn deliver_private_message(
        &mut self,
        room: &Conversation,
        recipient: i64,
        sender: i64,
        message: &ChatActionData,
    ) -> Result<()> {
        let Some((target, _)) = self.online_player(recipient) else {
            return Ok(());
        };
        if !room.is_subscribed(recipient) {
            self.announce_room(room, recipient, sender, -1)?;
            self.conversations.subscribe(room.id, recipient);
        }
        self.send_chat(target, message.clone())
    }

    fn announce_room(
        &mut self,
        room: &Conversation,
        recipient: i64,
        opener: i64,
        request: i64,
    ) -> Result<()> {
        let Some((target, _)) = self.online_player(recipient) else {
            return Ok(());
        };
        let other = room
            .participants
            .iter()
            .find(|peer| **peer != recipient)
            .and_then(|peer| self.online_player(*peer));
        let Some((_, other)) = other else {
            return Ok(());
        };
        let owner_name = self
            .online_player(opener)
            .map(|(_, p)| p.name)
            .unwrap_or_default();
        let data = wot_platform::pickle!([{"id": (room.id), "channelName": (other.name.as_str()), "owner": opener, "ownerName": (owner_name.as_str()), "flags": 8, "notifyFlags": 0}]);
        self.send_chat(target, action(-1, 6, 0, data))?;
        self.send_chat(target, action(request, 7, room.id, Value::None))?;
        Ok(())
    }

    fn destroy_room(&mut self, room: &Conversation) {
        for id in room.participants {
            if room.is_subscribed(id)
                && let Some((target, _)) = self.online_player(id)
            {
                let _ = self.send_chat(target, action(-1, 4, room.id, Value::None));
            }
        }
    }

    pub(super) fn social_disconnect(&mut self, client: ClientKey) {
        if let Some(session) = self.sessions.get(&client) {
            let id = session.account.snapshot.id();
            self.notify_presence(id, false);
            for room in self.conversations.disconnect(id) {
                self.destroy_room(&room);
            }
        }
    }
}

fn roster_data(contacts: &[Contact]) -> Value {
    Value::List(
        contacts
            .iter()
            .map(|c| contact_data(&c.player, c.ignored))
            .collect(),
    )
}
fn contact_data(player: &Player, ignored: bool) -> Value {
    wot_platform::pickle!((
        (player.id),
        (player.name.as_str()),
        (if ignored { 2 } else { 1 })
    ))
}

fn event_for(command: u8) -> u8 {
    match command {
        command::ADD_FRIEND => 15,
        command::ADD_IGNORED => 14,
        command::REMOVE_FRIEND => 17,
        command::REMOVE_IGNORED => 16,
        command::CREATE_PRIVATE => 18,
        command::ROSTER => 13,
        command::FRIEND_STATUS => 19,
        command::MEMBERS => 3,
        command::ENTER => 7,
        command::LEAVE => 8,
        command::BROADCAST => 1,
        _ => 20,
    }
}
