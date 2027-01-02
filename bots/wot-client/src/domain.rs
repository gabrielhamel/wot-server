use glam::Vec3;
pub use wot_mercury::mercury::app::{entity::Bytes as MessengerBytes, messenger::MessengerArgs};
pub use wot_resources::catalog::VehicleAppearance;
pub use wot_shared_kernel::ArenaSeason;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Seat {
    pub battle_id: u32,
    pub bot_id: u32,
}

#[derive(Debug)]
pub struct Event {
    pub seat: Seat,
    pub message: Message,
}

#[derive(Debug)]
pub enum Message {
    BattleStarted(BattleStarted),
    StateChanged(StateChanged),
    Poses(Poses),
    SceneryChanged(SceneryChanged),
    Fired,
    BattleEnded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChatChannel {
    Team,
    Global,
    TacticalUnit,
}

/// Engine elements that BaseApp currently consumes without a gameplay handler.
/// They are emitted only when explicitly supplied by a controller.
#[derive(Clone, Debug)]
pub enum EngineElement {
    PingDatacenter([u8; 10]),
    AvatarUpdateImplicit([u8; 17]),
    AvatarUpdateExplicit([u8; 22]),
    AckPhysicsCorrection,
    RequestEntityUpdate(Vec<u8>),
    NrlMsgToCell(Vec<u8>),
    AvatarUpdateWardImplicit([u8; 20]),
    AvatarUpdateWardExplicit([u8; 29]),
    AckWardPhysicsCorrection([u8; 4]),
    RestoreClientAck([u8; 4]),
    SendToCell,
}

/// Ordered commands sharing one session key and one delivery mode.
/// Construct with `Action::bundle` to enforce Mercury's element limit.
#[derive(Clone, Debug)]
pub struct CommandBundle {
    pub(crate) commands: Vec<Action>,
    pub(crate) reliable: bool,
}

#[derive(Clone, Debug)]
pub enum Action {
    Bundle(CommandBundle),
    Engine(EngineElement),
    Drive(Drive),
    /// Preserve simultaneous key presses from a native input sample.
    DriveFlags(DriveFlags),
    SelectShell(i32),
    QueueShell(i32),
    Reload,
    ChangeSetting {
        setting: u8,
        value: i32,
    },
    ServerMarker(bool),
    KillCamSimulationData(bool),
    ConfirmVehicleSeason {
        request: i16,
        vehicle_type_id: i64,
        season: ArenaSeason,
    },
    Fire,
    AutoAim {
        target: u32,
        magnetic: bool,
    },
    AimWorld(Vec3),
    AimRelative(Vec3),
    AimAngles {
        yaw: f32,
        pitch: f32,
    },
    AimStrategic {
        point: Vec3,
        zoom: u8,
    },
    AimVehicleRelative(Vec3),
    AimVehicleAngles {
        yaw: f32,
        pitch: f32,
    },
    RemoteCamera {
        point: Vec3,
        zoom: u8,
        mode: u8,
    },
    /// Camera sample with an explicit server clock in seconds, independent of gun tracking.
    RemoteCameraAt {
        time: f64,
        point: Vec3,
        zoom: u8,
        mode: u8,
    },
    Spectate {
        vehicle: u32,
        fixed_viewpoint: bool,
    },
    BindVehicle(Option<u32>),
    /// Avatar.moveTo for a detached observer or a live artillery driver.
    MoveObserverCamera(Vec3),
    ObserverFirstPerson {
        vehicle: u32,
        enabled: bool,
    },
    Messenger {
        action: i16,
        request: u16,
        args: Box<MessengerArgs>,
    },
    Leave,
}

/// The seven movement bits accepted by the battle server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DriveFlags(u8);

impl DriveFlags {
    pub fn new(bits: u8) -> Option<Self> {
        (bits & 0x80 == 0).then_some(Self(bits))
    }

