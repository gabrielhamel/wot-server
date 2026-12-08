use std::num::NonZeroU8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ChatChannel {
    Team,
    Global,
    TacticalUnit,
}

impl ChatChannel {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Team => "team",
            Self::Global => "global",
            Self::TacticalUnit => "tactical_unit",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChatAudience {
    Team(u8),
    Global,
    TacticalUnit(u8, NonZeroU8),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ChannelUnavailable {
    GlobalChatDisabled,
    NoTacticalUnit,
}

impl ChatAudience {
    pub(crate) fn for_sender(
        channel: ChatChannel,
        team: u8,
        unit: Option<NonZeroU8>,
        global_enabled: bool,
    ) -> Result<Self, ChannelUnavailable> {
        match channel {
            ChatChannel::Team => Ok(Self::Team(team)),
            ChatChannel::Global if global_enabled => Ok(Self::Global),
            ChatChannel::Global => Err(ChannelUnavailable::GlobalChatDisabled),
            ChatChannel::TacticalUnit => unit
                .map(|unit| Self::TacticalUnit(team, unit))
                .ok_or(ChannelUnavailable::NoTacticalUnit),
        }
    }

    pub(crate) fn includes(self, team: u8, unit: Option<NonZeroU8>) -> bool {
        match self {
            Self::Team(sender_team) => team == sender_team,
            Self::Global => true,
            Self::TacticalUnit(sender_team, sender_unit) => {
                team == sender_team && unit == Some(sender_unit)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn team_and_global_chats_resolve_their_recipients_from_the_arena_settings() {
        let team = ChatAudience::for_sender(ChatChannel::Team, 1, None, false).unwrap();
        assert!(team.includes(1, None));
        assert!(team.includes(1, NonZeroU8::new(1)));
        assert!(!team.includes(2, None));

        assert_eq!(
            ChatAudience::for_sender(ChatChannel::Global, 1, None, false),
            Err(ChannelUnavailable::GlobalChatDisabled)
        );
        let global = ChatAudience::for_sender(ChatChannel::Global, 1, None, true).unwrap();
        assert!(global.includes(1, None));
        assert!(global.includes(2, None));
    }

    #[test]
    fn tactical_chat_requires_a_unit_and_scopes_its_members_to_the_senders_team() {
        let unit = NonZeroU8::new(1);
        assert_eq!(
            ChatAudience::for_sender(ChatChannel::TacticalUnit, 1, None, true),
            Err(ChannelUnavailable::NoTacticalUnit)
        );
        let audience = ChatAudience::for_sender(ChatChannel::TacticalUnit, 1, unit, false).unwrap();
        assert!(audience.includes(1, unit));
        assert!(!audience.includes(2, unit));
        assert!(!audience.includes(1, NonZeroU8::new(2)));
        assert!(!audience.includes(1, None));
    }
}
