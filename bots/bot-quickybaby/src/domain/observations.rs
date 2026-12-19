use glam::{EulerRot, Quat, Vec2, Vec3};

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
    pub destroyed: bool,
    pub observer: bool,
}

#[derive(Default)]
pub(crate) struct Contact {
    pub appearance: Option<wot_resources::catalog::VehicleAppearance>,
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
    pub gun_locked: bool,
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
    pub motion: Option<ObservedMotion>,
    pub aim_fixed: bool,
}

#[derive(Default)]
pub(crate) struct ObservedMotion {
    pub speed_mps: f32,
    pub turn_radians_per_second: f32,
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
    pub armor: Option<std::sync::Arc<dyn super::armor::EstimateArmor>>,
}

impl Pose {
    pub(crate) fn gun_camera_point(&self, loadout: &Loadout) -> Option<Vec3> {
        const LOOK_AHEAD_METRES: f32 = 100.0;
        let origin = self.muzzle(loadout.gun_pivot?, loadout.shot_position?, self.gun_yaw)?;
        let direction = self.hull_rotation()
            * Quat::from_rotation_y(self.gun_yaw)
            * Quat::from_rotation_x(self.gun_pitch)
            * Vec3::Z;
        let point = origin + direction * LOOK_AHEAD_METRES;
        point.is_finite().then_some(point)
    }

    pub(crate) fn hull_rotation(&self) -> Quat {
        Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, self.roll)
    }

    pub(super) fn muzzle(&self, pivot: Vec3, shot: Vec3, turret_yaw: f32) -> Option<Vec3> {
        Some(
            self.position?
                + self.hull_rotation() * (pivot + Quat::from_rotation_y(turret_yaw) * shot),
        )
    }
}

#[derive(Clone, Default)]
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

impl Loadout {
    pub fn stocked_count(&self, available: &[i32]) -> usize {
        self.shell_ranges
            .iter()
            .filter(|round| available.contains(&round.shell))
            .count()
    }
}

#[derive(Clone)]
pub(crate) struct ShotOption {
    pub point: Vec3,
    pub shell: i32,
    pub penetration_chance: Option<f32>,
    pub effective_armor_mm: f32,
    pub covered_penetration_chance: Vec<Option<f32>>,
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

#[derive(Clone, Default)]
pub(crate) struct ShellRange {
    pub family: ShellFamily,
    pub penetration_mm: [f32; 2],
    pub penetration_spread: Option<f32>,
    pub uniform_penetration: bool,
    pub ricochet_cos: f32,
    pub obstacle_damage_hp: u32,
    pub obstacle_penetration: bool,
    pub obstacle_penetration_loss_mm: f32,
    pub max_obstacle_health_hp: f32,
    pub shell: i32,
    pub metres: f32,
    pub speed_mps: f32,
    pub gravity_mps2: f32,
}

#[derive(Clone)]
pub(crate) struct PitchLimit {
    pub yaw_fraction: f32,
    pub radians: f32,
}
