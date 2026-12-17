use crate::chat::domain::{ChatAudience, ChatMessage, ParticipantChat};
use anyhow::Result;
use flate2::{Compression, write::ZlibEncoder};
use std::time::UNIX_EPOCH;
use wot_platform::{
    client_formats::pickle::{self, Value},
    mercury::app::{entity::Bytes, messenger::MessengerArgs},
};

const INIT_BATTLE_CHAT: i16 = 19;
const ON_BATTLE_MESSAGE: i16 = 23;
const INIT_UNIT_CHAT: i16 = 127;
const DEINIT_UNIT_CHAT: i16 = 128;
const ON_UNIT_MESSAGE: i16 = 130;
const SQUAD: i32 = 1;

#[derive(Clone)]
pub(crate) struct ChatNotification {
    pub(crate) action: i16,
    pub(crate) args: MessengerArgs,
}

impl ChatNotification {
    pub(crate) fn arena_history(chat: &ParticipantChat) -> Result<Self> {
        Ok(Self {
            action: INIT_BATTLE_CHAT,
            args: history_args(chat.arena_history(), 0)?,
        })
    }

    pub(crate) fn unit_history(chat: &ParticipantChat) -> Result<Self> {
        Ok(Self {
            action: INIT_UNIT_CHAT,
            args: history_args(chat.unit_history(), SQUAD)?,
        })
    }

    pub(crate) fn close_unit() -> Self {
        Self {
            action: DEINIT_UNIT_CHAT,
            args: MessengerArgs::default(),
        }
    }

    pub(crate) fn broadcast(message: &ChatMessage) -> Self {
        let mut args = MessengerArgs {
            floatArg1: message.native_timestamp(),
            strArg1: Bytes(message.text.as_bytes().to_vec()),
            ..Default::default()
        };
        let action = match message.audience {
            ChatAudience::TacticalUnit(..) => {
                args.int64Arg1 = message.sender_account;
                args.strArg2 = Bytes(message.sender_name.as_bytes().to_vec());
                ON_UNIT_MESSAGE
            }
            _ => {
                args.int32Arg1 = i32::from(message.audience == ChatAudience::Global);
                args.int64Arg1 = i64::from(message.sender_vehicle);
                ON_BATTLE_MESSAGE
            }
        };
        Self { action, args }
    }
}

impl ChatMessage {
    fn native_timestamp(&self) -> f64 {
        self.sent_at
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use wot_screenplay::Actor;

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
            let recipient = Actor::named("Recipient").who_can(ChatMessage {
                audience,
                sent_at: UNIX_EPOCH + Duration::from_millis(5125),
                sender_vehicle: 29,
                sender_account: 73,
                sender_name: "Mélanie".into(),
                text: "bonjour".into(),
            });
            let ChatNotification {
                action: actual_action,
                args,
            } = recipient.asks(ChatNotification::broadcast);
            assert_eq!(actual_action, action);
            assert_eq!(args.int32Arg1, selector);
            assert_eq!(args.int64Arg1, sender);
            assert_eq!(args.floatArg1, 5.125);
            assert_eq!(args.strArg1.0, b"bonjour");
            assert_eq!(args.strArg2.0, name.as_bytes());

            let unit = action == ON_UNIT_MESSAGE;
            let unit_type = if unit { SQUAD } else { 0 };
            let history = recipient
                .asks(|message| history_args(std::iter::once(message), unit_type))
                .unwrap();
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
