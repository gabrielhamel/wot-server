#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotBehavior {
    #[default]
    Stationary,
    Connector,
}

/// Stable vehicle entity ID within a battle.
/// Identifies a live bot connector through its published string representation.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Serialize)]
#[serde(transparent)]
pub struct BotConnectorId(String);

impl BotConnectorId {
    pub fn parse(value: &str) -> Option<Self> {
        (value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| Self(value.into()))
    }

    pub(crate) fn from_generated(value: u128) -> Self {
        Self(format!("{value:032x}"))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BotId(pub u32);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BotSeat {
    pub id: BotId,
    pub name: String,
    pub team: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BotAction {
    Drive(DriveInput),
    AimWorld([f32; 3]),
    AimStrategic { point: [f32; 3], zoom: u8 },
    AimRelative([f32; 3]),
    AimAngles { yaw: f32, pitch: f32 },
    Fire,
    SelectShell(i32),
    QueueShell(i32),
    Reload,
    SetServerGunMarker(bool),
    LeaveBattle,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DriveInput {
    pub throttle: Throttle,
    pub steering: Steering,
    pub speed: DriveSpeed,
    pub brake: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Throttle {
    #[default]
    Neutral,
    Forward,
    Reverse,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Steering {
    #[default]
    Straight,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DriveSpeed {
    #[default]
    Full,
    Half,
    Quarter,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BotCommand {
    /// Strictly increasing within this attachment. Gaps are allowed.
    pub request_id: u64,
    pub action: BotAction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BotRoundPhase {
    Loading,
    Countdown,
    Active,
    Finished,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BotSnapshot {
    pub battle_id: u32,
    pub bot_id: BotId,
    pub map_id: i32,
    pub destroyed_fragments: Vec<BotDestroyedFragment>,
    pub state: BotState,
    pub poses: BotPoses,
    pub loadout: BotLoadout,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BotLoadout {
    pub vehicle_type_id: Option<i64>,
    pub fittings: wot_shared_kernel::BattleFittings,
    pub outfit: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BotRosterEntry {
    pub vehicle: u32,
    pub vehicle_type_id: Option<i64>,
    pub name: String,
    pub team: u8,
    pub ready: bool,
    pub destroyed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BotShells {
    pub shell: i32,
    pub remaining: u16,
    pub loaded: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BotVehicleContact {
    pub appearance: Option<wot_resources::catalog::VehicleAppearance>,
    pub vehicle: u32,
    pub health: i16,
    pub broken_tracks: [bool; 2],
    pub on_fire: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BotMinimapContact {
    pub vehicle: u32,
    pub x_metres: i16,
    pub z_metres: i16,
    pub health: i16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BotState {
    pub phase: BotRoundPhase,
    /// Countdown or battle deadline on the arena clock, in milliseconds.
    pub phase_ends_at_ms: Option<u64>,
    pub roster: Vec<BotRosterEntry>,
    pub own: BotOwnVehicle,
    /// Full sets. A vehicle disappearing from both sets means contact was lost.
    pub visible: Vec<BotVehicleContact>,
    pub minimap: Vec<BotMinimapContact>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BotOwnVehicle {
    pub health: i16,
    pub max_health: i16,
    pub shells: Vec<BotShells>,
    pub selected_shell: i32,
    pub queued_shell: i32,
    pub reload_ends_at_ms: [Option<u64>; 2],
    pub broken_tracks: [bool; 2],
    pub device_repairs_end_at_ms: [Option<u64>; 4],
    pub on_fire: bool,
    pub stunned: bool,
    pub overturn: BotOverturnStatus,
    pub drown_warning: Option<BotDrownWarning>,
    pub gun_locked: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BotDrownWarning {
    Caution,
    Danger { ends_at_ms: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BotOverturnStatus {
    Safe,
    OnSide { ends_at_ms: Option<u64> },
    Countdown { ends_at_ms: u64 },
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BotPose {
    pub vehicle: u32,
    pub position: [f32; 3],
    pub roll: f32,
    pub pitch: f32,
    pub yaw: f32,
    pub gun_yaw: f32,
    pub gun_pitch: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BotGunMarker {
    pub origin: [f32; 3],
    pub direction: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BotTrackMotion {
    pub speeds_mps: [f32; 2],
    pub relative_rpm: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BotPoses {
    pub tick: u32,
    pub own: BotPose,
    pub own_track_motion: Option<BotTrackMotion>,
    pub own_engine_gear: Option<u8>,
    pub own_fixed_aim: Option<[f32; 2]>,
    pub visible: Vec<BotPose>,
    pub gun_marker: Option<BotGunMarker>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BotDevice {
    LeftTrack,
    RightTrack,
    Engine,
    FuelTank,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BotDeviceChange {
    Damaged,
    Broken,
    RepairedCritical,
    Repaired,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BotCombatEvent {
    SixthSense,
    FirstSpot {
        vehicle: u32,
    },
    SpottingAssist {
        vehicle: u32,
        damage: u16,
    },
    ShotFired {
        vehicle: u32,
    },
    HealthChanged {
        vehicle: u32,
        previous: i16,
        health: i16,
        attacker: Option<u32>,
        reason: u8,
    },
    DeviceChanged {
        device: BotDevice,
        change: BotDeviceChange,
        attacker: Option<u32>,
    },
    HitDirection {
        yaw: f32,
        attacker: Option<u32>,
        damage: u16,
        criticals: u32,
        blocked: bool,
        explosive: bool,
        victim: u32,
    },
    Tracer {
        shooter: u32,
        start: [f32; 3],
        direction: [f32; 3],
    },
    EnemyArtilleryImpact {
        x_metres: i16,
        z_metres: i16,
    },
    CriticalHit {
        vehicle: u32,
        criticals: u8,
        received: bool,
        reason: u8,
    },
    ShotResult {
        vehicle: u32,
        hit_flags: u32,
    },
    Damage {
        vehicle: u32,
        damage: u16,
        count: u16,
        received: bool,
        reason: u8,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BotDestroyedFragment {
    pub native: u32,
    pub part: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BotEvent {
    Snapshot(Box<BotSnapshot>),
    /// Outcomes are gameplay codes, including `stale_request` for repeated IDs.
    CommandResult {
        request_id: u64,
        tick: u32,
        outcome: &'static str,
    },
    State {
        tick: u32,
        state: Box<BotState>,
    },
    SceneryChanged {
        tick: u32,
        fragments: Vec<BotDestroyedFragment>,
    },
    /// Superseded pose frames may be coalesced.
    Poses(BotPoses),
    Combat {
        tick: u32,
        event: BotCombatEvent,
    },
    BattleEnded {
        tick: u32,
        winner_team: i8,
        reason: u8,
    },
}
