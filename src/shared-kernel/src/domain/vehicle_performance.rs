use glam::Vec3;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Debug)]
pub struct VehiclePerformance {
    pub artillery: bool,
    pub forward_speed: f32,
    pub reverse_speed: f32,
    pub hull_traverse: f32,
    pub mobility: Mobility,
    pub ramming: RammingModifiers,
    pub turret_pivot: Option<Vec3>,
    pub turret_bounds: Option<[Vec3; 2]>,
    pub gun: GunPerformance,
    pub armor: [Option<MountedArmor>; 4],
    pub device_health: BTreeMap<Device, DeviceHealth>,
    pub crew_hit_chance_factor: f32,
    /// Hitbox material IDs of crew seats performing the gunner role.
    pub gunner_materials: Vec<u32>,
    pub spotting: Option<VehicleSpotting>,
    pub spotting_crew: Option<Arc<super::spotting_crew::SpottingCrew>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RammingModifiers {
    pub damage_dealt_factor: f32,
    pub damage_received_factor: f32,
    pub suspension_damage_received_factor: f32,
    pub armor_protection_factor: f32,
}

impl Default for RammingModifiers {
    fn default() -> Self {
        Self {
            damage_dealt_factor: 1.0,
            damage_received_factor: 1.0,
            suspension_damage_received_factor: 1.0,
            armor_protection_factor: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct VehicleSpotting {
    pub modifiers: SpottingModifiers,
    pub view_range: f32,
    pub radio_range: f32,
    pub still_concealment: f32,
    pub moving_concealment: f32,
    pub firing_multiplier: f32,
    pub hull_bounds: [Vec3; 2],
    pub hull_offset: Vec3,
    pub turret_offset: Vec3,
    pub turret_top: f32,
    pub gun_mount: Vec3,
}

/// Resource and loadout contributions used by the battle visibility calculation.
#[derive(Clone, Copy, Debug)]
pub struct SpottingModifiers {
    pub moving_target_factor: f32,
    pub foliage_factor: f32,
    pub enemy_spotted_seconds: f32,
    pub threat_search_view_bonus: f32,
    pub designated_target_seconds: f32,
    pub own_spotted_seconds: f32,
    pub sixth_sense_seconds: f32,
    pub fire_penalty: f32,
    pub commander_material: Option<u32>,
    pub recon_damage_mitigation: f32,
    pub stationary_view_range: f32,
    pub binocular_delay_seconds: f32,
    pub camouflage_net_bonus: f32,
    pub net_delay_seconds: f32,
    pub static_concealment_bonus: f32,
    pub seasonal_camouflage: [f32; 3],
}

impl Default for SpottingModifiers {
    fn default() -> Self {
        Self {
            moving_target_factor: 1.0,
            foliage_factor: 1.0,
            enemy_spotted_seconds: 0.0,
            threat_search_view_bonus: 0.0,
            designated_target_seconds: 0.0,
            own_spotted_seconds: 0.0,
            sixth_sense_seconds: 0.0,
            fire_penalty: 0.0,
            commander_material: None,
            recon_damage_mitigation: 0.0,
            stationary_view_range: 0.0,
            binocular_delay_seconds: 0.0,
            camouflage_net_bonus: 0.0,
            net_delay_seconds: 0.0,
            static_concealment_bonus: 0.0,
            seasonal_camouflage: [0.0; 3],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Mobility {
    pub rotation_is_still: bool,
    pub hydraulic_siege: Option<HydraulicSiege>,
    pub mass_kg: f32,
    pub power_per_kg: f32,
    /// Shot dispersion factor per metre/second of hull speed.
    pub dispersion_movement: f32,
    /// Shot dispersion factor per radian/second of hull traverse.
    pub dispersion_rotation: f32,
    pub terrain_resistance: [f32; 3],
    pub turning_resistance: f32,
    pub rolling_friction: [f32; 3],
    pub track_half_width: f32,
    pub track_half_length: f32,
    pub track_damage: Option<TrackDamageProfile>,
    pub collision_bounds: Option<[Vec3; 2]>,
    pub wheels: Vec<Wheel>,
    pub turns_in_place: bool,
    pub rotation_around_center: bool,
    pub track_lock: bool,
    pub traverse_limit: Option<f32>,
    pub max_climb_angle: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
pub struct HydraulicSiege {
    pub enter_seconds: f32,
    pub exit_seconds: f32,
    pub damaged_engine_factor: f32,
    /// Difference between siege and travel speed limits in metres per second.
    pub speed_delta: [f32; 2],
}

impl Default for Mobility {
    fn default() -> Self {
        Self {
            rotation_is_still: false,
            hydraulic_siege: None,
            mass_kg: 30_000.0,
            power_per_kg: 14.0,
            dispersion_movement: 0.0,
            dispersion_rotation: 0.0,
            terrain_resistance: [1.0, 1.3, 2.0],
            turning_resistance: 1.0,
            rolling_friction: [0.045, 0.065, 0.105],
            track_half_width: 1.25,
            track_half_length: 2.5,
            track_damage: None,
            collision_bounds: None,
            wheels: Vec::new(),
            turns_in_place: true,
            rotation_around_center: true,
            track_lock: false,
            traverse_limit: None,
            max_climb_angle: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TrackDamageProfile {
    pub protected_z: [f32; 2],
    pub bulk_health_factor: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Wheel {
    pub center: Vec3,
    pub dimensions: Option<WheelDimensions>,
    pub steering_limit: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
pub struct WheelDimensions {
    pub radius: f32,
    pub width: f32,
}

#[derive(Clone, Debug)]
pub struct GunPerformance {
    pub turret_traverse: f32,
    pub gun_traverse: f32,
    pub yaw_limits: Option<[f32; 2]>,
    pub min_pitch: Vec<(f32, f32)>,
    pub max_pitch: Vec<(f32, f32)>,
    pub aiming_time: f32,
    pub base_dispersion_angle: Option<f32>,
    pub dispersion_multiplier: f32,
    pub dispersion_additive_multiplier: f32,
    /// Shot dispersion factor per radian/second of turret traverse.
    pub dispersion_turret_rotation: f32,
    pub dispersion_after_shot: f32,
    pub dispersion_while_damaged: f32,
    pub shot_position: Option<Vec3>,
    pub barrel_tip_z: Option<f32>,
    pub overturned_shot_interval_factor: f32,
    pub loading: GunLoading,
    pub shell_damage: BTreeMap<i32, u16>,
    pub shell_ranges: BTreeMap<i32, f32>,
    pub shell_effects: BTreeMap<i32, ShellEffects>,
    pub shell_ballistics: BTreeMap<i32, ShellBallistics>,
}

#[derive(Clone, Debug)]
pub struct GunLoading {
    pub capacity: u16,
    pub reload_time: f32,
    pub intra_clip_time: f32,
    pub forced_reload_time: f32,
    pub autoreload_times: Vec<f32>,
}

#[derive(Clone, Copy, Debug)]
pub struct ShellEffects {
    pub kind: u8,
    pub damage_log_type: Option<u8>,
    pub premium: bool,
    pub caliber_mm: f32,
    pub legacy_index: u8,
    pub prefab_index: u8,
    pub pierced_sticker: Option<u8>,
    pub resisted_sticker: Option<u8>,
}

impl Default for ShellEffects {
    fn default() -> Self {
        Self {
            kind: 2,
            damage_log_type: None,
            premium: false,
            caliber_mm: 45.0,
            legacy_index: 0,
            prefab_index: 0,
            pierced_sticker: None,
            resisted_sticker: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct MountedArmor {
    pub offset: Vec3,
    pub mesh: Arc<ArmorMesh>,
}

#[derive(Debug)]
pub struct ArmorMesh {
    pub bounds: [Vec3; 2],
    pub triangles: Vec<ArmorTriangle>,
    pub engine_compartment: Option<EngineCompartment>,
}

#[derive(Clone, Copy, Debug)]
pub struct EngineCompartment {
    pub exhaust_z: f32,
    pub device: ArmorDevice,
    pub material: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct ArmorTriangle {
    pub vertices: [Vec3; 3],
    pub material: u32,
    pub plate: ArmorPlate,
}

#[derive(Clone, Copy, Debug)]
pub struct ArmorPlate {
    pub thickness_mm: f32,
    pub uses_spall_liner: bool,
    pub damage_factor: f32,
    pub angled: bool,
    pub ricochets: bool,
    pub caliber_ricochet: bool,
    pub caliber_normalization: bool,
    pub once: bool,
    pub device: Option<ArmorDevice>,
}

impl ArmorPlate {
    pub fn effective_thickness_mm(self, incidence_cos: f32, normalization: f32) -> f32 {
        let cosine = if self.angled { incidence_cos } else { 1.0 };
        let angle = (cosine.clamp(0.0, 1.0).acos() - normalization).max(0.0);
        self.thickness_mm / angle.cos().max(0.00001)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum ShellKind {
    ArmorPiercing,
    HollowCharge {
        jet_loss_per_metre: f32,
    },
    HighExplosive {
        shield_penetration: bool,
        obstacle_penetration: bool,
    },
    Other,
}

/// Stock collision material kinds occupy the byte range, including wheel kind 254.
#[derive(Clone, Copy, Debug, Default)]
pub struct MaterialMask([u64; 4]);

impl MaterialMask {
    pub fn insert(&mut self, material: u8) {
        self.0[usize::from(material / 64)] |= 1_u64 << (material % 64);
    }

    pub fn contains(self, material: u32) -> bool {
        self.0
            .get((material / 64) as usize)
            .is_some_and(|bits| bits & (1_u64 << (material % 64)) != 0)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ShellDeviceProtection {
    pub direct: MaterialMask,
    pub indirect: MaterialMask,
}

#[derive(Clone, Copy, Debug)]
pub struct ShellBallistics {
    pub kind: ShellKind,
    pub device_protection: ShellDeviceProtection,
    pub caliber_mm: f32,
    pub penetration_mm: [f32; 2],
    pub penetration_randomization: f32,
    pub damage_randomization: f32,
    pub uniform_penetration: bool,
    pub uniform_damage: bool,
    pub far_damage: f32,
    pub damage_limited_range: f32,
    pub device_damage: [f32; 2],
    pub explosive: Option<ExplosiveShell>,
    pub speed: f32,
    pub gravity: f32,
    pub normalization: f32,
    pub ricochet_cos: f32,
    pub trace_ricochet: bool,
    pub obstacle_damage: Option<f32>,
    pub obstacle_penetration_loss: Option<f32>,
}

/// Maximum number of scenery fragments a game projectile may pass through.
pub const MAX_OBSTACLES_PIERCED: u8 = 8;

impl ShellBallistics {
    pub fn obstacle_damage_hp(self, nominal_damage: u16) -> u32 {
        self.obstacle_damage.unwrap_or(f32::from(nominal_damage)) as u32
    }

    pub fn penetrates_obstacles(self) -> bool {
        matches!(
            self.kind,
            ShellKind::ArmorPiercing
                | ShellKind::HighExplosive {
                    obstacle_penetration: true,
                    ..
                }
        )
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ExplosiveShell {
    pub explosion_radius: f32,
    pub scenery_radius: f32,
    pub artillery_radius: f32,
    pub splash_factor: f32,
    pub edge_factor: f32,
    pub armor_absorption: f32,
    pub fragment_damage: [f32; 2],
    pub fragment_absorption: f32,
    pub spall_damage: [f32; 2],
    pub spall_radius: f32,
    pub spall_cone_cos: f32,
    pub piercing_spalls: bool,
    pub spall_device_damage: [f32; 2],
    pub stun: Option<ShellStun>,
}

#[derive(Clone, Copy, Debug)]
pub struct ShellStun {
    pub radius: f32,
    pub duration: f32,
    pub guaranteed: f32,
    pub damage_coefficient: f32,
    pub minimum: f32,
    pub turret_traverse: f32,
    pub view_range: f32,
    pub guaranteed_effect: f32,
    pub damage_effect_coefficient: f32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Device {
    TrackLeft,
    TrackRight,
    Wheel,
    Engine,
    Fuel,
    AmmoRack,
    Gun,
    Turret,
    Optics,
    Radio,
    Crew(u32),
}

#[derive(Clone, Copy, Debug)]
pub struct ArmorDevice {
    pub device: Device,
    pub can_ignite_engine: bool,
    pub projectile_chance: f32,
    pub explosion_chance: f32,
    pub health: Option<DeviceHealth>,
}

#[derive(Clone, Copy, Debug)]
pub struct DeviceHealth {
    pub maximum: u16,
    pub repaired: u16,
    pub repair_seconds: f32,
    pub fire_chance: f32,
}

/// Default distance anchors from the client's common shell helpers.
pub fn shell_value_at_distance([near, far]: [f32; 2], metres: f32) -> f32 {
    (near + (far - near) * ((metres - 50.0).max(0.0) / 450.0)).max(0.0)
}

pub fn shell_zero_distance([near, far]: [f32; 2]) -> f32 {
    if far < near {
        50.0 + 450.0 * near / (near - far)
    } else {
        f32::INFINITY
    }
}
