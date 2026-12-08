//! Connects arena participants and delivery to the battle chat rules and native codec.

use super::{
    ArenaDelivery, AvatarUpdate, Battle, Participant, ParticipantId, avatar::MessengerArgs,
};
use crate::chat::{
    application::{BattleChatCommand, BattleChatRequest},
    domain::{ChannelUnavailable, ChatAudience, ChatMessage, ChatPresence, MessageRejection},
    infrastructure::ChatNotification,
};
use anyhow::Result;
use std::{
    sync::Arc,
    time::{Instant, SystemTime},
};
use tracing::{Span, error, field::Empty};

const IN_COOLDOWN: i32 = 3;
const NOT_ALLOWED: i32 = 7;
const WRONG_ARGS: i32 = 8;

impl From<ChatNotification> for AvatarUpdate {
    fn from(notification: ChatNotification) -> Self {
        Self::Messenger {
            action: notification.action,
            request: 0,
            args: notification.args,
        }
    }
}

pub(super) fn response(
    delivery: &mut impl ArenaDelivery,
    sender: ParticipantId,
    request: u16,
    rejection: Option<i32>,
) -> Result<()> {
    delivery.send_avatar(
        sender,
        AvatarUpdate::Messenger {
            action: i16::from(rejection.is_some()),
            request,
            args: MessengerArgs {
                int32Arg1: rejection.unwrap_or_default(),
                ..Default::default()
            },
        },
    )?;
    Ok(())
}

impl Participant {
    pub(super) fn initialize_chat(
        &self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
    ) -> Result<()> {
        self.initialize_arena_chat(delivery, peer)?;
        if self.tactical_unit.is_some() {
            delivery.send_avatar(peer, ChatNotification::unit_history(&self.chat)?.into())?;
        }
        Ok(())
    }

    fn initialize_arena_chat(
        &self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
    ) -> Result<()> {
        delivery.send_avatar(peer, ChatNotification::arena_history(&self.chat)?.into())?;
        Ok(())
    }

    pub(super) fn leave_unit_chat(&self, delivery: &mut impl ArenaDelivery, peer: ParticipantId) {
        if self.tactical_unit.is_some()
            && let Err(error) = delivery.send_avatar(peer, ChatNotification::close_unit().into())
        {
            Span::current().record("otel.status_code", "ERROR");
            error!(%error, "Could not close the battle tactical unit channel");
            delivery.disconnect(peer);
        }
    }
}

fn rejected(
    delivery: &mut impl ArenaDelivery,
    sender: ParticipantId,
    request: u16,
    code: i32,
    reason: &'static str,
) -> Result<()> {
    Span::current().record("output.outcome", reason);
    response(delivery, sender, request, Some(code))
}

impl Battle {
    #[tracing::instrument(name = "battles.messenger", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = battle_id, input.participant.id = sender.0,
        input.action = message.action, input.request_id = message.request, input.chat.channel = Empty, input.text.bytes = Empty,
        output.recipients.count = Empty, output.outcome = Empty, otel.status_code = Empty
    ), err)]
    pub(super) fn messenger(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        battle_id: u32,
        sender: ParticipantId,
        message: BattleChatRequest,
    ) -> Result<()> {
        let span = Span::current();
        let BattleChatRequest {
            action,
            request,
            command,
        } = message;
        let player = self
            .players
            .get_mut(&sender)
            .filter(|p| p.entered && !p.departed);
        let now = Instant::now();
        match (command, player) {
            (BattleChatCommand::PayloadTooLarge, _) => {
                rejected(delivery, sender, request, WRONG_ARGS, "payload_too_large")
            }
            (_, None) => {
                span.record("output.outcome", "entity_unavailable");
                Ok(())
            }
            (BattleChatCommand::Reinitialize, Some(player)) => {
                if !player.chat.reinitialize(now) {
                    return rejected(delivery, sender, request, IN_COOLDOWN, "rate_limited");
                }
                player.initialize_arena_chat(delivery, sender)?;
                let team = player.team;
                if self.round.phase == super::RoundPhase::Countdown {
                    self.send_prebattle_markers(delivery, battle_id, sender, team, false)?;
                }
                span.record("output.outcome", "initialized");
                Ok(())
            }
            (BattleChatCommand::Broadcast { channel, text }, Some(player)) => {
                span.record("input.text.bytes", text.len());
                span.record("input.chat.channel", channel.name());
                match ChatAudience::for_sender(
                    channel,
                    player.team,
                    player.tactical_unit,
                    self.parameters.global_chat_enabled,
                ) {
                    Ok(audience) => {
                        self.broadcast_chat(delivery, sender, request, audience, text, now)
                    }
                    Err(reason) => {
                        let outcome = match reason {
                            ChannelUnavailable::GlobalChatDisabled => "global_chat_disabled",
                            ChannelUnavailable::NoTacticalUnit => "no_tactical_unit",
                        };
                        rejected(delivery, sender, request, NOT_ALLOWED, outcome)
                    }
                }
            }
            (BattleChatCommand::InvalidChannel { text_bytes }, Some(_)) => {
                span.record("input.text.bytes", text_bytes);
                rejected(delivery, sender, request, WRONG_ARGS, "invalid_channel")
            }
            (BattleChatCommand::TacticalPing(input), Some(_)) => {
                self.battle_ping(delivery, battle_id, sender, action, request, input)
            }
        }
    }

    fn broadcast_chat(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        sender: ParticipantId,
        request: u16,
        audience: ChatAudience,
        text: Vec<u8>,
        now: Instant,
    ) -> Result<()> {
        let span = Span::current();
        let Some(player) = self.players.get_mut(&sender) else {
            return Ok(());
        };
        let text = match player
            .chat
            .accept_text(audience, self.round.phase, text, now)
        {
            Ok(text) => text,
            Err(reason) => {
                let (code, outcome) = match reason {
                    MessageRejection::ArenaWaiting => (2, "arena_waiting"),
                    MessageRejection::InvalidMessage => (WRONG_ARGS, "invalid_message"),
                    MessageRejection::RateLimited => (IN_COOLDOWN, "rate_limited"),
                };
                return rejected(delivery, sender, request, code, outcome);
            }
        };
        let message = Arc::new(ChatMessage {
            audience,
            sent_at: SystemTime::now(),
            sender_account: player.account_id,
            sender_vehicle: player.vehicle.entity_id,
            sender_name: player.name.clone(),
            text,
        });
        let notification = ChatNotification::broadcast(&message);
        let mut queued = 0;
        let mut failed = false;
        for (&peer, player) in &mut self.players {
            let presence = if player.departed || player.entry.is_none() {
                ChatPresence::Absent
            } else if player.entered {
                ChatPresence::Entered
            } else {
                ChatPresence::Loading
            };
            let deliver_now = player.chat.receive_broadcast(
                &message,
                player.team,
                player.tactical_unit,
                presence,
            );
            if !deliver_now {
                continue;
            }
            match delivery.send_avatar(peer, notification.clone().into()) {
                Ok(()) => queued += 1,
                Err(error) => {
                    failed = true;
                    error!(%error, participant = peer.0, "Could not queue battle chat delivery");
                }
            }
        }
        span.record("output.recipients.count", queued);
        if failed {
            span.record("otel.status_code", "ERROR");
            span.record("output.outcome", "delivery_failed");
        } else {
            span.record("output.outcome", "broadcast");
        }
        response(delivery, sender, request, None)
    }
}
