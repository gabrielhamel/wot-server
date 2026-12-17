use crate::chat::{
    application::{BattleChatCommand, BattleChatRequest, TacticalPingInput},
    domain::{ChatChannel, UNIT_MAX_CHARS},
};
use glam::Vec3;
use wot_platform::mercury::app::messenger::MessengerArgs;

const MAX_REQUEST_BYTES: usize = UNIT_MAX_CHARS * 4;

const REINIT_BATTLE_CHAT: i16 = 20;
const BROADCAST_BATTLE_MESSAGE: i16 = 22;
const BROADCAST_UNIT_MESSAGE: i16 = 129;

pub(crate) fn decode_request(action: i16, request: u16, args: MessengerArgs) -> BattleChatRequest {
    let command =
        if args.strArg1.0.len() > MAX_REQUEST_BYTES || args.strArg2.0.len() > MAX_REQUEST_BYTES {
            BattleChatCommand::PayloadTooLarge
        } else {
            match (action, args.int32Arg1) {
                (REINIT_BATTLE_CHAT, _) => BattleChatCommand::Reinitialize,
                (BROADCAST_BATTLE_MESSAGE, 0) => BattleChatCommand::Broadcast {
                    channel: ChatChannel::Team,
                    text: args.strArg1.0,
                },
                (BROADCAST_BATTLE_MESSAGE, 1) => BattleChatCommand::Broadcast {
                    channel: ChatChannel::Global,
                    text: args.strArg1.0,
                },
                (BROADCAST_BATTLE_MESSAGE, _) => BattleChatCommand::InvalidChannel {
                    text_bytes: args.strArg1.0.len(),
                },
                (BROADCAST_UNIT_MESSAGE, _) => BattleChatCommand::Broadcast {
                    channel: ChatChannel::TacticalUnit,
                    text: args.strArg1.0,
                },
                _ => {
                    let position = match args.strArg2.0.as_chunks::<4>() {
                        ([x, y, z], []) => Some(Vec3::new(
                            f32::from_le_bytes(*x),
                            f32::from_le_bytes(*y),
                            f32::from_le_bytes(*z),
                        )),
                        _ => None,
                    };
                    BattleChatCommand::TacticalPing(TacticalPingInput {
                        target: args.int32Arg1,
                        seconds: args.floatArg1,
                        marker: args.strArg1.0,
                        position,
                    })
                }
            }
        };
    BattleChatRequest {
        action,
        request,
        command,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_platform::mercury::app::entity::Bytes;

    use wot_screenplay::Actor;

    struct ChatClient {
        request: u16,
    }

    fn command(
        action: i16,
        fields: MessengerArgs,
    ) -> impl FnOnce(&ChatClient) -> BattleChatRequest {
        move |client| decode_request(action, client.request, fields)
    }

    #[test]
    fn native_channels_preserve_text_and_ignore_the_unit_channel_selector() {
        let client = Actor::named("Chat client").who_can(ChatClient { request: 17 });
        for (action, selector, expected) in [
            (22, 0, ChatChannel::Team),
            (22, 1, ChatChannel::Global),
            (129, 99, ChatChannel::TacticalUnit),
        ] {
            let raw = vec![0xff];
            let message = client.asks(command(
                action,
                MessengerArgs {
                    int32Arg1: selector,
                    strArg1: Bytes(raw.clone()),
                    ..Default::default()
                },
            ));
            assert_eq!((message.action, message.request), (action, 17));
            assert!(
                matches!(message.command, BattleChatCommand::Broadcast { channel, text }
                if channel == expected && text == raw)
            );
        }
    }

    #[test]
    fn invalid_channels_and_oversized_envelopes_keep_distinct_rejections() {
        let client = Actor::named("Chat client").who_can(ChatClient { request: 8 });
        let invalid = client.asks(command(
            22,
            MessengerArgs {
                int32Arg1: 2,
                strArg1: Bytes(vec![0; MAX_REQUEST_BYTES]),
                ..Default::default()
            },
        ));
        assert!(matches!(
            invalid.command,
            BattleChatCommand::InvalidChannel {
                text_bytes: MAX_REQUEST_BYTES
            }
        ));
        let retry = Actor::named("Reinitializing client").who_can(ChatClient { request: 7 });
        for oversized_field in [true, false] {
            let oversized = Bytes(vec![0; MAX_REQUEST_BYTES + 1]);
            let (first, second) = if oversized_field {
                (oversized, Bytes::default())
            } else {
                (Bytes::default(), oversized)
            };
            let message = retry.asks(command(
                20,
                MessengerArgs {
                    strArg1: first,
                    strArg2: second,
                    ..Default::default()
                },
            ));
            assert!(matches!(
                message.command,
                BattleChatCommand::PayloadTooLarge
            ));
        }
        assert!(matches!(
            retry.asks(command(20, Default::default())).command,
            BattleChatCommand::Reinitialize
        ));
    }

    #[test]
    fn ping_positions_require_exactly_three_little_endian_floats() {
        let client = Actor::named("Chat client").who_can(ChatClient { request: 12 });
        let position = [20.0f32, 7.0, -30.0];
        let bytes = position.into_iter().flat_map(f32::to_le_bytes).collect();
        for (blob, expected) in [
            (bytes, Some(Vec3::from_array(position))),
            (vec![0; 11], None),
            (vec![0; 13], None),
        ] {
            let message = client.asks(command(
                51,
                MessengerArgs {
                    strArg2: Bytes(blob),
                    ..Default::default()
                },
            ));
            assert!(
                matches!(message.command, BattleChatCommand::TacticalPing(input) if input.position == expected)
            );
        }
    }
}
