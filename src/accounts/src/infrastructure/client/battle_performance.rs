use glam::Vec3;
use std::collections::BTreeMap;
use wot_resources::pxml::{Element, Value};
use wot_shared_kernel::{
    ArmorMesh, Device, GunLoading, GunPerformance, Mobility, ShellEffects, TrackDamageProfile,
    Wheel, WheelDimensions,
};

use wot_resources::catalog::{GunGeometry, track_carrying_point};
pub(super) use wot_resources::catalog::{collision_bounds, module_vector as vector};

pub(super) fn rotation_is_still(vehicle: &Element) -> bool {
    vehicle
        .get_child_boolean("isRotationStill")
        .unwrap_or_else(|| {
            vehicle
                .get_child_string("isRotationStill")
                .is_some_and(|value| value.eq_ignore_ascii_case("true"))
        })
}

pub(super) fn hydraulic_siege(
    settings: &Element,
    mode: &Element,
    travel_limits: Option<[f32; 2]>,
) -> Option<wot_shared_kernel::HydraulicSiege> {
    if !rotation_is_still(mode)
        || settings
            .get_child_string("device")
            .is_some_and(|device| device != "engine")
    {
        return None;
    }
    let travel = travel_limits?;
    let siege = speed_limits(mode)?;
    Some(wot_shared_kernel::HydraulicSiege {
        enter_seconds: non_negative(settings.get_child_float("switchOnTime")?)?,
        exit_seconds: non_negative(settings.get_child_float("switchOffTime")?)?,
        damaged_engine_factor: non_negative(
            settings.get_child_float("engineDamageCoeff").unwrap_or(2.0),
        )?,
        speed_delta: [siege[0] - travel[0], siege[1] - travel[1]],
    })
}

pub(super) fn speed_limits(vehicle: &Element) -> Option<[f32; 2]> {
    let speed = vehicle.get_child_element("speedLimits")?;
    Some([
        non_negative(speed.get_child_float("forward")?)? / 3.6,
        non_negative(speed.get_child_float("backward")?)? / 3.6,
    ])
}

pub(super) fn traverse(local: Option<&Element>, base: &Element) -> Option<f32> {
    let rotation = number(local, base, "rotationSpeed")?.to_radians();
    non_negative(rotation)
}

pub(super) fn hull_traverse_limit(local: Option<&Element>, base: &Element) -> Option<f32> {
    number(local, base, "rotationSpeedLimit")
        .and_then(non_negative)
        .map(f32::to_radians)
}

pub(super) fn mobility(
    local: Option<&Element>,
    base: &Element,
    physics: Option<&Element>,
    wheeled: bool,
) -> Mobility {
    let mut mobility = Mobility {
        traverse_limit: hull_traverse_limit(local, base),
        dispersion_movement: dispersion_factor(local, base, "vehicleMovement").unwrap_or(0.0) * 3.6,
        dispersion_rotation: dispersion_factor(local, base, "vehicleRotation")
            .unwrap_or(0.0)
            .to_degrees(),
        max_climb_angle: number(local, base, "maxClimbAngle")
            .filter(|angle| (0.0..90.0).contains(angle))
            .map(f32::to_radians),
        rotation_around_center: field(local, base, &["rotationIsAroundCenter"])
            .and_then(Value::as_boolean)
            .unwrap_or(true),
        ..Mobility::default()
    };
    if let Some(resistance) = vector(local, base, "terrainResistance")
        .filter(|value| value.min_element() >= 0.05 && value.max_element() <= 20.0)
    {
        mobility.terrain_resistance = resistance.to_array();
    }
    for (index, ground) in ["firm", "medium", "soft"].into_iter().enumerate() {
        if let Some(friction) = physics
            .and_then(|element| element.get_child_value_at(&["grounds", ground, "rollingFriction"]))
            .and_then(Value::as_float)
            .filter(|value| (0.0..=1.0).contains(value))
        {
            mobility.rolling_friction[index] = friction;
        }
    }
    if let Some(point) = track_carrying_point(local, base) {
        mobility.track_half_width = point.x;
        if (0.5..=10.0).contains(&point.y) {
            mobility.track_half_length = point.y;
        }
    }
    if let Some(wheels) = local
        .and_then(|chassis| chassis.get_child_element("wheels"))
        .or_else(|| base.get_child_element("wheels"))
        && wheels.get_child_boolean("generalWheels") == Some(true)
    {
        mobility.wheels = general_wheels(wheels, physics);
        mobility.turns_in_place = !wheeled
            || mobility.wheels.is_empty()
            || physics
                .and_then(|element| element.get_child_boolean("isWheeledOnSpotRotation"))
                .unwrap_or(false);
    }
    mobility
}

