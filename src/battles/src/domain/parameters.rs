use super::devices::DEVICE_STRIKE_CAPACITY;
use serde::Serialize;
use std::{collections::BTreeMap, f32::consts::PI, time::Duration};

pub const TICK: Duration = Duration::from_millis(100);
pub(super) const MAX_ARENA_SECONDS: u64 = u32::MAX as u64 * TICK.as_millis() as u64 / 1000;
// Greatest finite f32 whose square is also finite.
const MAX_SQUARED_DISTANCE_METRES: f32 = f32::from_bits(0x5f7f_ffff);
pub(crate) const PHYSICS_HZ: u32 = 60;
pub(crate) const PHYSICS_STEP_SECONDS: f32 = 1.0 / PHYSICS_HZ as f32;
pub(crate) const MIN_COLLIDER_HALF_EXTENT: f32 = 0.001;
// Preserve the minimum collider scale in a single-precision coordinate.
pub(crate) const MAX_PHYSICS_DISTANCE: f32 = MIN_COLLIDER_HALF_EXTENT / f32::EPSILON;
pub(crate) const MAX_LINEAR_SPEED: f32 = MAX_PHYSICS_DISTANCE / PHYSICS_STEP_SECONDS;
pub(crate) const MAX_ANGULAR_SPEED: f32 = PI / PHYSICS_STEP_SECONDS;
pub(crate) const MAX_GRAVITY: f32 = MAX_LINEAR_SPEED / PHYSICS_STEP_SECONDS;
pub(crate) const MAX_RELATIVE_ENGINE_RPM: f32 = 1.2;
// Keep linear momentum at the solver's speed limit within a finite squared norm.
pub(super) const MAX_VEHICLE_MASS_KG: f32 = MAX_SQUARED_DISTANCE_METRES / MAX_LINEAR_SPEED;
// Keep the mass-to-volume ratio normal at the largest fallback cuboid.
pub(super) const MIN_VEHICLE_MASS_KG: f32 =
    f32::MIN_POSITIVE * 8.0 * MAX_PHYSICS_DISTANCE * MAX_PHYSICS_DISTANCE * MAX_PHYSICS_DISTANCE;
const MIN_POSITIVE_RESPONSE_SECONDS: f32 = f32::from_bits(1);
const MAX_FLIGHT_SEGMENTS: usize = 640;
const MAX_NORMAL_ROLL_SAMPLES: usize = 12;
const MAX_TRACK_BASE_REPAIR_SECONDS: f64 = 120.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpottingSystem {
    Arcade,
    EveryoneVisible,
}

impl SpottingSystem {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Arcade => "arcade",
            Self::EveryoneVisible => "everyone_visible",
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "control", rename_all = "snake_case")]
enum ParameterControl {
    Number,
    Switch,
    Select { options: &'static [ParameterOption] },
}

#[derive(Serialize)]
struct ParameterOption {
    value: u8,
    label: &'static str,
    disabled: bool,
}

const SPOTTING_OPTIONS: &[ParameterOption] = &[
    ParameterOption {
        value: 0,
        label: "Arcade",
        disabled: false,
    },
    ParameterOption {
        value: 1,
        label: "Everyone visible",
        disabled: false,
    },
    ParameterOption {
        value: 2,
        label: "Fog of war (not implemented)",
        disabled: true,
    },
];

#[derive(Serialize)]
pub struct BattleParameterDefinition {
    pub key: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub default: f64,
    pub min: f64,
    pub max: f64,
    pub integer: bool,
    #[serde(flatten)]
    control: ParameterControl,
}

#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("{message}")]
pub struct InvalidBattleParameters {
    pub fields: &'static [&'static str],
    message: &'static str,
}

impl InvalidBattleParameters {
    pub const ROUND_LENGTH: Self = Self {
        fields: &[
            "duration_seconds",
            "load_timeout_seconds",
            "countdown_seconds",
            "results_seconds",
        ],
        message: "Shorten the battle duration or its loading, countdown or results phases.",
    };
}

macro_rules! parameter_control {
    () => {
        ParameterControl::Number
    };
    ($control:expr) => {
        $control
    };
}

macro_rules! parameter_value {
    ($value:expr, bool) => {
        $value != 0.0
    };
    ($value:expr, SpottingSystem) => {
        if $value == 0.0 {
            SpottingSystem::Arcade
        } else {
            SpottingSystem::EveryoneVisible
        }
    };
    ($value:expr, $kind:ident) => {
        $value as $kind
    };
}

