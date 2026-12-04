//! Player commands from the native BW_CHAT2 catalog.

pub(super) const HELP: i16 = 24;
pub(super) const POSITIVE: i16 = 25;
pub(super) const NEGATIVE: i16 = 26;
pub(super) const AFFIRMATIVE: i16 = 27;
pub(super) const ATTENTION_TO_CELL: i16 = 28;
pub(super) const ATTENTION_TO_POSITION: i16 = 29;
pub(super) const REPLY: i16 = 30;
pub(super) const CANCEL_REPLY: i16 = 31;
pub(super) const ATTACK_BASE: i16 = 36;
pub(super) const DEFEND_BASE: i16 = 37;
pub(super) const SPG_AIM_AREA: i16 = 38;
pub(super) const ATTACK_WITH_SPG: i16 = 39;
pub(super) const TURN_BACK: i16 = 40;
pub(super) const HELP_ME: i16 = 41;
pub(super) const ATTACK_ENEMY: i16 = 42;
pub(super) const RELOADING: i16 = 43;
pub(super) const THANKS: i16 = 44;
pub(super) const RELOADING_CLIP: i16 = 45;
pub(super) const RELOAD_READY: i16 = 46;
pub(super) const CLIP_READY: i16 = 47;
pub(super) const OUT_OF_AMMO: i16 = 48;
pub(super) const OVERHEATED: i16 = 49;
pub(super) const GOING_THERE: i16 = 51;
pub(super) const CLEAR: i16 = 74;
pub(super) const ATTACKING_ENEMY: i16 = 75;
pub(super) const SUPPORTING_ALLY: i16 = 76;
pub(super) const DEFENDING_BASE: i16 = 77;
pub(super) const ATTACKING_BASE: i16 = 78;
pub(super) const PREBATTLE_WAYPOINT: i16 = 79;
pub(super) const CONFIRM: i16 = 80;

pub(super) fn location(action: i16) -> bool {
    matches!(
        action,
        ATTENTION_TO_POSITION | GOING_THERE | SPG_AIM_AREA | PREBATTLE_WAYPOINT
    )
}

pub(super) fn committed(action: i16) -> bool {
    matches!(
        action,
        GOING_THERE
            | SUPPORTING_ALLY
            | ATTACKING_ENEMY
            | ATTACK_WITH_SPG
            | DEFENDING_BASE
            | ATTACKING_BASE
    )
}

// These are the native command names indexed by the client's reply handler.
pub(super) fn replied_action(name: &[u8]) -> Option<i16> {
    Some(match name {
        b"HELPME" => HELP,
        b"POSITIVE" => POSITIVE,
        b"NEGATIVE" => NEGATIVE,
        b"AFFIRMATIVE" => AFFIRMATIVE,
        b"HELPMEEX" => HELP_ME,
        b"TURNBACK" => TURN_BACK,
        b"THANKS" => THANKS,
        b"ATTACK_ENEMY" => ATTACK_ENEMY,
        b"ATTACKING_ENEMY" => ATTACKING_ENEMY,
        b"ATTACKING_ENEMY_WITH_SPG" => ATTACK_WITH_SPG,
        b"SUPPORTING_ALLY" => SUPPORTING_ALLY,
        b"DEFEND_BASE" => DEFEND_BASE,
        b"DEFENDING_BASE" => DEFENDING_BASE,
        b"ATTACK_BASE" => ATTACK_BASE,
        b"ATTACKING_BASE" => ATTACKING_BASE,
        b"ATTENTION_TO_POSITION" => ATTENTION_TO_POSITION,
        b"GOING_THERE" => GOING_THERE,
        b"SPG_AIM_AREA" => SPG_AIM_AREA,
        b"PREBATTLE_WAYPOINT" => PREBATTLE_WAYPOINT,
        b"CONFIRM" => CONFIRM,
        b"RELOADINGGUN" => RELOADING,
        b"OVERHEATEDGUN" => OVERHEATED,
        b"RELOADING_READY" => RELOAD_READY,
        _ => return None,
    })
}

pub(super) fn vehicle_marker(action: i16) -> bool {
    matches!(
        action,
        HELP | HELP_ME
            | RELOADING
            | TURN_BACK
            | THANKS
            | POSITIVE
            | NEGATIVE
            | AFFIRMATIVE
            | OVERHEATED
            | RELOAD_READY
            | ATTACK_WITH_SPG
            | ATTACK_ENEMY
            | ATTACKING_ENEMY
            | SUPPORTING_ALLY
            | CONFIRM
    )
}
