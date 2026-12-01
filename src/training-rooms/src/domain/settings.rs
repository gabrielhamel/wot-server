#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VoiceChatMode {
    General,
    Team,
}

#[derive(Clone, Copy)]
pub enum RoomSetting<'a> {
    Arena(i32),
    DurationSeconds(i32),
    Open(bool),
    Comment(&'a str),
    VoiceChat(VoiceChatMode),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsChange {
    Changed,
    Unchanged,
    Invalid,
}

#[derive(Clone, PartialEq, Eq)]
pub struct TrainingRoomSettings {
    arena_type_id: i32,
    duration_seconds: i32,
    open: bool,
    comment: String,
    voice_chat: VoiceChatMode,
}

impl TrainingRoomSettings {
    pub const MIN_DURATION_SECONDS: i32 = 300;
    pub const MAX_DURATION_SECONDS: i32 = 1800;
    pub const DURATION_STEP_SECONDS: i32 = 60;

    pub fn accepts_duration(seconds: i32) -> bool {
        (Self::MIN_DURATION_SECONDS..=Self::MAX_DURATION_SECONDS).contains(&seconds)
            && (seconds - Self::MIN_DURATION_SECONDS) % Self::DURATION_STEP_SECONDS == 0
    }

    fn accepts_comment(comment: &str) -> bool {
        comment.chars().take(401).count() <= 400
    }

    pub fn arena_type_id(&self) -> i32 {
        self.arena_type_id
    }

    pub fn duration_seconds(&self) -> i32 {
        self.duration_seconds
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn comment(&self) -> &str {
        &self.comment
    }

    pub fn voice_chat(&self) -> VoiceChatMode {
        self.voice_chat
    }

    pub(super) fn apply(&mut self, setting: RoomSetting<'_>) -> SettingsChange {
        match setting {
            RoomSetting::Arena(arena) => replace_setting(&mut self.arena_type_id, arena),
            RoomSetting::DurationSeconds(seconds) if Self::accepts_duration(seconds) => {
                replace_setting(&mut self.duration_seconds, seconds)
            }
            RoomSetting::Open(open) => replace_setting(&mut self.open, open),
            RoomSetting::Comment(comment) if Self::accepts_comment(comment) => {
                replace_setting(&mut self.comment, comment.to_owned())
            }
            RoomSetting::VoiceChat(mode) => replace_setting(&mut self.voice_chat, mode),
            RoomSetting::DurationSeconds(_) | RoomSetting::Comment(_) => SettingsChange::Invalid,
        }
    }

    pub fn new(
        arena_type_id: i32,
        duration_seconds: i32,
        open: bool,
        comment: &str,
    ) -> Option<Self> {
        if !Self::accepts_duration(duration_seconds) || !Self::accepts_comment(comment) {
            return None;
        }
        Some(Self {
            arena_type_id,
            duration_seconds,
            open,
            comment: comment.to_owned(),
            voice_chat: VoiceChatMode::General,
        })
    }
}

fn replace_setting<T: PartialEq>(current: &mut T, requested: T) -> SettingsChange {
    if *current == requested {
        return SettingsChange::Unchanged;
    }
    *current = requested;
    SettingsChange::Changed
}