macro_rules! battle_parameters {
    ($($group:literal { $($field:ident: $kind:ident = $default:literal, $min:expr, $max:expr, $integer:literal, $label:literal $(, $control:expr)?;)* })*) => {
        #[derive(Clone, Copy, Debug)]
        pub struct BattleParameters {
            $($(pub(crate) $field: $kind,)*)*
        }

        impl Default for BattleParameters {
            fn default() -> Self {
                Self { $($($field: parameter_value!($default as f64, $kind),)*)* }
            }
        }

        impl BattleParameters {
            pub fn definitions() -> &'static [BattleParameterDefinition] {
                static DEFINITIONS: &[BattleParameterDefinition] = &[$($(BattleParameterDefinition {
                    key: stringify!($field),
                    label: $label,
                    group: $group,
                    default: $default as f64,
                    min: $min as f64,
                    max: $max as f64,
                    integer: $integer,
                    control: parameter_control!($($control)?),
                },)*)*];
                DEFINITIONS
            }

            pub fn from_overrides(overrides: &BTreeMap<String, f64>) -> Result<Self, InvalidBattleParameters> {
                let mut parameters = Self::default();
                for (key, &value) in overrides {
                    match key.as_str() {
                        $($(stringify!($field) => {
                            if !($min as f64..=$max as f64).contains(&value)
                                || ($integer && value.fract() != 0.0)
                            {
                                return Err(InvalidBattleParameters {
                                    fields: &[stringify!($field)],
                                    message: concat!($label, " is outside its supported range or precision."),
                                });
                            }
                            parameters.$field = parameter_value!(value, $kind);
                        })*)*
                        _ => return Err(InvalidBattleParameters {
                            fields: &[],
                            message: "A battle parameter is unknown.",
                        }),
                    }
                }
                parameters.validate_ordering()?;
                Ok(parameters)
            }
        }
    };
}

impl BattleParameters {
    fn validate_ordering(&self) -> Result<(), InvalidBattleParameters> {
        macro_rules! require_increasing {
            ($lower:ident, $higher:ident, $message:literal) => {
                if self.$lower >= self.$higher {
                    return Err(InvalidBattleParameters {
                        fields: &[stringify!($lower), stringify!($higher)],
                        message: $message,
                    });
                }
            };
        }

        require_increasing!(
            spotting_proximity_metres,
            spotting_near_metres,
            "Proximity spotting range must be less than near spotting range."
        );
        require_increasing!(
            spotting_near_metres,
            spotting_middle_metres,
            "Near spotting range must be less than middle spotting range."
        );
        require_increasing!(
            spotting_middle_metres,
            spotting_max_metres,
            "Middle spotting range must be less than maximum spotting range."
        );
        require_increasing!(
            engine_second_gear_speed_ratio,
            engine_third_gear_speed_ratio,
            "Second gear speed fraction must be less than third gear speed fraction."
        );
        require_increasing!(
            engine_third_gear_speed_ratio,
            engine_fourth_gear_speed_ratio,
            "Third gear speed fraction must be less than fourth gear speed fraction."
        );
        if self.engine_fourth_gear_speed_ratio >= 1.0 {
            return Err(InvalidBattleParameters {
                fields: &["engine_fourth_gear_speed_ratio"],
                message: "Fourth gear speed fraction must be less than one.",
            });
        }
        Ok(())
    }

    pub fn random_battle() -> Self {
        Self {
            countdown_seconds: 30,
            global_chat_enabled: false,
            spotting_system: SpottingSystem::Arcade,
            ..Self::default()
        }
    }

    pub(crate) fn shell_velocity_mps(&self, base: f32) -> f32 {
        // World-point aiming uses the fourth power of the launch speed.
        let max_speed = MAX_SQUARED_DISTANCE_METRES.sqrt() * 0.5;
        (f64::from(base) * f64::from(self.shell_velocity_multiplier)).min(f64::from(max_speed))
            as f32
    }

    pub(crate) fn validate_round_length(
        &self,
        duration: Duration,
    ) -> Result<(), InvalidBattleParameters> {
        let phase_seconds =
            self.load_timeout_seconds + self.countdown_seconds + self.results_seconds;
        if Duration::from_secs(phase_seconds).saturating_add(duration)
            > Duration::from_secs(MAX_ARENA_SECONDS)
        {
            return Err(InvalidBattleParameters::ROUND_LENGTH);
        }
        Ok(())
    }
}

