use crate::domain::round::RoundPhase;
use std::{
    collections::VecDeque,
    num::NonZeroU8,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

const MESSAGE_COOLDOWN: Duration = Duration::from_millis(400);
const ARENA_MAX_CHARS: usize = 140;
pub(super) const UNIT_MAX_CHARS: usize = 512;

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

    fn includes(self, team: u8, unit: Option<NonZeroU8>) -> bool {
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

    pub(super) fn arena_history(&self) -> impl Iterator<Item = &ChatMessage> {
        self.arena.iter().map(AsRef::as_ref)
    }

    pub(super) fn unit_history(&self) -> impl Iterator<Item = &ChatMessage> {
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
    use wot_screenplay::Actor;

    fn audience_for(
        channel: ChatChannel,
        unit: Option<NonZeroU8>,
        global_enabled: bool,
    ) -> impl FnOnce(&u8) -> Result<ChatAudience, ChannelUnavailable> {
        move |&team| ChatAudience::for_sender(channel, team, unit, global_enabled)
    }

    fn participant(name: &'static str) -> Actor<ParticipantChat> {
        Actor::named(name).who_can(ParticipantChat::default())
    }

    fn send(
        audience: ChatAudience,
        phase: RoundPhase,
        text: Vec<u8>,
        at: Instant,
    ) -> impl FnOnce(&mut ParticipantChat) -> Result<String, MessageRejection> {
        move |chat| chat.accept_text(audience, phase, text, at)
    }

    fn receive(
        message: &Arc<ChatMessage>,
        team: u8,
        unit: Option<NonZeroU8>,
        presence: ChatPresence,
    ) -> impl FnOnce(&mut ParticipantChat) -> bool {
        move |chat| chat.receive_broadcast(message, team, unit, presence)
    }

    #[test]
    fn team_and_global_chats_resolve_their_recipients_from_the_arena_settings() {
        let sender = Actor::named("Team one player").who_can(1_u8);
        let team = sender
            .asks(audience_for(ChatChannel::Team, None, false))
            .unwrap();
        assert!(team.includes(1, None));
        assert!(team.includes(1, NonZeroU8::new(1)));
        assert!(!team.includes(2, None));

        assert_eq!(
            sender.asks(audience_for(ChatChannel::Global, None, false)),
            Err(ChannelUnavailable::GlobalChatDisabled)
        );
        let global = sender
            .asks(audience_for(ChatChannel::Global, None, true))
            .unwrap();
        assert!(global.includes(1, None));
        assert!(global.includes(2, None));
    }

    #[test]
    fn tactical_chat_requires_a_unit_and_scopes_its_members_to_the_senders_team() {
        let sender = Actor::named("Team one player").who_can(1_u8);
        let unit = NonZeroU8::new(1);
        assert_eq!(
            sender.asks(audience_for(ChatChannel::TacticalUnit, None, true)),
            Err(ChannelUnavailable::NoTacticalUnit)
        );
        let audience = sender
            .asks(audience_for(ChatChannel::TacticalUnit, unit, false))
            .unwrap();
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
        let send_once = |audience, bytes| {
            participant("Sender").attempts_to(send(audience, RoundPhase::Battle, bytes, now))
        };
        for (audience, limit) in [(team, ARENA_MAX_CHARS), (unit, UNIT_MAX_CHARS)] {
            let at_limit = "😀".repeat(limit);
            assert_eq!(
                send_once(audience, at_limit.as_bytes().to_vec()),
                Ok(at_limit.clone())
            );
            assert_eq!(
                send_once(audience, (at_limit + "a").into_bytes()),
                Err(MessageRejection::InvalidMessage)
            );
        }
        assert_eq!(
            send_once(team, b" hello\nworld ".to_vec()).as_deref(),
            Ok(" hello\nworld ")
        );
        for invalid in [b" \t\n".as_slice(), b"hello\0", &[0xff, 0x80]] {
            assert_eq!(
                send_once(unit, invalid.to_vec()),
                Err(MessageRejection::InvalidMessage)
            );
        }
    }

    #[test]
    fn arena_unit_and_reinitialization_have_independent_cooldowns() {
        let mut sender = participant("Sender");
        let now = Instant::now();
        let team = ChatAudience::Team(1);
        let unit = ChatAudience::TacticalUnit(1, NonZeroU8::MIN);
        let text = || b"hello".to_vec();

        assert_eq!(
            sender.attempts_to(send(team, RoundPhase::Loading, text(), now)),
            Err(MessageRejection::ArenaWaiting)
        );
        assert!(
            sender
                .attempts_to(send(unit, RoundPhase::Loading, text(), now))
                .is_ok()
        );
        assert_eq!(
            sender.attempts_to(send(team, RoundPhase::Countdown, vec![], now)),
            Err(MessageRejection::InvalidMessage)
        );
        assert!(
            sender
                .attempts_to(send(team, RoundPhase::Countdown, text(), now))
                .is_ok()
        );
        assert!(sender.attempts_to(|chat| chat.reinitialize(now)));
        let before = now + Duration::from_millis(399);
        assert!(!sender.attempts_to(|chat| chat.reinitialize(before)));
        assert_eq!(
            sender.attempts_to(send(
                ChatAudience::Global,
                RoundPhase::Battle,
                text(),
                before
            )),
            Err(MessageRejection::RateLimited)
        );
        assert_eq!(
            sender.attempts_to(send(unit, RoundPhase::Battle, text(), before)),
            Err(MessageRejection::RateLimited)
        );
        let due = now + Duration::from_millis(400);
        assert!(
            sender
                .attempts_to(send(
                    ChatAudience::Global,
                    RoundPhase::Finished,
                    text(),
                    due
                ))
                .is_ok()
        );
        assert!(
            sender
                .attempts_to(send(unit, RoundPhase::Battle, text(), due))
                .is_ok()
        );
        assert!(sender.attempts_to(|chat| chat.reinitialize(due)));
    }

    #[test]
    fn late_entrants_retain_only_their_visible_history_and_receive_live_chat_after_entry() {
        use ChatPresence::{Absent, Entered, Loading};
        let mut late_ally = participant("Late ally");
        let mut other_unit = participant("Other unit");
        let mut opponent = participant("Opponent");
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
                assert!(!late_ally.attempts_to(receive(&message, 1, Some(unit), Loading)));
                assert_eq!(
                    other_unit.attempts_to(receive(&message, 1, None, Entered)),
                    audience == ChatAudience::Team(1)
                );
                assert!(!opponent.attempts_to(receive(&message, 2, Some(unit), Loading)));
            }
        }
        assert!(
            opponent
                .asks(ParticipantChat::arena_history)
                .next()
                .is_none()
        );
        assert!(
            opponent
                .asks(ParticipantChat::unit_history)
                .next()
                .is_none()
        );
        assert!(
            other_unit
                .asks(ParticipantChat::unit_history)
                .next()
                .is_none()
        );
        fn texts<'a>(messages: impl Iterator<Item = &'a ChatMessage>) -> Vec<&'a str> {
            messages.map(|message| message.text.as_str()).collect()
        }
        let range = |start| (start..30).map(|i| i.to_string()).collect::<Vec<_>>();
        assert_eq!(
            texts(late_ally.asks(ParticipantChat::arena_history)),
            range(20)
        );
        assert_eq!(
            texts(other_unit.asks(ParticipantChat::arena_history)),
            range(20)
        );
        assert_eq!(
            texts(late_ally.asks(ParticipantChat::unit_history)),
            range(10)
        );
        let global = message(ChatAudience::Global, 30);
        assert!(late_ally.attempts_to(receive(&global, 1, Some(unit), Entered)));
        assert_eq!(
            late_ally
                .asks(ParticipantChat::arena_history)
                .last()
                .unwrap()
                .text,
            "30"
        );
        assert!(opponent.attempts_to(receive(&global, 2, Some(unit), Entered)));
        assert_eq!(
            opponent
                .asks(ParticipantChat::arena_history)
                .next()
                .unwrap()
                .text,
            "30"
        );
        let after_departure = message(ChatAudience::Global, 31);
        assert!(!late_ally.attempts_to(receive(&after_departure, 1, Some(unit), Absent)));
        assert_eq!(
            late_ally
                .asks(ParticipantChat::arena_history)
                .last()
                .unwrap()
                .text,
            "30"
        );
    }
}
