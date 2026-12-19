use crate::{Action, ChatChannel, MessengerArgs, MessengerBytes};
use glam::Vec3;

pub(super) const METHOD: &str = "messenger_onActionByClient_chat2";

// BW_CHAT2 lets a unit message carry up to 512 characters, each at most four UTF-8 bytes.
const MAX_FIELD_BYTES: usize = 512 * 4;

pub(super) fn fits(args: &MessengerArgs) -> bool {
    args.strArg1.0.len() <= MAX_FIELD_BYTES && args.strArg2.0.len() <= MAX_FIELD_BYTES
}

impl Action {
    /// Send a BW_CHAT2 action, including tactical commands and marker replies.
    /// The caller chooses the request ID for correlation with the native response.
    pub fn messenger(action: i16, request: u16, args: MessengerArgs) -> Self {
        Self::Messenger {
            action,
            request,
            args: Box::new(args),
        }
    }

    pub fn chat(channel: ChatChannel, request: u16, text: impl Into<String>) -> Self {
        let (action, audience) = match channel {
            ChatChannel::Team => (22, 0),
            ChatChannel::Global => (22, 1),
            ChatChannel::TacticalUnit => (129, 0),
        };
        Self::messenger(
            action,
            request,
            MessengerArgs {
                int32Arg1: audience,
                strArg1: MessengerBytes(text.into().into_bytes()),
                ..Default::default()
            },
        )
    }

    /// Place an attention marker at a world position.
    pub fn ping(request: u16, position: Vec3) -> Self {
        let coordinates = position
            .to_array()
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        Self::messenger(
            29,
            request,
            MessengerArgs {
                strArg2: MessengerBytes(coordinates),
                ..Default::default()
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn both_message_fields_are_bounded_by_bytes_and_binary_positions_are_supported() {
        let driver = Actor::named("Caller").who_can(fits);
        let mut payload = MessengerArgs {
            strArg1: MessengerBytes("é".repeat(1024).into_bytes()),
            strArg2: MessengerBytes(vec![0xff; 2048]),
            ..Default::default()
        };
        assert!(driver.reads(&payload));
        payload.strArg2.0.push(1);
        assert!(!driver.reads(&payload));
        payload.strArg2.0.clear();
        payload.strArg1.0.push(1);
        assert!(!driver.reads(&payload));
    }
}