pub(super) fn track_damage(
    local: Option<&Element>,
    base: &Element,
    mesh: &ArmorMesh,
) -> Option<TrackDamageProfile> {
    // The client derives driving wheel sizes from the named wheel radii.
    const WHEEL_SIZE_COEFFICIENT: f32 = 2.2;

    let bulk_health_factor = number(local, base, "bulkHealthFactor")
        .filter(|value| value.is_finite() && *value > 0.0)?;
    let mut names = field(local, base, &["drivingWheels"])?
        .as_string()?
        .split_whitespace();
    let (front_name, rear_name) = (names.next()?, names.next()?);
    let wheels = local
        .and_then(|chassis| chassis.get_child_element("wheels"))
        .or_else(|| base.get_child_element("wheels"))?;
    let width = |name| {
        wheels.iter_children_all().find_map(|(kind, value)| {
            let wheel = value.as_element().filter(|_| kind == "wheel")?;
            if wheel.get_child_string("name")?.trim() != name {
                return None;
            }
            wheel
                .get_child_float("radius")
                .or_else(|| {
                    wheel
                        .get_child_element("geometry")?
                        .get_child_float("radius")
                })
                .filter(|radius| (0.05..=2.0).contains(radius))
                .map(|radius| radius * WHEEL_SIZE_COEFFICIENT)
        })
    };
    let mut rear = f32::INFINITY;
    let mut front = f32::NEG_INFINITY;
    for triangle in &mesh.triangles {
        if triangle
            .plate
            .device
            .is_some_and(|device| matches!(device.device, Device::TrackLeft | Device::TrackRight))
        {
            for vertex in triangle.vertices {
                rear = rear.min(vertex.z);
                front = front.max(vertex.z);
            }
        }
    }
    let protected_z = [rear + width(rear_name)?, front - width(front_name)?];
    (protected_z[0] < protected_z[1]).then_some(TrackDamageProfile {
        protected_z,
        bulk_health_factor,
    })
}

fn general_wheels(wheels: &Element, physics: Option<&Element>) -> Vec<Wheel> {
    let mut indexed = Vec::new();
    for (name, value) in wheels.iter_children_all() {
        let Some(wheel) = value.as_element().filter(|_| name == "wheel") else {
            continue;
        };
        if wheel.get_child_boolean("nonTrack") != Some(true) {
            continue;
        }
        if let (Some(index), Some(center)) = (
            wheel.get_child_integer("index"),
            wheel
                .get_child_vec3("wheelPos")
                .filter(|center| center.is_finite() && center.abs().max_element() <= 20.0),
        ) {
            let dimensions = wheel.get_child_element("geometry").and_then(|geometry| {
                let dimension = |key| {
                    geometry
                        .get_child_float(key)
                        .filter(|value| value.is_finite() && *value > 0.0 && *value <= 32.0)
                };
                Some(WheelDimensions {
                    radius: dimension("radius")?,
                    width: dimension("width")?,
                })
            });
            indexed.push((
                index,
                center,
                dimensions,
                wheel.get_child("steeringProcessor").is_some(),
            ));
        }
    }
    indexed.sort_by_key(|&(index, _, _, _)| index);
    indexed.truncate(32);
    let mut axles: Vec<_> = indexed.iter().map(|(_, center, _, _)| center.z).collect();
    axles.sort_by(f32::total_cmp);
    axles.dedup_by(|a, b| (*a - *b).abs() < 0.1);
    let angles = physics
        .and_then(|element| element.get_child_value("axleSteeringAngles"))
        .and_then(Value::as_float_list)
        .unwrap_or_default();
    indexed
        .into_iter()
        .map(|(_, center, dimensions, steers)| Wheel {
            center,
            dimensions,
            steering_limit: steers.then(|| {
                axles
                    .iter()
                    .position(|&z| (z - center.z).abs() < 0.1)
                    .and_then(|axle| angles.get(axle).copied())
                    .filter(|angle| angle.is_finite() && angle.abs() < 90.0)
                    .map_or(0.0, f32::to_radians)
            }),
        })
        .collect()
}