battle_parameters! {
    "Gameplay" {
        spotting_system: SpottingSystem = 0, 0, 1, true, "Spotting system", ParameterControl::Select { options: SPOTTING_OPTIONS };
        horsepower_multiplier: f32 = 1.0, 0.0, f32::MAX, false, "Horsepower multiplier";
        hull_rotation_speed_multiplier: f32 = 1.0, 0.0, f32::MAX, false, "Hull rotation speed multiplier";
        turret_rotation_speed_multiplier: f32 = 1.0, 0.0, f32::MAX, false, "Turret rotation speed multiplier";
        reload_time_multiplier: f32 = 1.0, 0.0, f32::MAX, false, "Reload time multiplier";
        shell_velocity_multiplier: f32 = 1.0, 0.0, f32::MAX, false, "Shell velocity multiplier";
        speed_limit_enabled: bool = 1, 0, 1, true, "Vehicle speed limit", ParameterControl::Switch;
        unlimited_ammo: bool = 0, 0, 1, true, "Unlimited ammo", ParameterControl::Switch;
        max_hp: bool = 0, 0, 1, true, "Max HP", ParameterControl::Switch;
        regeneration: bool = 0, 0, 1, true, "Regeneration", ParameterControl::Switch;
        regeneration_delay_seconds: u64 = 10, 0, MAX_ARENA_SECONDS, true, "Regeneration delay (seconds)";
        weight_multiplier: f32 = 1.0, f32::from_bits(1), f32::MAX, false, "Weight multiplier";
        global_chat_enabled: bool = 1, 0, 1, true, "Allow chat with the enemy team", ParameterControl::Switch;
        friendly_fire: bool = 0, 0, 1, true, "Friendly fire", ParameterControl::Switch;
        combat_rng: bool = 1, 0, 1, true, "Combat RNG", ParameterControl::Switch;
        injured_gunner_efficiency: f32 = 0.57, f32::from_bits(1), f32::MAX, false, "Injured gunner efficiency";
        disable_module_damage: bool = 0, 0, 1, true, "Disable module damage", ParameterControl::Switch;
    }
    "Random Battle rewards" {
        reward_participation_xp: f32 = 100, 0, f32::MAX, false, "Participation XP";
        reward_team_damage_xp: f32 = 0.004, 0, f32::MAX, false, "XP per HP dealt by the team";
        reward_victory_xp: f32 = 80, 0, f32::MAX, false, "Additional XP before victory multiplier";
        reward_win_xp_factor: f32 = 1.5, 0, f32::MAX, false, "Victory XP multiplier";
        reward_survival_xp: f32 = 20, 0, f32::MAX, false, "Survival XP";
        reward_damage_xp: f32 = 0.075, 0, f32::MAX, false, "XP per HP dealt";
        reward_close_xp: f32 = 0.005, 0, f32::MAX, false, "Extra XP per HP dealt at close range";
        reward_tier_bonus: f32 = 0.1, 0, f32::MAX, false, "Extra damage XP fraction per higher target tier";
        reward_assist_xp: f32 = 0.032, 0, f32::MAX, false, "XP per assisted HP";
        reward_kill_xp: f32 = 40, 0, f32::MAX, false, "XP per enemy destroyed";
        reward_critical_xp: f32 = 2, 0, f32::MAX, false, "XP per critical hit";
        reward_spot_xp: f32 = 10, 0, f32::MAX, false, "XP per first detection";
        reward_artillery_spot_factor: f32 = 2, 0, f32::MAX, false, "First detection multiplier for artillery";
        reward_shared_fraction: f32 = 0.5, 0, 1, false, "Damage reward fraction retained on allied spotting";
        reward_participation_credits: f32 = 600, 0, f32::MAX, false, "Participation credits per vehicle tier";
        reward_victory_credits: f32 = 500, 0, f32::MAX, false, "Victory credits per vehicle tier";
        reward_damage_credits: f32 = 7.5, 0, f32::MAX, false, "Credits per HP dealt";
        reward_assist_credits: f32 = 3.5, 0, f32::MAX, false, "Credits per assisted HP";
        reward_spot_credits: f32 = 400, 0, f32::MAX, false, "Credits per first detection";
    }
    "Round timing" {
        load_timeout_seconds: u64 = 60, 0, MAX_ARENA_SECONDS, true, "Loading timeout (seconds)";
        countdown_seconds: u64 = 10, 0, MAX_ARENA_SECONDS, true, "Countdown (seconds)";
        results_seconds: u64 = 6, 0, MAX_ARENA_SECONDS, true, "Results before garage return (seconds)";
    }
    "Battle scores" {
        score_close_range_metres: f32 = 200.0, 0.0, f32::MAX, false, "Maximum close combat distance (metres)";
        score_sniper_range_metres: f32 = 300.0, 0.0, f32::MAX, false, "Minimum sniper damage distance (metres)";
    }
    "Spotting" {
        spotting_proximity_metres: f32 = 50.0, 0.0, MAX_SQUARED_DISTANCE_METRES, false, "Proximity spotting range (metres)";
        spotting_near_metres: f32 = 150.0, 0.0, MAX_SQUARED_DISTANCE_METRES, false, "Near spotting check range (metres)";
        spotting_middle_metres: f32 = 270.0, 0.0, MAX_SQUARED_DISTANCE_METRES, false, "Middle spotting check range (metres)";
        spotting_max_metres: f32 = 445.0, 0.0, MAX_SQUARED_DISTANCE_METRES, false, "Maximum direct spotting range (metres)";
        spotting_proximity_ticks: u32 = 1, 1, u32::MAX, true, "Proximity check interval (100 ms ticks)";
        spotting_near_ticks: u32 = 3, 1, u32::MAX, true, "Near check interval (100 ms ticks)";
        spotting_middle_ticks: u32 = 5, 1, u32::MAX, true, "Middle check interval (100 ms ticks)";
        spotting_far_ticks: u32 = 7, 1, u32::MAX, true, "Far check interval (100 ms ticks)";
        spotting_rest_distance_metres: f32 = 0.02, 0.0, MAX_SQUARED_DISTANCE_METRES, false, "Stationary hull position tolerance (metres)";
        spotting_rest_angle_degrees: f32 = 0.1, 0.0, 180.0, false, "Stationary hull rotation tolerance (degrees)";
        spotting_port_ticks: u32 = 20, 1, u32::MAX, true, "View port alternation interval (100 ms ticks)";
        spotting_designated_target_angle_degrees: f32 = 10.0, 0.0, 180.0, false, "Designated Target maximum angle from gun (degrees)";
        spotting_retention_ticks: u32 = 100, 0, u32::MAX, true, "Spotted retention (100 ms ticks)";
        spotting_threat_search_ticks: u32 = 50, 0, u32::MAX, true, "Threat Search view bonus duration (100 ms ticks)";
        spotting_sixth_sense_ticks: u32 = 30, 0, u32::MAX, true, "Sixth Sense delay (100 ms ticks)";
        spotting_shot_ticks: u32 = 50, 0, u32::MAX, true, "Firing concealment penalty duration (100 ms ticks)";
        spotting_foliage_near_metres: f32 = 15.0, 0.0, MAX_SQUARED_DISTANCE_METRES, false, "Nearby foliage distance (metres)";
        spotting_leafy_cover: f32 = 0.5, 0.0, 1.0, false, "Leafy vegetation concealment";
        spotting_leafless_cover: f32 = 0.25, 0.0, 1.0, false, "Leafless vegetation concealment";
        spotting_foliage_cap: f32 = 0.8, 0.0, 1.0, false, "Maximum vegetation concealment";
        spotting_foliage_shot_fraction: f32 = -1.0, -1.0, 1.0, false, "Nearby foliage retained after firing (negative uses fitted gun)";
        spotting_crown_base_fraction: f32 = 0.4, 0.0, 1.0, false, "High tree crown base (fraction of height)";
        spotting_destroyed_optics_factor: f32 = 0.15, 0.0, 1.0, false, "View range retained with destroyed observation devices";
        spotting_damaged_radio_factor: f32 = 0.5, 0.0, 1.0, false, "Signal range retained with a damaged radio";
        spotting_draw_metres: f32 = 565.0, 0.0, MAX_SQUARED_DISTANCE_METRES, false, "Vehicle draw range (metres)";
    }
    "Vehicle movement" {
        gravity_mps2: f32 = 9.81, -MAX_GRAVITY, MAX_GRAVITY, false, "Gravity (m/s²)";
        coast_deceleration_mps2: f32 = 14.0, 0.0, f32::MAX, false, "Coast deceleration (m/s²)";
        brake_deceleration_mps2: f32 = 24.0, 0.0, f32::MAX, false, "Brake deceleration (m/s²)";
        turn_response_seconds: f32 = 0.2, f32::MIN_POSITIVE, f32::MAX, false, "Turn response (seconds)";
        brake_drift_grip_scale: f32 = 0.35, 0.0, 1.0, false, "Brake drift lateral response multiplier";
        track_lock_min_speed_mps: f32 = 2.0, 0.0, f32::MAX, false, "Track-lock minimum speed (m/s)";
        track_lock_deceleration_mps2: f32 = 6.0, 0.0, f32::MAX, false, "Track-lock deceleration (m/s²)";
        track_lock_response_seconds: f32 = 0.1, f32::MIN_POSITIVE, f32::MAX, false, "Track-lock response (seconds)";
        downhill_speed_limit_ratio: f32 = 1.5, 0.0, f32::MAX, false, "Downhill speed multiplier";
        traction_multiplier: f32 = 1.13, 0.0, f32::MAX, false, "Traction multiplier";
        traction_acceleration_mps2: f32 = 6.0, 0.0, MAX_GRAVITY, false, "Traction acceleration cap (m/s²)";
        half_speed_ratio: f32 = 0.5, 0.0, f32::MAX, false, "Half-speed drive multiplier";
        quarter_speed_ratio: f32 = 0.25, 0.0, f32::MAX, false, "Quarter-speed drive multiplier";
        wheel_turn_creep_mps: f32 = 2.0, 0.0, f32::MAX, false, "Wheeled turning creep speed (m/s)";
        moving_turn_min_speed_mps: f32 = 0.5, 0.0, f32::MAX, false, "Moving turn minimum speed (m/s)";
        moving_turn_multiplier: f32 = 0.85, 0.0, f32::MAX, false, "Moving turn multiplier";
        track_lock_heading_response: f32 = 2.0, 0.0, f32::MAX, false, "Track-lock heading response (per second)";
    }
    "Engine audio" {
        engine_idle_rpm_ratio: f32 = 0.20, 0.0, MAX_RELATIVE_ENGINE_RPM, false, "Idle relative RPM";
        engine_shift_rpm_ratio: f32 = 0.30, 0.0, MAX_RELATIVE_ENGINE_RPM, false, "Relative RPM at start of gear";
        engine_peak_rpm_ratio: f32 = 1.0, 0.0, MAX_RELATIVE_ENGINE_RPM, false, "Relative RPM at end of gear";
        engine_neutral_ratio: f32 = 0.02, 0.0, 1.0, false, "Neutral speed and turn-rate fraction";
        engine_second_gear_speed_ratio: f32 = 0.27, 0.0, 1.0, false, "Second gear speed fraction";
        engine_third_gear_speed_ratio: f32 = 0.52, 0.0, 1.0, false, "Third gear speed fraction";
        engine_fourth_gear_speed_ratio: f32 = 0.80, 0.0, 1.0, false, "Fourth gear speed fraction";
    }
    "Hull physics" {
        track_step_height_scale: f32 = 1.0, 0.0, f32::MAX, false, "Maximum obstacle height (multiple of track or wheel height)";
        fallback_track_height_metres: f32 = 1.0, 2.0 * MIN_COLLIDER_HALF_EXTENT, 2.0 * MAX_PHYSICS_DISTANCE, false, "Fallback track height (metres)";
        suspension_travel_metres: f32 = 0.3, 0.0, MAX_PHYSICS_DISTANCE, false, "Suspension travel (metres)";
        suspension_frequency_hz: f32 = 3.0, 0.0, f32::MAX, false, "Suspension frequency (Hz)";
        suspension_damping_ratio: f32 = 0.8, 0.0, f32::MAX, false, "Suspension damping ratio";
        lateral_grip_response_seconds: f32 = 0.08, MIN_POSITIVE_RESPONSE_SECONDS, f32::MAX, false, "Lateral grip response (seconds)";
    }
    "World contacts" {
        contact_skin_metres: f32 = 0.025, 0.0, MAX_PHYSICS_DISTANCE, false, "Collision clearance (metres)";
        hull_height_metres: f32 = 2.0, 2.0 * MIN_COLLIDER_HALF_EXTENT, 2.0 * MAX_PHYSICS_DISTANCE, false, "Fallback hull height (metres)";
        fallback_hull_half_width_metres: f32 = 1.25, MIN_COLLIDER_HALF_EXTENT, MAX_PHYSICS_DISTANCE, false, "Fallback hull half-width (metres)";
        fallback_hull_half_length_metres: f32 = 2.5, MIN_COLLIDER_HALF_EXTENT, MAX_PHYSICS_DISTANCE, false, "Fallback hull half-length (metres)";
        fallback_mass_kg: f32 = 30_000.0, MIN_VEHICLE_MASS_KG, MAX_VEHICLE_MASS_KG, false, "Fallback vehicle mass (kg)";
        fallback_engine_power_watts: f32 = 300_000.0, 0.0, f32::MAX, false, "Fallback engine power (watts)";
        scenery_push_force_scale: f32 = 0.0002, 0.0, f32::MAX, false, "Scenery push force scale";
        scenery_light_fragile_max_health: u32 = 10, 0, u32::MAX, true, "Maximum durability for drive-through fragile props";
        hard_surface_grip: f32 = 0.58, 0.0, f32::MAX, false, "Hard surface grip";
        medium_surface_grip: f32 = 0.50, 0.0, f32::MAX, false, "Medium surface grip";
        soft_surface_grip: f32 = 0.42, 0.0, f32::MAX, false, "Soft surface grip";
        tip_terrain_roll_radians: f32 = 1.2217304763960306, 0.0, std::f32::consts::PI, false, "Side tilt threshold (radians)";
        overturn_roll_radians: f32 = 2.0943951023931953, 0.0, std::f32::consts::PI, false, "Roof-down tilt threshold (radians)";
        auto_flip_enabled: bool = 1, 0, 1, true, "Automatically right immobilized vehicles", ParameterControl::Switch;
        overturn_destruction_time_seconds: f32 = 30.0, 0.0, MAX_ARENA_SECONDS, false, "Roof-down survival time without auto-flip (seconds)";
        recovery_max_linear_speed_mps: f32 = 1.0, 0.0, MAX_LINEAR_SPEED, false, "Overturned recovery maximum sliding speed (m/s)";
        recovery_max_angular_speed_rad_per_second: f32 = 0.35, 0.0, MAX_ANGULAR_SPEED, false, "Overturned recovery maximum rotation speed (rad/s)";
        settle_time_seconds: f32 = 3.0, 0.0, MAX_ARENA_SECONDS, false, "Overturned settling time (seconds)";
        recovery_time_seconds: f32 = 15.0, 0.0, MAX_ARENA_SECONDS, false, "Overturned recovery time (seconds)";
    }
    "Fall damage" {
        fall_module_damage_multiplier: f32 = 1.0, 0.0, f32::MAX, false, "Fall module damage multiplier";
        fall_crew_injury_threshold_percent: f32 = 25.0, 0.0, f32::MAX, false, "Fall crew injury threshold (% of maximum HP)";
        fall_injured_crew_traverse_multiplier: f32 = 0.85, 0.0, f32::MAX, false, "Fall crew injury traverse multiplier";
        fall_minimum_airtime_seconds: f32 = 0.15, 0.0, MAX_ARENA_SECONDS, false, "Fall damage minimum airtime (seconds)";
        fall_safe_speed_mps: f32 = 8.0, 0.0, MAX_LINEAR_SPEED, false, "Fall damage safe landing speed (m/s)";
        fall_damage_scale: f32 = 0.12, 0.0, f32::MAX, false, "Fall damage scale (% of maximum HP per squared m/s)";
    }
    "Ramming" {
        pressure_interval_steps: u32 = 6, 1, u32::MAX, true, "Vehicle pressure damage interval (60 Hz physics steps)";
        pressure_damage_per_kns: f32 = 0.5, 0.0, f32::MAX, false, "Vehicle pressure damage (HP per kN·s)";
        pressure_minimum_vertical_normal: f32 = 0.5, 0.0, 1.0, false, "Minimum vertical contact normal for vehicle pressure";
        ramming_module_damage_multiplier: f32 = 1.0, 0.0, f32::MAX, false, "Ramming module damage multiplier";
        ramming_crew_injury_threshold_percent: f32 = 20.0, 0.0, f32::MAX, false, "Ramming crew injury threshold (% of maximum HP)";
        ramming_injured_crew_traverse_multiplier: f32 = 0.85, 0.0, f32::MAX, false, "Ramming crew injury traverse multiplier";
        ramming_damage_per_kilojoule: f32 = 0.1, 0.0, f32::MAX, false, "Ramming damage (HP per kJ)";
        ramming_armor_absorption_per_mm: f32 = 1.1, 0.0, f32::MAX, false, "Ramming damage absorbed by armor (HP per mm)";
    }
    "Aiming" {
        shot_radial_standard_deviation: f32 = 0.5, 0.0, f32::MAX, false, "Shot spread standard deviation (fraction of reticle radius)";
        shot_bullseye_radius_fraction: f32 = 0.1, 0.0, 1.0, false, "Bullseye radius (fraction of reticle radius)";
        shot_bullseye_retention: f32 = 0.625, 0.0, 1.0, false, "Fraction of bullseye shots kept in the center";
        auto_aim_turret_offset_factor: f32 = 0.5, -f32::MAX, f32::MAX, false, "Auto-aim turret offset multiplier";
        auto_aim_longitudinal_limit: f32 = 0.2, 0.0, f32::MAX, false, "Auto-aim longitudinal offset limit (hull lengths)";
    }
    "Projectiles and damage" {
        flight_step_seconds: f32 = 0.125, 0.0, MAX_ARENA_SECONDS as f64 / MAX_FLIGHT_SEGMENTS as f64, false, "Ballistic integration step (seconds)";
        max_flight_segments: usize = 320, 0, MAX_FLIGHT_SEGMENTS, true, "Maximum ballistic segments";
        fallback_turret_height_metres: f32 = 1.35, 0.0, MAX_PHYSICS_DISTANCE, false, "Fallback turret pivot height (metres)";
        fallback_gun_ray_speed_mps: f32 = 450.0, 0.0, MAX_SQUARED_DISTANCE_METRES, false, "Fallback gun ray speed (m/s)";
        projectile_contact_clearance_metres: f32 = 0.002, 0.0, f32::MAX, false, "Projectile contact clearance (metres)";
        ricochet_range_calibers: f32 = -1.0, -1.0, f32::MAX, false, "Maximum ricochet range (calibers, negative for remaining shell range)";
        ap_ricochet_penetration_retention: f32 = 0.75, 0.0, 1.0, false, "AP ricochet penetration retained";
        ap_ricochet_overmatch_ratio: f32 = 3.0, 0.0, f32::MAX, false, "AP ricochet overmatch ratio";
        ap_normalization_overmatch_ratio: f32 = 2.0, 0.0, f32::MAX, false, "AP normalization overmatch ratio";
        ap_normalization_caliber_factor: f32 = 0.7, 0.0, f32::MAX, false, "AP caliber normalization factor";
        internal_projectile_range_calibers: f32 = 10.0, 0.0, f32::MAX, false, "Internal projectile range (calibers)";
        he_screen_penetration_loss_factor: f32 = 3.0, 0.0, f32::MAX, false, "HE screen penetration loss multiplier";
        normal_roll_standard_deviation: f32 = 0.33, 0.0, f32::MAX, false, "Normal damage and penetration roll spread";
        normal_roll_max_samples: usize = 4, 0, MAX_NORMAL_ROLL_SAMPLES, true, "Maximum normal roll samples";
        artillery_blast_cone_degrees: f32 = 45.0, 0.0, 360.0, false, "Interior cone width for an artillery blast on armor (degrees)";
        blast_crew_injury_fraction: f32 = 0.5, 0.0, 1.0, false, "Maximum crew fraction injured by a nonpenetrating explosion";
        max_device_hits: usize = 12, 0, DEVICE_STRIKE_CAPACITY, true, "Maximum device hits per contact";
    }
    "Fire" {
        engine_compartment_width: f32 = 0.7, 0.0, 1.0, false, "Estimated engine compartment width (hull fraction)";
        engine_compartment_height: f32 = 0.75, 0.0, 1.0, false, "Estimated engine compartment height (hull fraction)";
        engine_compartment_length: f32 = 0.35, 0.0, 1.0, false, "Estimated engine compartment length (hull fraction)";
        engine_ignition_min_damage: u16 = 21, 0, u16::MAX, true, "Minimum module damage for engine ignition (HP)";
        fire_tick_seconds: f32 = 0.5, 0.0, MAX_ARENA_SECONDS, false, "Fire tick interval (seconds)";
        fire_ticks: u8 = 12, 0, u8::MAX, true, "Fire damage ticks";
        fire_damage_percent: f32 = 4.0, f32::MIN_POSITIVE, 100.0, false, "Maximum HP lost on first fire tick (%)";
    }
    "Drowning" {
        drowning_enabled: bool = 1, 0, 1, true, "Allow vehicles to drown", ParameterControl::Switch;
        drowning_warning_height_ratio: f32 = 0.5, 0.0, 1.0, false, "Deep-water caution height (fraction of critical water-sensor height)";
        drowning_warning_entry_margin_metres: f32 = 0.08, 0.0, MAX_PHYSICS_DISTANCE, false, "Additional depth to enter deep-water caution (metres)";
        drowning_seconds: f32 = 10.0, 0.0, MAX_ARENA_SECONDS, false, "Submersion time before drowning (seconds)";
    }
    "Tracks" {
        track_repair_time_scale: f32 = 1.0, 0.0, MAX_ARENA_SECONDS as f64 / MAX_TRACK_BASE_REPAIR_SECONDS, false, "Automatic track repair time multiplier";
    }
    "Tracer visibility" {
        tracer_draw_distance_metres: f32 = 565.0, 0.0, MAX_SQUARED_DISTANCE_METRES, false, "Tracer draw range (metres)";
        artillery_tracer_min_offset_metres: f32 = 10.0, 0.0, f32::MAX, false, "Minimum hidden artillery tracer offset (metres)";
        artillery_tracer_random_offset_metres: f32 = 20.0, 0.0, f32::MAX, false, "Additional random artillery tracer offset (metres)";
        hidden_tracer_distance_metres: f32 = 445.0, 0.0, MAX_SQUARED_DISTANCE_METRES, false, "Hidden shooter tracer range (metres)";
        hidden_tracer_view_cosine: f32 = 0.906_307_8, -1.0, 1.0, false, "Hidden shooter view cone cosine";
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn random_battle_enforces_its_countdown_spotting_and_chat_rules() {
        let host = Actor::named("Host").who_can(BattleParameters::random_battle());
        assert_eq!(host.asks(|parameters| parameters.countdown_seconds), 30);
        assert_eq!(
            host.asks(|parameters| parameters.spotting_system),
            SpottingSystem::Arcade
        );
        assert!(!host.asks(|parameters| parameters.global_chat_enabled));
    }

    #[test]
    fn definitions_advertise_valid_unique_defaults() {
        let admin = Actor::named("Admin").who_can(BattleParameters::from_overrides);
        let definitions = BattleParameters::definitions();
        let defaults: BTreeMap<_, _> = definitions
            .iter()
            .map(|field| (field.key.to_owned(), field.default))
            .collect();
        assert_eq!(defaults.len(), definitions.len());
        assert!(admin.reads(&defaults).is_ok());
    }

    #[test]
    fn user_settings_accept_widened_bounds_and_reject_overflow() {
        let admin = Actor::named("Admin").who_can(BattleParameters::from_overrides);
        let mut overrides = BTreeMap::from([
            ("spotting_retention_ticks".to_owned(), f64::from(u32::MAX)),
            ("fire_ticks".to_owned(), f64::from(u8::MAX)),
            (
                "normal_roll_standard_deviation".to_owned(),
                f64::from(f32::MAX),
            ),
            (
                "spotting_max_metres".to_owned(),
                f64::from(MAX_SQUARED_DISTANCE_METRES),
            ),
            ("track_repair_time_scale".to_owned(), 0.000_123_456_789),
        ]);
        let parameters = admin.reads(&overrides).unwrap();
        assert_eq!(parameters.spotting_retention_ticks, u32::MAX);
        assert_eq!(parameters.fire_ticks, u8::MAX);
        assert_eq!(parameters.normal_roll_standard_deviation, f32::MAX);
        assert!(parameters.spotting_max_metres.powi(2).is_finite());
        assert_eq!(parameters.track_repair_time_scale, 0.000_123_456_79);

        for seconds in [255.5, 256.0, f64::NAN, f64::INFINITY] {
            overrides.insert("fire_ticks".to_owned(), seconds);
            assert!(admin.reads(&overrides).is_err());
        }
        for (key, value) in [
            ("spotting_port_ticks", 0.0),
            ("spotting_near_metres", 270.0),
            (
                "spotting_max_metres",
                f64::from(MAX_SQUARED_DISTANCE_METRES) * 2.0,
            ),
            ("max_flight_segments", (MAX_FLIGHT_SEGMENTS + 1) as f64),
            (
                "normal_roll_max_samples",
                (MAX_NORMAL_ROLL_SAMPLES + 1) as f64,
            ),
            ("max_device_hits", (DEVICE_STRIKE_CAPACITY + 1) as f64),
        ] {
            assert!(
                admin
                    .reads(&BTreeMap::from([(key.to_owned(), value)]))
                    .is_err()
            );
        }
    }

    #[test]
    fn ordering_errors_identify_the_fields_that_can_correct_the_setup() {
        let admin = Actor::named("Admin").who_can(BattleParameters::from_overrides);
        for (key, value, fields) in [
            (
                "spotting_proximity_metres",
                200.0,
                &["spotting_proximity_metres", "spotting_near_metres"][..],
            ),
            (
                "engine_third_gear_speed_ratio",
                0.8,
                &[
                    "engine_third_gear_speed_ratio",
                    "engine_fourth_gear_speed_ratio",
                ][..],
            ),
        ] {
            let error = admin
                .reads(&BTreeMap::from([(key.to_owned(), value)]))
                .unwrap_err();
            assert_eq!(error.fields, fields);
        }
        let valid = BTreeMap::from([
            ("spotting_proximity_metres".into(), 50.0),
            ("spotting_near_metres".into(), 150.0),
        ]);
        assert!(admin.reads(&valid).is_ok());
    }

    #[test]
    fn physics_ranges_follow_solver_limits() {
        let admin = Actor::named("Admin").who_can(BattleParameters::from_overrides);
        let settings = |values: &[(&str, f64)]| {
            admin.reads(
                &values
                    .iter()
                    .map(|&(key, value)| (key.to_owned(), value))
                    .collect(),
            )
        };

        for gravity in [-MAX_GRAVITY, -42.125, 100.0, MAX_GRAVITY] {
            let parameters = settings(&[("gravity_mps2", f64::from(gravity))]).unwrap();
            assert_eq!(parameters.gravity_mps2, gravity);
        }
        assert!(settings(&[("gravity_mps2", f64::from(MAX_GRAVITY.next_up()))]).is_err());

        assert!(settings(&[("track_step_height_scale", 0.0)]).is_ok());
        assert!(settings(&[("track_step_height_scale", -0.1)]).is_err());
        assert!(settings(&[("track_step_height_scale", f64::from(f32::MAX))]).is_ok());
        assert!(settings(&[("fallback_track_height_metres", 0.0)]).is_err());
        assert!(settings(&[("suspension_frequency_hz", 6.0)]).is_ok());
        assert!(
            settings(&[
                ("suspension_frequency_hz", 18.0),
                ("suspension_damping_ratio", 1.0)
            ])
            .is_ok()
        );
        assert!(
            settings(&[
                ("suspension_frequency_hz", f64::from(f32::MAX)),
                ("suspension_damping_ratio", f64::from(f32::MAX)),
                ("contact_skin_metres", 0.5),
                ("fallback_mass_kg", 250_000.0),
                ("hard_surface_grip", 3.5),
                ("flight_step_seconds", 0.75),
            ])
            .is_ok()
        );
    }

    #[test]
    fn phase_durations_share_the_arena_clock_with_active_play() {
        let host = Actor::named("Host").who_can(BattleParameters {
            load_timeout_seconds: 0,
            countdown_seconds: MAX_ARENA_SECONDS - 600,
            results_seconds: 0,
            ..BattleParameters::default()
        });

        assert!(
            host.asks(|parameters| parameters.validate_round_length(Duration::from_secs(600)))
                .is_ok()
        );
        assert!(
            host.asks(|parameters| parameters
                .validate_round_length(Duration::from_secs(600) + Duration::from_nanos(1)))
                .is_err()
        );
    }
}
