use glam::{Vec2, Vec3};

#[derive(Default)]
pub(crate) struct State {
    pub active: bool,
    pub roster: Vec<RosterEntry>,
    pub own: Option<OwnVehicle>,
    pub visible: Vec<Contact>,
    pub minimap: Vec<MinimapContact>,
}

pub(crate) struct RosterEntry {
    pub vehicle: u32,
    pub team: u32,
    pub ready: bool,
    pub observer: bool,
}

#[derive(Default)]
pub(crate) struct Contact {
    pub immobilized: bool,
    pub vehicle: u32,
    pub health: i32,
}

pub(crate) struct MinimapContact {
    pub vehicle: u32,
    pub health: i32,
    pub position: Vec2,
}

pub(crate) struct OwnVehicle {
    pub health: i32,
    pub selected_shell: i32,
    pub available_shells: Vec<i32>,
    pub loaded_shells: Vec<i32>,
    pub reload_ends_at_ms: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Poses {
    pub teammates: super::TeamView,
    pub tick: u32,
    pub own: Option<Pose>,
    pub visible: Vec<Pose>,
    pub own_speed_mps: f32,
    pub own_turn_radians_per_second: f32,
    pub own_tipped: bool,
    pub own_shot_origin: Option<Vec3>,
}

#[derive(Default)]
pub(crate) struct Pose {
    pub track_half_width: f32,
    pub vehicle: u32,
    pub position: Option<Vec3>,
    pub roll: f32,
    pub pitch: f32,
    pub yaw: f32,
    pub gun_yaw: f32,
    pub gun_pitch: f32,
    pub aim_points: Vec<Vec3>,
    pub shot_options: Vec<ShotOption>,
    pub shot_options_evaluated: bool,
}

#[derive(Default)]
pub(crate) struct Loadout {
    pub artillery: bool,
    pub gun_yaw_limits: Option<(f32, f32)>,
    pub shell_ranges: Vec<ShellRange>,
    pub gun_min_pitch: Vec<PitchLimit>,
    pub gun_max_pitch: Vec<PitchLimit>,
    pub gun_pivot: Option<Vec3>,
    pub shot_position: Option<Vec3>,
    pub track_half_width: f32,
}

pub(crate) struct ShotOption {
    pub point: Vec3,
    pub shell: i32,
    pub penetration_chance: f32,
    pub covered_penetration_chance: Vec<f32>,
    pub track: bool,
    pub hull: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ShellFamily {
    #[default]
    Unknown,
    Ap,
    Heat,
    He,
}

#[derive(Default)]
pub(crate) struct ShellRange {
    pub family: ShellFamily,
    pub penetration_mm: [f32; 2],
    pub obstacle_damage_hp: u32,
    pub obstacle_penetration: bool,
    pub obstacle_penetration_loss_mm: f32,
    pub shell: i32,
    pub metres: f32,
    pub speed_mps: f32,
    pub gravity_mps2: f32,
}

pub(crate) struct PitchLimit {
    pub yaw_fraction: f32,
    pub radians: f32,
}