    pub fn bits(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Drive {
    pub throttle: Throttle,
    pub steering: Steering,
    pub speed: DriveSpeed,
    pub brake: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub enum Throttle {
    #[default]
    Neutral,
    Forward,
    Reverse,
}
#[derive(Clone, Copy, Debug, Default)]
pub enum Steering {
    #[default]
    Straight,
    Left,
    Right,
}
#[derive(Clone, Copy, Debug, Default)]
pub enum DriveSpeed {
    #[default]
    Full,
    Half,
    Quarter,
}

#[derive(Clone, Debug, Default)]
pub struct BattleStarted {
    pub map_id: i32,
    pub loadout: Option<Loadout>,
    pub state: Option<State>,
    pub poses: Option<Poses>,
    pub destroyed_fragments: Vec<DestroyedFragment>,
}
#[derive(Clone, Debug, Default)]
pub struct StateChanged {
    pub tick: u32,
    pub state: Option<State>,
}
#[derive(Clone, Debug, Default)]
pub struct SceneryChanged {
    pub tick: u32,
    pub fragments: Vec<DestroyedFragment>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DestroyedFragment {
    pub native: u32,
    pub part: u32,
}
#[derive(Clone, Debug, Default)]
pub struct Loadout {
    pub vehicle_type_id: Option<i64>,
    pub fittings: Option<InstalledFittings>,
}
#[derive(Clone, Debug, Default)]
pub struct InstalledFittings {
    pub chassis: Option<i32>,
    pub turret: Option<i32>,
    pub gun: Option<i32>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoundPhase {
    #[default]
    Loading,
    Countdown,
    Active,
    Finished,
}
/// Arena time is expressed in server seconds, independently of local latency.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeriodClock {
    pub ends_at_seconds: f64,
    pub duration_seconds: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoundResult {
    pub winner: i8,
    pub reason: u8,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub phase: RoundPhase,
    pub clock: Option<PeriodClock>,
    pub result: Option<RoundResult>,
    pub roster: Vec<RosterEntry>,
    pub own: Option<OwnVehicle>,
    pub visible: Vec<VehicleContact>,
    pub minimap: Vec<MinimapContact>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RosterEntry {
    pub vehicle: u32,
    pub vehicle_type_id: Option<i64>,
    pub name: String,
    pub team: u32,
    pub ready: bool,
    pub destroyed: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OwnVehicle {
    pub gun_locked: bool,
    pub health: i32,
    pub selected_shell: i32,
    pub shells: Vec<Shells>,
    /// Gun cooldown followed by magazine refill when timer data is available.
    pub reload_timers: Vec<Timer>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shells {
    pub shell: i32,
    pub remaining: u32,
    pub loaded: u32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Timer {
    pub ends_at_ms: Option<u64>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VehicleContact {
    pub vehicle: u32,
    pub health: i32,
    pub appearance: Option<VehicleAppearance>,
    pub broken_tracks: Vec<bool>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MinimapContact {
    pub vehicle: u32,
    pub x_metres: i32,
    pub z_metres: i32,
    pub health: i32,
}
#[derive(Clone, Debug, Default)]
pub struct Poses {
    pub tick: u32,
    pub own: Option<Pose>,
    pub visible: Vec<Pose>,
    pub own_fixed_aim: Option<Angles>,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Angles {
    pub yaw: f32,
    pub pitch: f32,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Pose {
    pub vehicle: u32,
    pub position: Option<Vector3>,
    pub roll: f32,
    pub pitch: f32,
    pub yaw: f32,
    pub gun_yaw: f32,
    pub gun_pitch: f32,
}
pub type Vector3 = Vec3;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movement_preserves_all_seven_bits_and_rejects_the_reserved_bit() {
        for bits in 0..=127 {
            assert_eq!(DriveFlags::new(bits).map(DriveFlags::bits), Some(bits));
            assert_eq!(DriveFlags::new(bits | 0x80), None);
        }
    }
}
