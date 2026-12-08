//! Native Avatar chat channels and recipient-scoped history.

use super::{
    ArenaDelivery, AvatarUpdate, Battle, Participant, ParticipantId, avatar::MessengerArgs,
};
use crate::{
    application::{BattleChatCommand, BattleChatRequest},
    domain::chat::{ChannelUnavailable, ChatAudience, ChatMessage, ChatPresence, MessageRejection},
};
use anyhow::Result;
use flate2::{Compression, write::ZlibEncoder};
use std::{
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tracing::{Span, error, field::Empty};
use wot_platform::{
    client_formats::pickle::{self, Value},
    mercury::app::entity::Bytes,
};

const INIT_BATTLE_CHAT: i16 = 19;
const ON_BATTLE_MESSAGE: i16 = 23;
const INIT_UNIT_CHAT: i16 = 127;
const DEINIT_UNIT_CHAT: i16 = 128;
const ON_UNIT_MESSAGE: i16 = 130;
const SQUAD: i32 = 1;

const IN_COOLDOWN: i32 = 3;
const NOT_ALLOWED: i32 = 7;
const WRONG_ARGS: i32 = 8;

impl ChatMessage {
    fn native_timestamp(&self) -> f64 {
        self.sent_at
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
    }

    fn broadcast_args(&self) -> (i16, MessengerArgs) {
        let mut args = MessengerArgs {
            floatArg1: self.native_timestamp(),
            strArg1: Bytes(self.text.as_bytes().to_vec()),
            ..Default::default()
        };
        let action = match self.audience {
            ChatAudience::TacticalUnit(..) => {
                args.int64Arg1 = self.sender_account;
                args.strArg2 = Bytes(self.sender_name.as_bytes().to_vec());
                ON_UNIT_MESSAGE
            }
            _ => {
                args.int32Arg1 = i32::from(self.audience == ChatAudience::Global);
                args.int64Arg1 = i64::from(self.sender_vehicle);
                ON_BATTLE_MESSAGE
            }
        };
        (action, args)
    }

    fn history_entry(&self) -> Value {
        let (channel_or_account, sender) = match self.audience {
            ChatAudience::TacticalUnit(..) => (
                Value::I64(self.sender_account),
                Value::Bytes(self.sender_name.as_bytes().to_vec()),
            ),
            _ => (
                Value::Bool(self.audience == ChatAudience::Global),
                Value::I64(i64::from(self.sender_vehicle)),
            ),
        };
        Value::Tuple(vec![
            Value::F64(self.native_timestamp()),
            channel_or_account,
            sender,
            Value::Bytes(self.text.as_bytes().to_vec()),
        ])
    }
}

fn history_args<'a>(
    history: impl Iterator<Item = &'a ChatMessage>,
    unit_type: i32,
) -> Result<MessengerArgs> {
    let entries = history.map(ChatMessage::history_entry).collect();
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    pickle::to_writer(&mut encoder, &Value::List(entries))?;
    Ok(MessengerArgs {
        int32Arg1: unit_type,
        strArg1: Bytes(encoder.finish()?),
        ..Default::default()
    })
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
            delivery.send_avatar(
                peer,
                AvatarUpdate::Messenger {
                    action: INIT_UNIT_CHAT,
                    request: 0,
                    args: history_args(self.chat.unit_history(), SQUAD)?,
                },
            )?;
        }
        Ok(())
    }

    fn initialize_arena_chat(
        &self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
    ) -> Result<()> {
        delivery.send_avatar(
            peer,
            AvatarUpdate::Messenger {
                action: INIT_BATTLE_CHAT,
                request: 0,
                args: history_args(self.chat.arena_history(), 0)?,
            },
        )?;
        Ok(())
    }

    pub(super) fn leave_unit_chat(&self, delivery: &mut impl ArenaDelivery, peer: ParticipantId) {
        if self.tactical_unit.is_some()
            && let Err(error) = delivery.send_avatar(
                peer,
                AvatarUpdate::Messenger {
                    action: DEINIT_UNIT_CHAT,
                    request: 0,
                    args: MessengerArgs::default(),
                },
            )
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
        let (action, args) = message.broadcast_args();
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
            let message = AvatarUpdate::Messenger {
                action,
                request: 0,
                args: args.clone(),
            };
            match delivery.send_avatar(peer, message) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn native_broadcast_and_history_preserve_channel_and_sender_fields() {
        use std::{num::NonZeroU8, time::Duration};

        for (audience, action, selector, sender, name, history_sender) in [
            (
                ChatAudience::Team(1),
                ON_BATTLE_MESSAGE,
                0,
                29i64,
                "",
                Value::I64(29),
            ),
            (
                ChatAudience::Global,
                ON_BATTLE_MESSAGE,
                1,
                29,
                "",
                Value::I64(29),
            ),
            (
                ChatAudience::TacticalUnit(1, NonZeroU8::MIN),
                ON_UNIT_MESSAGE,
                0,
                73,
                "Mélanie",
                Value::Bytes("Mélanie".as_bytes().to_vec()),
            ),
        ] {
            let message = ChatMessage {
                audience,
                sent_at: UNIX_EPOCH + Duration::from_millis(5125),
                sender_vehicle: 29,
                sender_account: 73,
                sender_name: "Mélanie".into(),
                text: "bonjour".into(),
            };
            let (actual_action, args) = message.broadcast_args();
            assert_eq!(actual_action, action);
            assert_eq!(args.int32Arg1, selector);
            assert_eq!(args.int64Arg1, sender);
            assert_eq!(args.floatArg1, 5.125);
            assert_eq!(args.strArg1.0, b"bonjour");
            assert_eq!(args.strArg2.0, name.as_bytes());

            let unit = action == ON_UNIT_MESSAGE;
            let unit_type = if unit { SQUAD } else { 0 };
            let history = history_args(std::iter::once(&message), unit_type).unwrap();
            assert_eq!(history.int32Arg1, unit_type);
            let mut pickle = Vec::new();
            flate2::read::ZlibDecoder::new(history.strArg1.0.as_slice())
                .read_to_end(&mut pickle)
                .unwrap();
            let channel_or_account = if unit {
                Value::I64(73)
            } else {
                Value::Bool(selector == 1)
            };
            assert_eq!(
                pickle::from_bytes(pickle).unwrap(),
                Value::List(vec![Value::Tuple(vec![
                    Value::F64(5.125),
                    channel_or_account,
                    history_sender,
                    Value::Bytes(b"bonjour".to_vec())
                ])])
            );
        }
    }
}
