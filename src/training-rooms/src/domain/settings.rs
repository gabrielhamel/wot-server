#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VoiceChatMode {
    General,
    Team,
}

#[derive(Clone, PartialEq, Eq)]
pub struct TrainingRoomSettings {
    pub arena_type_id: i32,
    pub duration_seconds: i32,
    pub open: bool,
    pub comment: String,
    pub voice_chat: VoiceChatMode,
}

impl TrainingRoomSettings {
    pub const MIN_DURATION_SECONDS: i32 = 300;
    pub const MAX_DURATION_SECONDS: i32 = 1800;
    pub const DURATION_STEP_SECONDS: i32 = 60;

    pub fn accepts_duration(seconds: i32) -> bool {
        (Self::MIN_DURATION_SECONDS..=Self::MAX_DURATION_SECONDS).contains(&seconds)
            && (seconds - Self::MIN_DURATION_SECONDS) % Self::DURATION_STEP_SECONDS == 0
    }

    pub fn accepts_comment(comment: &str) -> bool {
        comment.chars().take(401).count() <= 400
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
