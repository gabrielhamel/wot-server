use super::round::RoundPhase;
use std::{
    collections::VecDeque,
    num::NonZeroU8,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

const MESSAGE_COOLDOWN: Duration = Duration::from_millis(400);
const ARENA_MAX_CHARS: usize = 140;
pub(crate) const UNIT_MAX_CHARS: usize = 512;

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

pub(crate) struct ChatMessage {
    pub(crate) audience: ChatAudience,
    pub(crate) sent_at: SystemTime,
    pub(crate) sender_vehicle: u32,
    pub(crate) sender_account: i64,
    pub(crate) sender_name: String,
    pub(crate) text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MessageRejection {
    ArenaWaiting,
    InvalidMessage,
    RateLimited,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatPresence {
    Absent,
    Loading,
    Entered,
}

#[derive(Default)]
pub(crate) struct ParticipantChat {
    arena: VecDeque<Arc<ChatMessage>>,
    unit: VecDeque<Arc<ChatMessage>>,
    last_arena_message: Option<Instant>,
    last_unit_message: Option<Instant>,
    last_reinit: Option<Instant>,
}

impl ParticipantChat {
    pub(crate) fn accept_text(
        &mut self,
        audience: ChatAudience,
        phase: RoundPhase,
        bytes: Vec<u8>,
        now: Instant,
    ) -> Result<String, MessageRejection> {
        let (limit, last) = match audience {
            ChatAudience::TacticalUnit(..) => (UNIT_MAX_CHARS, &mut self.last_unit_message),
            _ if phase == RoundPhase::Loading => return Err(MessageRejection::ArenaWaiting),
            _ => (ARENA_MAX_CHARS, &mut self.last_arena_message),
        };
        if bytes.len() > limit * 4 {
            return Err(MessageRejection::InvalidMessage);
        }
        let text = String::from_utf8(bytes).map_err(|_| MessageRejection::InvalidMessage)?;
        if text.trim().is_empty()
            || text.chars().count() > limit
            || text.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err(MessageRejection::InvalidMessage);
        }
        if !claim_cooldown(last, now) {
            return Err(MessageRejection::RateLimited);
        }
        Ok(text)
    }

    pub(crate) fn reinitialize(&mut self, now: Instant) -> bool {
        claim_cooldown(&mut self.last_reinit, now)
    }

    /// Retains visible history and returns whether to deliver the live broadcast.
    pub(crate) fn receive_broadcast(
        &mut self,
        message: &Arc<ChatMessage>,
        team: u8,
        unit: Option<NonZeroU8>,
        presence: ChatPresence,
    ) -> bool {
        if presence == ChatPresence::Absent || !message.audience.includes(team, unit) {
            return false;
        }
        let (history, limit) = match message.audience {
            ChatAudience::TacticalUnit(..) => (&mut self.unit, 20),
            _ => (&mut self.arena, 10),
        };
        if history.len() == limit {
            history.pop_front();
        }
        history.push_back(Arc::clone(message));
        presence == ChatPresence::Entered
    }

    pub(crate) fn arena_history(&self) -> impl Iterator<Item = &ChatMessage> {
        self.arena.iter().map(AsRef::as_ref)
    }

    pub(crate) fn unit_history(&self) -> impl Iterator<Item = &ChatMessage> {
        self.unit.iter().map(AsRef::as_ref)
    }
}

fn claim_cooldown(last: &mut Option<Instant>, now: Instant) -> bool {
    if last.is_some_and(|last| now.saturating_duration_since(last) < MESSAGE_COOLDOWN) {
        return false;
    }
    *last = Some(now);
    true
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

    #[test]
    fn text_limits_apply_to_unicode_characters_in_each_channel() {
        let now = Instant::now();
        let team = ChatAudience::Team(1);
        let unit = ChatAudience::TacticalUnit(1, NonZeroU8::MIN);
        let check = |audience, bytes| {
            ParticipantChat::default().accept_text(audience, RoundPhase::Battle, bytes, now)
        };
        for (audience, limit) in [(team, ARENA_MAX_CHARS), (unit, UNIT_MAX_CHARS)] {
            let at_limit = "😀".repeat(limit);
            assert_eq!(
                check(audience, at_limit.as_bytes().to_vec()),
                Ok(at_limit.clone())
            );
            assert_eq!(
                check(audience, (at_limit + "a").into_bytes()),
                Err(MessageRejection::InvalidMessage)
            );
        }
        assert_eq!(
            check(team, b" hello\nworld ".to_vec()).as_deref(),
            Ok(" hello\nworld ")
        );
        for invalid in [b" \t\n".as_slice(), b"hello\0", &[0xff, 0x80]] {
            assert_eq!(
                check(unit, invalid.to_vec()),
                Err(MessageRejection::InvalidMessage)
            );
        }
    }

    #[test]
    fn arena_unit_and_reinitialization_have_independent_cooldowns() {
        let mut chat = ParticipantChat::default();
        let now = Instant::now();
        let team = ChatAudience::Team(1);
        let unit = ChatAudience::TacticalUnit(1, NonZeroU8::MIN);
        let text = || b"hello".to_vec();

        assert_eq!(
            chat.accept_text(team, RoundPhase::Loading, text(), now),
            Err(MessageRejection::ArenaWaiting)
        );
        assert!(
            chat.accept_text(unit, RoundPhase::Loading, text(), now)
                .is_ok()
        );
        assert_eq!(
            chat.accept_text(team, RoundPhase::Countdown, vec![], now),
            Err(MessageRejection::InvalidMessage)
        );
        assert!(
            chat.accept_text(team, RoundPhase::Countdown, text(), now)
                .is_ok()
        );
        assert!(chat.reinitialize(now));
        let before = now + Duration::from_millis(399);
        assert!(!chat.reinitialize(before));
        assert_eq!(
            chat.accept_text(ChatAudience::Global, RoundPhase::Battle, text(), before),
            Err(MessageRejection::RateLimited)
        );
        assert_eq!(
            chat.accept_text(unit, RoundPhase::Battle, text(), before),
            Err(MessageRejection::RateLimited)
        );
        let due = now + Duration::from_millis(400);
        assert!(
            chat.accept_text(ChatAudience::Global, RoundPhase::Finished, text(), due)
                .is_ok()
        );
        assert!(
            chat.accept_text(unit, RoundPhase::Battle, text(), due)
                .is_ok()
        );
        assert!(chat.reinitialize(due));
    }

    #[test]
    fn late_entrants_retain_only_their_visible_history_and_receive_live_chat_after_entry() {
        use ChatPresence::{Absent, Entered, Loading};
        let mut late_ally = ParticipantChat::default();
        let mut other_unit = ParticipantChat::default();
        let mut opponent = ParticipantChat::default();
        let unit = NonZeroU8::MIN;
        let message = |audience, index: usize| {
            Arc::new(ChatMessage {
                audience,
                sent_at: SystemTime::UNIX_EPOCH,
                sender_vehicle: 1,
                sender_account: 9,
                sender_name: "Player".into(),
                text: index.to_string(),
            })
        };

        for index in 0..30 {
            for audience in [ChatAudience::Team(1), ChatAudience::TacticalUnit(1, unit)] {
                let message = message(audience, index);
                assert!(!late_ally.receive_broadcast(&message, 1, Some(unit), Loading));
                assert_eq!(
                    other_unit.receive_broadcast(&message, 1, None, Entered),
                    audience == ChatAudience::Team(1)
                );
                assert!(!opponent.receive_broadcast(&message, 2, Some(unit), Loading));
            }
        }
        assert!(opponent.arena_history().next().is_none());
        assert!(opponent.unit_history().next().is_none());
        assert!(other_unit.unit_history().next().is_none());
        fn texts<'a>(messages: impl Iterator<Item = &'a ChatMessage>) -> Vec<&'a str> {
            messages.map(|message| message.text.as_str()).collect()
        }
        let range = |start| (start..30).map(|i| i.to_string()).collect::<Vec<_>>();
        assert_eq!(texts(late_ally.arena_history()), range(20));
        assert_eq!(texts(other_unit.arena_history()), range(20));
        assert_eq!(texts(late_ally.unit_history()), range(10));
        let global = message(ChatAudience::Global, 30);
        assert!(late_ally.receive_broadcast(&global, 1, Some(unit), Entered));
        assert_eq!(late_ally.arena_history().last().unwrap().text, "30");
        assert!(opponent.receive_broadcast(&global, 2, Some(unit), Entered));
        assert_eq!(opponent.arena_history().next().unwrap().text, "30");
        let after_departure = message(ChatAudience::Global, 31);
        assert!(!late_ally.receive_broadcast(&after_departure, 1, Some(unit), Absent));
        assert_eq!(late_ally.arena_history().last().unwrap().text, "30");
    }
}
