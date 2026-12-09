#![forbid(unsafe_code)]

mod domain;

pub use domain::vehicle_performance::{
    ArmorDevice, ArmorMesh, ArmorPlate, ArmorTriangle, Device, DeviceHealth, EngineCompartment,
    ExplosiveShell, GunLoading, GunPerformance, HydraulicSiege, MAX_OBSTACLES_PIERCED,
    MaterialMask, Mobility, MountedArmor, RammingModifiers, ShellBallistics, ShellDeviceProtection,
    ShellEffects, ShellKind, ShellStun, SpottingModifiers, TrackDamageProfile, VehiclePerformance,
    VehicleSpotting, Wheel, WheelDimensions, shell_value_at_distance, shell_zero_distance,
};
pub use domain::{
    AccountId,
    battle_fittings::BattleFittings,
    battle_outfits::{ArenaSeason, BattleOutfits},
};
pub use domain::{ballistics, collision};

pub use domain::spotting_crew::{SpottingCrew, SpottingPerks, SpottingSeat};
