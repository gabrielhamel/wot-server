//! Native Avatar chat channels and recipient-scoped history.

use super::{
    ArenaDelivery, AvatarUpdate, Battle, Participant, ParticipantId, avatar::MessengerArgs,
};
use anyhow::Result;
use flate2::{Compression, write::ZlibEncoder};
use std::{
    collections::VecDeque,
    num::NonZeroU8,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tracing::{Span, error, field::Empty};
use wot_platform::{
    client_formats::pickle::{self, Value},
    mercury::app::entity::Bytes,
};

const INIT_BATTLE_CHAT: i16 = 19;
const REINIT_BATTLE_CHAT: i16 = 20;
const BROADCAST_BATTLE_MESSAGE: i16 = 22;
const ON_BATTLE_MESSAGE: i16 = 23;
const INIT_UNIT_CHAT: i16 = 127;
const DEINIT_UNIT_CHAT: i16 = 128;
const BROADCAST_UNIT_MESSAGE: i16 = 129;
const ON_UNIT_MESSAGE: i16 = 130;
const SQUAD: i32 = 1;

const IN_COOLDOWN: i32 = 3;
const NOT_ALLOWED: i32 = 7;
const WRONG_ARGS: i32 = 8;
const MESSAGE_COOLDOWN: Duration = Duration::from_millis(400);
const ARENA_MAX_CHARS: usize = 140;
const UNIT_MAX_CHARS: usize = 512;
pub(super) const MAX_REQUEST_BYTES: usize = UNIT_MAX_CHARS * 4;

#[derive(Default)]
pub(super) struct ChatHistory {
    arena: VecDeque<Arc<Value>>,
    unit: VecDeque<Arc<Value>>,
    last_arena_message: Option<Instant>,
    last_unit_message: Option<Instant>,
    last_reinit: Option<Instant>,
}

impl ChatHistory {
    fn remember(&mut self, unit: bool, message: Arc<Value>) {
        let (history, limit) = if unit {
            (&mut self.unit, 20)
        } else {
            (&mut self.arena, 10)
        };
        if history.len() == limit {
            history.pop_front();
        }
        history.push_back(message);
    }
}

fn history_args(history: &VecDeque<Arc<Value>>, unit_type: i32) -> Result<MessengerArgs> {
    let entries = history
        .iter()
        .map(|message| message.as_ref().clone())
        .collect();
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
                    args: history_args(&self.chat.unit, SQUAD)?,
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
                args: history_args(&self.chat.arena, 0)?,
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

#[derive(Clone, Copy)]
enum Channel {
    Team(u8),
    Global,
    Unit(u8, NonZeroU8),
}

impl Channel {
    fn includes(self, recipient: &Participant) -> bool {
        match self {
            Self::Team(team) => recipient.team == team,
            Self::Global => true,
            Self::Unit(team, unit) => {
                recipient.team == team && recipient.tactical_unit == Some(unit)
            }
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Team(_) => "team",
            Self::Global => "global",
            Self::Unit(..) => "tactical_unit",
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

fn valid_text(text: &[u8], max_chars: usize) -> bool {
    text.len() <= max_chars * 4
        && std::str::from_utf8(text).is_ok_and(|text| {
            !text.trim().is_empty()
                && text.chars().count() <= max_chars
                && !text.chars().any(|c| c.is_control() && c != '\n')
        })
}

impl Battle {
    #[tracing::instrument(name = "battles.messenger", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = battle_id, input.participant.id = sender.0,
        input.action = action, input.request_id = request, input.chat.channel = Empty, input.text.bytes = Empty,
        output.recipients.count = Empty, output.outcome = Empty, otel.status_code = Empty
    ), err)]
    pub(super) fn messenger(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        battle_id: u32,
        sender: ParticipantId,
        action: i16,
        request: u16,
        args: Option<MessengerArgs>,
    ) -> Result<()> {
        let span = Span::current();
        let Some(args) = args else {
            return rejected(delivery, sender, request, WRONG_ARGS, "payload_too_large");
        };
        let Some(player) = self
            .players
            .get_mut(&sender)
            .filter(|p| p.entered && !p.departed)
        else {
            span.record("output.outcome", "entity_unavailable");
            return Ok(());
        };
        let now = Instant::now();
        if action == REINIT_BATTLE_CHAT {
            if player
                .chat
                .last_reinit
                .is_some_and(|last| now.duration_since(last) < MESSAGE_COOLDOWN)
            {
                return rejected(delivery, sender, request, IN_COOLDOWN, "rate_limited");
            }
            player.chat.last_reinit = Some(now);
            player.initialize_arena_chat(delivery, sender)?;
            let team = player.team;
            if self.round.phase == super::RoundPhase::Countdown {
                self.send_prebattle_markers(delivery, battle_id, sender, team, false)?;
            }
            span.record("output.outcome", "initialized");
            return Ok(());
        }
        if matches!(action, BROADCAST_BATTLE_MESSAGE | BROADCAST_UNIT_MESSAGE) {
            span.record("input.text.bytes", args.strArg1.0.len());
        }
        let channel = match (action, args.int32Arg1) {
            (BROADCAST_BATTLE_MESSAGE, 0) => Channel::Team(player.team),
            (BROADCAST_BATTLE_MESSAGE, 1) if self.parameters.global_chat_enabled => Channel::Global,
            (BROADCAST_BATTLE_MESSAGE, 1) => {
                span.record("input.chat.channel", "global");
                return rejected(
                    delivery,
                    sender,
                    request,
                    NOT_ALLOWED,
                    "global_chat_disabled",
                );
            }
            (BROADCAST_BATTLE_MESSAGE, _) => {
                return rejected(delivery, sender, request, WRONG_ARGS, "invalid_channel");
            }
            (BROADCAST_UNIT_MESSAGE, _) => match player.tactical_unit {
                Some(unit) => Channel::Unit(player.team, unit),
                None => {
                    span.record("input.chat.channel", "tactical_unit");
                    return rejected(delivery, sender, request, NOT_ALLOWED, "no_tactical_unit");
                }
            },
            _ => return self.battle_ping(delivery, battle_id, sender, action, request, args),
        };
        self.broadcast_chat(delivery, sender, request, channel, args.strArg1, now)
    }

    fn broadcast_chat(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        sender: ParticipantId,
        request: u16,
        channel: Channel,
        text: Bytes,
        now: Instant,
    ) -> Result<()> {
        let span = Span::current();
        let Some(player) = self.players.get_mut(&sender) else {
            return Ok(());
        };
        span.record("input.chat.channel", channel.name());
        let unit = matches!(channel, Channel::Unit(..));
        if !unit && self.round.phase == super::RoundPhase::Loading {
            return rejected(delivery, sender, request, 2, "arena_waiting");
        }
        if !valid_text(
            &text.0,
            if unit {
                UNIT_MAX_CHARS
            } else {
                ARENA_MAX_CHARS
            },
        ) {
            return rejected(delivery, sender, request, WRONG_ARGS, "invalid_message");
        }
        let last = if unit {
            &mut player.chat.last_unit_message
        } else {
            &mut player.chat.last_arena_message
        };
        if last.is_some_and(|last| now.duration_since(last) < MESSAGE_COOLDOWN) {
            return rejected(delivery, sender, request, IN_COOLDOWN, "rate_limited");
        }
        *last = Some(now);
        let sent_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64();
        let common = matches!(channel, Channel::Global);
        let args = MessengerArgs {
            int32Arg1: i32::from(common),
            int64Arg1: if unit {
                player.account_id
            } else {
                i64::from(player.vehicle.entity_id)
            },
            floatArg1: sent_at,
            strArg1: text,
            strArg2: if unit {
                Bytes(player.name.as_bytes().to_vec())
            } else {
                Bytes::default()
            },
            ..Default::default()
        };
        let history = Arc::new(Value::Tuple(vec![
            Value::F64(sent_at),
            if unit {
                Value::I64(args.int64Arg1)
            } else {
                Value::Bool(common)
            },
            if unit {
                Value::Bytes(args.strArg2.0.clone())
            } else {
                Value::I64(args.int64Arg1)
            },
            Value::Bytes(args.strArg1.0.clone()),
        ]));
        let mut queued = 0;
        let mut failed = false;
        for (&peer, player) in &mut self.players {
            if player.departed || player.entry.is_none() || !channel.includes(player) {
                continue;
            }
            player.chat.remember(unit, history.clone());
            if !player.entered {
                continue;
            }
            let message = AvatarUpdate::Messenger {
                action: if unit {
                    ON_UNIT_MESSAGE
                } else {
                    ON_BATTLE_MESSAGE
                },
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
    fn native_message_limits_count_unicode_characters_and_reject_invalid_text() {
        let max = "😀".repeat(ARENA_MAX_CHARS);
        assert!(valid_text(max.as_bytes(), ARENA_MAX_CHARS));
        assert!(!valid_text((max.clone() + "a").as_bytes(), ARENA_MAX_CHARS));
        assert!(valid_text((max + "a").as_bytes(), UNIT_MAX_CHARS));
        for text in [b" \t\n".as_slice(), b"hello\0", &[0xff, 0x80]] {
            assert!(!valid_text(text, UNIT_MAX_CHARS));
        }
    }

    #[test]
    fn arena_and_unit_history_keep_native_limits_and_encode_distinct_ordered_lists() {
        let mut history = ChatHistory::default();
        for index in 0..30 {
            history.remember(false, Arc::new(Value::I64(index)));
            history.remember(true, Arc::new(Value::I64(100 + index)));
        }
        for (history, unit_type, expected) in [
            (&history.arena, 0, 20..30),
            (&history.unit, SQUAD, 110..130),
        ] {
            let args = history_args(history, unit_type).unwrap();
            let mut pickle = Vec::new();
            flate2::read::ZlibDecoder::new(args.strArg1.0.as_slice())
                .read_to_end(&mut pickle)
                .unwrap();
            assert_eq!(args.int32Arg1, unit_type);
            assert_eq!(
                pickle::from_bytes(pickle).unwrap(),
                Value::List(expected.map(Value::I64).collect())
            );
        }
    }
}