pub(super) fn gun(
    local: Option<&Element>,
    base: &Element,
    turret_traverse: f32,
    gun_position: Option<Vec3>,
    shell_damage: BTreeMap<i32, u16>,
    shell_ranges: BTreeMap<i32, f32>,
    shell_effects: BTreeMap<i32, ShellEffects>,
) -> Option<GunPerformance> {
    let geometry = GunGeometry::read(local, base, gun_position)?;
    let capacity = field(local, base, &["clip", "count"])
        .and_then(Value::as_integer)
        .unwrap_or(1);
    let capacity = u16::try_from(capacity).ok().filter(|&n| n > 0)?;
    let intra_clip_time = if capacity > 1 {
        60.0 / positive(field(local, base, &["clip", "rate"])?.as_float()?)?
    } else {
        0.0
    };
    let autoreload_times = match field(local, base, &["autoreload", "reloadTime"]) {
        Some(value) => value
            .as_float_list()?
            .into_iter()
            .map(positive)
            .collect::<Option<Vec<_>>>()?,
        None => Vec::new(),
    };
    Some(GunPerformance {
        turret_traverse,
        gun_traverse: traverse(local, base).unwrap_or(0.0),
        yaw_limits: geometry.yaw_limits,
        min_pitch: geometry.min_pitch,
        max_pitch: geometry.max_pitch,
        aiming_time: positive(number(local, base, "aimingTime")?)?,
        base_dispersion_angle: number(local, base, "shotDispersionRadius")
            .and_then(non_negative)
            .map(|radius| (radius / 100.0).atan()),
        dispersion_multiplier: 1.0,
        dispersion_additive_multiplier: 1.0,
        dispersion_turret_rotation: dispersion_factor(local, base, "turretRotation")
            .unwrap_or(0.0)
            .to_degrees(),
        dispersion_after_shot: dispersion_factor(local, base, "afterShot").unwrap_or(0.0),
        dispersion_while_damaged: dispersion_factor(local, base, "whileGunDamaged").unwrap_or(1.0),
        shot_position: geometry.shot_position,
        barrel_tip_z: None,
        overturned_shot_interval_factor: 1.0,
        loading: GunLoading {
            capacity,
            reload_time: positive(number(local, base, "reloadTime")?)?,
            intra_clip_time: non_negative(intra_clip_time)?,
            forced_reload_time: non_negative(
                number(local, base, "forcedReloadTime").unwrap_or(0.0),
            )?,
            autoreload_times,
        },
        shell_damage,
        shell_ranges,
        shell_effects,
        shell_ballistics: BTreeMap::new(),
    })
}

fn field<'a>(local: Option<&'a Element>, base: &'a Element, path: &[&str]) -> Option<&'a Value> {
    local
        .and_then(|element| element.get_child_value_at(path))
        .or_else(|| base.get_child_value_at(path))
}

fn number(local: Option<&Element>, base: &Element, name: &str) -> Option<f32> {
    field(local, base, &[name])?.as_float()
}

fn dispersion_factor(local: Option<&Element>, base: &Element, name: &str) -> Option<f32> {
    non_negative(field(local, base, &["shotDispersionFactors", name])?.as_float()?)
}

fn non_negative(value: f32) -> Option<f32> {
    (value.is_finite() && (0.0..=3_600.0).contains(&value)).then_some(value)
}

fn positive(value: f32) -> Option<f32> {
    non_negative(value).filter(|&value| value > 0.0)
}

#[cfg(test)]
mod tests {
    use super::super::GarageCatalog;
    use super::*;
    use std::path::Path;
    use wot_resources::ResourceBundle;
    use wot_screenplay::Actor;

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn reads_equipped_battle_performance_from_the_client_bundle() {
        let resource_dir = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(Path::new(&resource_dir)).unwrap();
        let has_visuals =
            resources.has_vehicle_visual("vehicles/american/A01_T1_Cunningham/normal/lod0/Hull");
        let mechanic =
            Actor::named("Mechanic").who_can(GarageCatalog::load(resources, &[]).unwrap());
        let stock_performance = |key| {
            mechanic.asks(|catalog| {
                let vehicle = catalog.vehicle(key).unwrap();
                vehicle
                    .modules
                    .battle_performance(&vehicle.modules.rules.stock)
                    .unwrap()
            })
        };

        let t1 = stock_performance("usa:A01_T1_Cunningham");
        assert!(!t1.artillery);
        assert!(t1.mobility.hydraulic_siege.is_none());
        let strv = stock_performance("sweden:S11_Strv_103B");
        let siege = strv.mobility.hydraulic_siege.unwrap();
        assert!(!strv.mobility.rotation_is_still);
        assert_eq!((siege.enter_seconds, siege.exit_seconds), (2.0, 1.3));
        assert_eq!(siege.damaged_engine_factor, 2.0);
        assert!((strv.forward_speed + siege.speed_delta[0] - 10.0 / 3.6).abs() < 1e-5);
        assert_eq!(
            t1.gun.base_dispersion_angle,
            Some((0.48_f32 / 100.0).atan())
        );
        assert_eq!(t1.gun.aiming_time, 2.2);
        assert_eq!(t1.mobility.dispersion_movement, 0.38 * 3.6);
        assert_eq!(t1.mobility.dispersion_rotation, 0.38_f32.to_degrees());
        assert_eq!(t1.gun.dispersion_turret_rotation, 0.14_f32.to_degrees());
        assert_eq!(t1.gun.dispersion_after_shot, 4.0);
        assert_eq!(t1.gun.dispersion_while_damaged, 2.0);
        assert_eq!(t1.gunner_materials, [41]); // The commander is also the gunner.
        assert_eq!(t1.gun.overturned_shot_interval_factor, 1.0);
        assert_eq!(
            stock_performance("usa:A191_Ares_90_C")
                .gun
                .overturned_shot_interval_factor,
            1.25
        );
        assert!(t1.armor.iter().all(Option::is_some));
        assert_eq!(
            t1.gun.barrel_tip_z,
            Some(t1.armor[3].as_ref().unwrap().mesh.bounds[1].z)
        );
        let hull = &t1.armor[1].as_ref().unwrap().mesh;
        if has_visuals {
            let engine = hull.engine_compartment.unwrap();
            assert!(engine.exhaust_z < -1.0);
            assert!(engine.device.projectile_chance > 0.0);
            assert!(t1.device_health[&Device::Engine].fire_chance > 0.0);
        }
        assert!(
            hull.triangles
                .iter()
                .any(|t| t.plate.damage_factor == 1.0 && t.plate.thickness_mm > 0.0)
        );
        assert!(
            t1.armor[0]
                .as_ref()
                .unwrap()
                .mesh
                .triangles
                .iter()
                .all(|t| t.plate.damage_factor == 0.0 && t.plate.thickness_mm > 0.0)
        );
        assert!(t1.gun.shell_ballistics.values().any(|shell| matches!(
            shell.kind,
            wot_shared_kernel::ShellKind::HighExplosive {
                shield_penetration: true,
                ..
            }
        )));
        assert!(t1.gun.shell_ballistics.values().any(|shell| {
            shell
                .explosive
                .is_some_and(|he| he.spall_damage[0] > 0.0 && he.artillery_radius == 0.0)
        }));
        assert!(t1.gun.shell_ballistics.values().any(|shell| {
            matches!(shell.kind, wot_shared_kernel::ShellKind::ArmorPiercing) && shell.gravity > 0.0
        }));
        let artillery = stock_performance("usa:A18_M41");
        assert!(artillery.artillery);
        assert_eq!(artillery.gunner_materials, [45]);
        assert!(artillery.gun.shell_ballistics.values().any(|shell| {
            shell.gravity > 0.0
                && shell
                    .explosive
                    .is_some_and(|he| he.artillery_radius > 0.0 && he.stun.is_some())
        }));

        assert!(artillery.gun.shell_ballistics.values().any(|shell| {
            shell
                .explosive
                .is_some_and(|he| he.artillery_radius > 0.0 && he.stun.is_none())
        }));
        assert_eq!(t1.gun.shell_ballistics.len(), t1.gun.shell_damage.len());

        let su85 = stock_performance("ussr:R02_SU-85");
        assert!(!su85.artillery);
        assert!(su85.gun.turret_traverse > 0.0);
        let [left, right] = su85.gun.yaw_limits.unwrap();
        assert!(left < 0.0 && right > 0.0 && right - left < std::f32::consts::PI);
        assert!(su85.forward_speed > su85.reverse_speed && su85.reverse_speed > 0.0);
        assert!(su85.hull_traverse > 0.0);

        assert!(su85.mobility.terrain_resistance[2] > su85.mobility.terrain_resistance[0]);
        assert!(su85.mobility.power_per_kg > 5.0 && su85.mobility.power_per_kg < 25.0);

        let ebr = stock_performance("france:F108_Panhard_EBR_105");
        assert_eq!(ebr.mobility.wheels.len(), 8);
        for wheel in &ebr.mobility.wheels {
            let dimensions = wheel.dimensions.expect("mounted wheel dimensions");
            assert!(wheel.center.y > 0.0 && dimensions.radius > 0.0 && dimensions.width > 0.0);
        }
        assert!(
            ebr.mobility
                .wheels
                .iter()
                .any(|wheel| wheel.steering_limit.is_some_and(|limit| limit.abs() > 0.01))
        );
        assert!(!ebr.mobility.turns_in_place);

        let amx = stock_performance("france:F17_AMX_13_90");
        assert!(amx.gun.loading.capacity > 1);
        assert!(amx.gun.loading.reload_time > amx.gun.loading.intra_clip_time);
        assert!(amx.gun.loading.autoreload_times.is_empty());

        let amx30 = stock_performance("france:F72_AMX_30");
        assert!(amx30.turret_pivot.unwrap().y > 0.0);
        let bounds = amx30.turret_bounds.expect("equipped turret bounds");
        let turret_mesh = &amx30.armor[2].as_ref().expect("equipped turret armor").mesh;
        assert_eq!(bounds, turret_mesh.bounds);
        assert!(bounds[0].cmplt(bounds[1]).all() && bounds[1].y > 0.0);
        assert!(amx30.gun.shot_position.unwrap().length() > 0.0);

        let hwk40 = stock_performance("germany:G195_HWK_40");
        let track_damage = hwk40.mobility.track_damage.unwrap();
        assert_eq!(track_damage.bulk_health_factor, 3.0);
        assert!(track_damage.protected_z[0] < 0.0 && track_damage.protected_z[1] > 0.0);
        let track_hp = hwk40.device_health[&Device::TrackLeft].maximum;
        assert_eq!(track_hp, 240);
        assert_eq!(hwk40.device_health[&Device::TrackRight].maximum, track_hp);
        assert!(
            amx30
                .gun
                .shell_ballistics
                .iter()
                .any(|(shell, ballistics)| {
                    matches!(ballistics.kind, wot_shared_kernel::ShellKind::ArmorPiercing)
                        && ballistics.device_damage[0] == 150.0
                        && amx30.gun.shell_damage[shell] == 390
                })
        );

        let progetto = stock_performance("italy:It13_Progetto_M35_mod_46");
        assert_eq!(
            progetto.gun.loading.autoreload_times.len(),
            usize::from(progetto.gun.loading.capacity)
        );
        assert!(progetto.gun.turret_traverse > 0.0);
    }
}
