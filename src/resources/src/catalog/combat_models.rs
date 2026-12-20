//! Stock client vehicle collision models, materials and ammunition definitions.

use super::items::stun_defaults;
use crate::ResourceBundle;
use crate::pxml::{Element, Value};
use anyhow::{Context, Result};
use glam::Vec3;
use std::{collections::BTreeMap, sync::Arc};
use wot_shared_kernel::{
    ArmorDevice, ArmorMesh, ArmorPlate, ArmorTriangle, Device, DeviceHealth, EngineCompartment,
    ExplosiveShell, MaterialMask, ShellBallistics, ShellDeviceProtection, ShellKind, ShellStun,
    shell_zero_distance,
};

pub fn collision_model<'a>(local: Option<&'a Element>, base: &'a Element) -> Option<&'a str> {
    local
        .and_then(|part| part.get_child_value_at(&["hitTester", "collisionModelClient"]))
        .or_else(|| base.get_child_value_at(&["hitTester", "collisionModelClient"]))
        .and_then(Value::as_string)
        .and_then(|path| path.trim().strip_suffix(".model"))
}

pub fn collision_bounds(
    fs: &ResourceBundle,
    local: Option<&Element>,
    base: &Element,
) -> anyhow::Result<Option<[Vec3; 2]>> {
    let Some(model) = collision_model(local, base) else {
        return Ok(None);
    };
    Ok(fs.vehicle_collision_bounds(model)?)
}

pub struct CombatModels {
    materials: BTreeMap<String, (u32, Element)>,
    module_groups: BTreeMap<String, Vec<String>>,
    projectile_speed_factor: f32,
    explosion_factors: [f32; 4],
    stun_defaults: ShellStun,
}

impl CombatModels {
    pub fn load(fs: &ResourceBundle) -> Result<Self> {
        let Some(definitions) = fs.armor_definitions()? else {
            return Ok(Self {
                materials: BTreeMap::new(),
                module_groups: BTreeMap::new(),
                projectile_speed_factor: 1.0,
                explosion_factors: [0.5, 1.1, 0.05, 1.1],
                stun_defaults: stun_defaults(None),
            });
        };
        Ok(Self {
            materials: definitions.materials,
            module_groups: definitions.module_groups,
            projectile_speed_factor: definitions.projectile_speed_factor,
            explosion_factors: definitions.explosion_factors,
            stun_defaults: definitions.stun_defaults,
        })
    }

    pub fn crew_materials(&self, crew_roles: &[Vec<u8>], role: u8) -> Vec<u32> {
        crew_roles
            .iter()
            .zip(self.crew_seat_materials(crew_roles))
            .filter_map(|(roles, material)| material.filter(|_| roles.contains(&role)))
            .collect()
    }

    pub fn crew_seat_materials(&self, crew_roles: &[Vec<u8>]) -> Vec<Option<u32>> {
        let mut seat_counts = BTreeMap::new();
        crew_roles
            .iter()
            .map(|roles| {
                let primary = roles.first()?;
                let seat = seat_counts.entry(*primary).or_insert(0_u32);
                *seat += 1;
                let name = super::CREW_ROLES.iter().find(|(_, id)| id == primary)?.0;
                let material = match name {
                    "commander" | "driver" => name.to_owned(),
                    _ => format!("{name}_{seat}"),
                };
                self.materials.get(&material).map(|(id, _)| *id)
            })
            .collect()
    }

    pub fn mesh(
        &self,
        fs: &ResourceBundle,
        local: Option<&Element>,
        base: &Element,
    ) -> Result<Option<Arc<ArmorMesh>>> {
        let Some(path) = collision_model(local, base) else {
            return Ok(None);
        };
        if self.materials.is_empty() {
            return Ok(None);
        }
        let Some(faces) = fs.vehicle_armor_faces(path)? else {
            return Ok(None);
        };
        let bounds = collision_bounds(fs, local, base)?.context("Missing armor bounds")?;
        let mut material_values = BTreeMap::new();
        for (name, (id, defaults)) in &self.materials {
            if defaults
                .get_child_string("extra")
                .is_some_and(|extra| !extra.trim().is_empty())
            {
                material_values.insert(
                    *id,
                    (name.as_str(), defaults, local.unwrap_or(base), None, 0.0),
                );
            }
        }
        for part in [Some(base), local].into_iter().flatten() {
            let Some(armor) = part.get_child_element("armor") else {
                continue;
            };
            for (name, value) in armor.iter_children_all() {
                let Some((id, defaults)) = self.materials.get(name) else {
                    continue;
                };
                let overrides = value.as_element();
                if let Some(thickness_mm) = overrides
                    .map_or(value, |entry| &entry.value)
                    .as_float()
                    .filter(|&value| (0.0..=20_000.0).contains(&value))
                {
                    material_values.insert(*id, (name, defaults, part, overrides, thickness_mm));
                }
            }
        }
        let mut plates = BTreeMap::new();
        for (id, (name, defaults, part, overrides, thickness_mm)) in material_values {
            let boolean = |key| {
                overrides
                    .and_then(|e| e.get_child_boolean(key))
                    .or_else(|| defaults.get_child_boolean(key))
                    .unwrap_or(false)
            };
            let damage_factor = overrides
                .and_then(|entry| entry.get_child_float("vehicleDamageFactor"))
                .or_else(|| defaults.get_child_float("vehicleDamageFactor"))
                .filter(|value| (0.0..=1.0).contains(value))
                .unwrap_or(0.0);
            let number = |key| {
                overrides
                    .and_then(|entry| entry.get_child_float(key))
                    .or_else(|| defaults.get_child_float(key))
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0)
            };
            let device = device_kind(name, id).map(|device| {
                let info = match device {
                    Device::TrackLeft | Device::TrackRight | Device::Wheel | Device::Gun => {
                        Some(part)
                    }
                    Device::AmmoRack => part.get_child_element("ammoBayHealth"),
                    Device::Turret => part.get_child_element("turretRotatorHealth"),
                    Device::Optics => part.get_child_element("surveyingDeviceHealth"),
                    _ => None,
                };
                ArmorDevice {
                    device,
                    can_ignite_engine: name == "engine",
                    projectile_chance: number("chanceToHitByProjectile"),
                    explosion_chance: number("chanceToHitByExplosion"),
                    health: info.and_then(|info| read_device_health(None, info)),
                }
            });
            plates.insert(
                id,
                ArmorPlate {
                    thickness_mm,
                    uses_spall_liner: boolean("useAntifragmentationLining"),
                    damage_factor: if device.is_some_and(|device| {
                        matches!(device.device, Device::Engine | Device::Fuel)
                    }) {
                        0.0
                    } else {
                        damage_factor
                    },
                    angled: boolean("useHitAngle"),
                    ricochets: boolean("mayRicochet"),
                    caliber_ricochet: boolean("checkCaliberForRicochet"),
                    caliber_normalization: boolean("checkCaliberForHitAngleNorm"),
                    once: boolean("collideOnceOnly"),
                    device,
                },
            );
        }
        let triangles: Vec<_> = faces
            .into_iter()
            .filter_map(|face| {
                let plate = *plates.get(&face.material)?;
                Some(ArmorTriangle {
                    vertices: face.vertices,
                    material: face.material,
                    plate,
                })
            })
            .collect();
        let engine_compartment = if triangles.iter().any(|triangle| {
            triangle
                .plate
                .device
                .is_some_and(|device| device.can_ignite_engine)
        }) {
            None
        } else {
            self.engine_compartment(fs, local, base)
        };
        Ok((!triangles.is_empty()).then(|| {
            Arc::new(ArmorMesh {
                bounds,
                triangles,
                engine_compartment,
            })
        }))
    }

    fn engine_compartment(
        &self,
        fs: &ResourceBundle,
        local: Option<&Element>,
        base: &Element,
    ) -> Option<EngineCompartment> {
        let value = |key: &[&str]| {
            local
                .and_then(|xml| xml.get_child_value_at(key))
                .or_else(|| base.get_child_value_at(key))
                .and_then(Value::as_string)
        };
        let exhaust = value(&["exhaust", "nodes"])?;
        let model = value(&["models", "undamaged"])?;
        let exhaust_z = fs.vehicle_exhaust_position(model, exhaust)?;
        let (material, defaults) = self.materials.get("engine")?;
        let chance = |key| {
            defaults
                .get_child_float(key)
                .unwrap_or_default()
                .clamp(0.0, 1.0)
        };
        Some(EngineCompartment {
            exhaust_z,
            device: ArmorDevice {
                device: Device::Engine,
                can_ignite_engine: true,
                projectile_chance: chance("chanceToHitByProjectile"),
                explosion_chance: chance("chanceToHitByExplosion"),
                health: None,
            },
            material: *material,
        })
    }

    fn protected_materials(&self, names: Option<&Value>) -> Option<MaterialMask> {
        let mut mask = MaterialMask::default();
        if let Some(names) = names {
            let mut include = |name: &str| {
                let id = self.materials.get(name)?.0;
                mask.insert(u8::try_from(id).ok()?);
                Some(())
            };
            for name in names.as_string()?.split_whitespace() {
                if let Some(group) = self.module_groups.get(name) {
                    for member in group {
                        include(member)?;
                    }
                } else {
                    include(name)?;
                }
            }
        }
        Some(mask)
    }

    pub fn shell_ballistics(
        &self,
        local: Option<&Element>,
        shared: Option<&Element>,
        shell: &Element,
        artillery: bool,
    ) -> Option<ShellBallistics> {
        let shot = |path: &[&str]| {
            local
                .and_then(|e| e.get_child_value_at(path))
                .or_else(|| shared.and_then(|e| e.get_child_value_at(path)))
        };
        let property = |path: &[&str]| shot(path).or_else(|| shell.get_child_value_at(path));
        let float = |path: &[&str]| {
            property(path)
                .and_then(Value::as_float)
                .filter(|v| v.is_finite())
        };
        let text = |key| property(&[key]).and_then(Value::as_string).map(str::trim);
        let pair = |path: &[&str]| {
            let value = property(path)?;
            let values = value
                .as_vec2()
                .map(|v| v.to_array())
                .or_else(|| value.as_float().map(|value| [value; 2]))?;
            values
                .iter()
                .all(|value| (0.0..=65_535.0).contains(value))
                .then_some(values)
        };
        let impact_active = |effect: &str| {
            property(&[effect, "isActive"])
                .and_then(Value::as_boolean)
                .unwrap_or(true)
                && ["armor", "devices"].into_iter().any(|channel| {
                    pair(&[effect, "damage", channel])
                        .is_some_and(|values| values.into_iter().any(|v| v > 0.0))
                })
        };
        let effect_damage = |effect, channel| {
            if impact_active(effect) {
                pair(&[effect, "damage", channel])
            } else {
                None
            }
        };
        let modern = text("mechanics") == Some("MODERN");
        let armor_damage = pair(&["damage", "armor"])?;
        let spalls = effect_damage("armorSpalls", "armor").unwrap_or_default();
        let kind = match text("kind")? {
            "ARMOR_PIERCING" | "ARMOR_PIERCING_CR" | "ARMOR_PIERCING_HE" => {
                ShellKind::ArmorPiercing
            }
            "HOLLOW_CHARGE" => ShellKind::HollowCharge {
                jet_loss_per_metre: 10.0
                    * float(&["piercingPowerLossFactorByDistance"]).unwrap_or(0.05),
            },
            "HIGH_EXPLOSIVE" => ShellKind::HighExplosive {
                shield_penetration: property(&["shieldPenetration"])
                    .and_then(Value::as_boolean)
                    .unwrap_or_else(|| text("mechanics") == Some("MODERN")),
                obstacle_penetration: property(&["obstaclePenetration"])
                    .and_then(Value::as_boolean)
                    .unwrap_or_else(|| text("mechanics") == Some("MODERN")),
            },
            _ => ShellKind::Other,
        };
        let penetration = shot(&["piercingPower"])?;
        let penetration_mm = penetration
            .as_vec2()
            .map(|pair| pair.to_array())
            .or_else(|| penetration.as_float().map(|value| [value; 2]))?;
        let speed = shot(&["speed"])?.as_float()? * self.projectile_speed_factor;
        let gravity = shot(&["gravity"])
            .and_then(Value::as_float)
            .filter(|value| (0.0..=10_000.0).contains(value))
            .unwrap_or_default()
            * self.projectile_speed_factor.powi(2);
        let caliber_mm = float(&["caliber"])?;
        if !penetration_mm
            .iter()
            .all(|value| (0.0..=10_000.0).contains(value))
            || !(1.0..=10_000.0).contains(&speed)
            || !(1.0..=1_000.0).contains(&caliber_mm)
        {
            return None;
        }
        let mut range = shell_zero_distance(penetration_mm).min(shell_zero_distance(armor_damage));
        if let Some(device_damage) = pair(&["damage", "devices"]) {
            range = range.min(shell_zero_distance(device_damage));
        }
        if modern {
            for impact in ["blastWave", "shellFragments", "armorSpalls"] {
                for damage in ["armor", "devices"] {
                    if let Some(values) = effect_damage(impact, damage) {
                        range = range.min(shell_zero_distance(values));
                    }
                }
            }
        }
        let explosive = matches!(kind, ShellKind::HighExplosive { .. }).then(|| {
            let radius = float(&["explosionRadius"])
                .filter(|r| *r > 0.0)
                .unwrap_or_else(|| {
                    if modern {
                        0.0
                    } else {
                        caliber_mm * caliber_mm / 5555.0
                    }
                })
                .clamp(0.0, 100.0);
            let [splash, absorption, edge, fragments] = self.explosion_factors;
            let factor = |key, fallback| float(&[key]).filter(|v| *v > 0.0).unwrap_or(fallback);
            let defaults = self.stun_defaults;
            let stun = (artillery
                && property(&["hasStun"]).and_then(Value::as_boolean) == Some(true))
            .then(|| ShellStun {
                radius: factor("stunRadius", radius).clamp(0.0, 100.0),
                duration: factor("stunDuration", defaults.duration).clamp(0.0, 120.0),
                guaranteed: float(&["guaranteedStunDuration"])
                    .unwrap_or(defaults.guaranteed)
                    .clamp(0.0, 1.0),
                damage_coefficient: float(&["damageDurationCoeff"])
                    .unwrap_or(defaults.damage_coefficient)
                    .clamp(0.0, 1.0),
                guaranteed_effect: float(&["guaranteedStunEffect"])
                    .unwrap_or(defaults.guaranteed_effect)
                    .clamp(0.0, 1.0),
                damage_effect_coefficient: float(&["damageEffectCoeff"])
                    .unwrap_or(defaults.damage_effect_coefficient)
                    .clamp(0.0, 1.0),
                ..defaults
            });
            ExplosiveShell {
                explosion_radius: radius,
                scenery_radius: radius.max(
                    float(&["blastWave", "impactRadius"])
                        .filter(|_| impact_active("blastWave"))
                        .unwrap_or_default()
                        .clamp(0.0, 100.0),
                ),
                artillery_radius: if artillery { radius } else { 0.0 },
                splash_factor: factor("explosionDamageFactor", splash).clamp(0.0, 1.0),
                edge_factor: factor("explosionEdgeDamageFactor", edge).clamp(0.0, 1.0),
                armor_absorption: factor("explosionDamageAbsorptionFactor", absorption)
                    .clamp(0.0, 100.0),
                fragment_damage: effect_damage("shellFragments", "armor").unwrap_or_default(),
                fragment_absorption: factor("shellFragmentsDamageAbsorptionFactor", fragments)
                    .clamp(0.0, 100.0),
                spall_damage: spalls,
                spall_radius: float(&["armorSpalls", "impactRadius"])
                    .filter(|_| impact_active("armorSpalls"))
                    .unwrap_or(0.0)
                    .clamp(0.0, 30.0),
                spall_cone_cos: float(&["armorSpalls", "coneAngle"])
                    .unwrap_or(90.0)
                    .clamp(0.0, 180.0)
                    .to_radians()
                    .cos(),
                piercing_spalls: property(&["armorSpalls", "piercingSpalls"])
                    .and_then(Value::as_boolean)
                    .unwrap_or(true),
                spall_device_damage: effect_damage("armorSpalls", "devices").unwrap_or_default(),
                stun,
            }
        });
        Some(ShellBallistics {
            kind,
            device_protection: ShellDeviceProtection {
                direct: self.protected_materials(property(&[
                    "deviceDamagePossibility",
                    "protectFromDirectHits",
                ]))?,
                indirect: self.protected_materials(property(&[
                    "deviceDamagePossibility",
                    "protectFromIndirectHits",
                ]))?,
            },
            caliber_mm,
            penetration_mm,
            speed,
            gravity,
            penetration_randomization: float(&["piercingPowerRandomization"])
                .unwrap_or(0.25)
                .clamp(0.0, 1.0),
            damage_randomization: float(&["damageRandomization"])
                .unwrap_or(0.25)
                .clamp(0.0, 1.0),
            uniform_penetration: text("piercingPowerRandomizationType") == Some("UNIFORM"),
            uniform_damage: text("damageRandomizationType") == Some("UNIFORM"),
            far_damage: armor_damage[1],
            damage_limited_range: range,
            device_damage: pair(&["damage", "devices"]).unwrap_or_default(),
            explosive,
            normalization: float(&["normalizationAngle"])
                .unwrap_or(0.0)
                .clamp(0.0, 90.0)
                .to_radians(),
            trace_ricochet: property(&["enableTraceRicochet"])
                .and_then(Value::as_boolean)
                .unwrap_or(true),
            obstacle_damage: float(&["obstacles", "damage"]).filter(|&v| v >= 0.0),
            obstacle_penetration_loss: float(&["obstacles", "powerReduction"])
                .filter(|&v| v >= 0.0),
            ricochet_cos: float(&["ricochetAngle"])
                .unwrap_or(90.0)
                .clamp(0.0, 90.0)
                .to_radians()
                .cos(),
        })
    }
}

fn device_kind(name: &str, id: u32) -> Option<Device> {
    Some(match name {
        "leftTrack" => Device::TrackLeft,
        "rightTrack" => Device::TrackRight,
        "wheel" => Device::Wheel,
        "engine" | "transmission" => Device::Engine,
        "fuelTank" => Device::Fuel,
        "ammoBay" => Device::AmmoRack,
        "gun" | "gun2" | "gunBreech" => Device::Gun,
        "turretRotator" => Device::Turret,
        "surveyingDevice" => Device::Optics,
        "radio" => Device::Radio,
        "commander" | "driver" | "gunner_1" | "gunner_2" | "loader_1" | "loader_2"
        | "radioman_1" | "radioman_2" => Device::Crew(id),
        _ => return None,
    })
}

pub fn read_device_health(local: Option<&Element>, base: &Element) -> Option<DeviceHealth> {
    let number = |key| {
        local
            .and_then(|l| l.get_child_float(key))
            .or_else(|| base.get_child_float(key))
    };
    let maximum = number("maxHealth").filter(|v| (1.0..=65_535.0).contains(v))? as u16;
    let repaired =
        number("maxRegenHealth").filter(|v| (1.0..=f32::from(maximum)).contains(v))? as u16;
    Some(DeviceHealth {
        maximum,
        repaired,
        repair_seconds: number("repairTime")
            .filter(|v| (0.1..=120.0).contains(v))
            .unwrap_or(10.0),
        fire_chance: number("fireStartingChance")
            .filter(|v| (0.0..=1.0).contains(v))
            .unwrap_or(0.0),
    })
}

pub fn shell_range(local: Option<&Element>, shared: Option<&Element>) -> Option<f32> {
    let distance = local
        .and_then(|shot| shot.get_child_value("maxDistance"))
        .or_else(|| shared.and_then(|shot| shot.get_child_value("maxDistance")))?
        .as_float()?;
    (distance > 0.0 && distance <= 10_000.0).then_some(distance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn shell_range_uses_the_mounted_gun_override_and_inherits_missing_fields() {
        let gunner = Actor::named("Gunner").who_can(shell_range);
        let shot = |metres| {
            let mut element = Element::new();
            element.add_children("maxDistance", Value::Integer(metres));
            element
        };
        let shared = shot(900);
        assert_eq!(
            gunner.asks(|range| range(Some(&shot(500)), Some(&shared))),
            Some(500.0)
        );
        assert_eq!(
            gunner.asks(|range| range(Some(&Element::new()), Some(&shared))),
            Some(900.0)
        );
        assert_eq!(
            gunner.asks(|range| range(Some(&shot(0)), Some(&shared))),
            None
        );
        assert_eq!(gunner.asks(|range| range(Some(&shot(10_001)), None)), None);
        assert_eq!(gunner.asks(|range| range(None, None)), None);
    }

    #[test]
    fn shell_protection_expands_resource_groups_and_individual_materials() {
        let mechanic = Actor::named("Mechanic").who_can(CombatModels {
            materials: [("driver", 42), ("loader_1", 47), ("wheel", 254)]
                .map(|(name, id)| (name.to_owned(), (id, Element::new())))
                .into(),
            module_groups: [(
                "tankmen".to_owned(),
                vec!["driver".to_owned(), "loader_1".to_owned()],
            )]
            .into(),
            projectile_speed_factor: 1.0,
            explosion_factors: [0.0; 4],
            stun_defaults: stun_defaults(None),
        });
        let protection = mechanic
            .asks(|models| {
                models.protected_materials(Some(&Value::String("tankmen wheel".to_owned())))
            })
            .unwrap();
        assert!(protection.contains(42) && protection.contains(47) && protection.contains(254));
        assert!(!protection.contains(21));
        assert!(
            mechanic
                .asks(
                    |models| models.protected_materials(Some(&Value::String("unknown".to_owned())))
                )
                .is_none()
        );
        assert!(
            !mechanic
                .asks(|models| models.protected_materials(None))
                .unwrap()
                .contains(42)
        );
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the M3 Light hull"]
    fn m3_light_hull_keeps_authored_crew_surfaces_from_common_materials() -> Result<()> {
        let root = std::env::var_os("WOT_RESOURCE_DIR").context("WOT_RESOURCE_DIR")?;
        let fs = ResourceBundle::open(std::path::Path::new(&root))?;
        let mechanic = Actor::named("Mechanic").who_can(CombatModels::load(&fs)?);
        let vehicle = fs.read_xml("scripts/item_defs/vehicles/ussr/R67_M3_LL.xml")?;
        let hull = vehicle.get_child_element("hull").context("M3 Light hull")?;
        let mesh = mechanic
            .asks(|models| models.mesh(&fs, None, hull))?
            .context("M3 Light collision mesh")?;
        let mut actual = BTreeMap::new();
        for triangle in &mesh.triangles {
            if let Some(device) = triangle.plate.device
                && let Device::Crew(id) = device.device
            {
                assert_eq!(triangle.plate.thickness_mm, 0.0);
                assert_eq!(triangle.plate.damage_factor, 0.0);
                assert!(device.projectile_chance > 0.0 && device.explosion_chance > 0.0);
                *actual.entry(id).or_insert(0_u32) += 1;
            }
        }
        let driver = mechanic.asks(|models| models.materials["driver"].0);
        let radioman = mechanic.asks(|models| models.materials["radioman_1"].0);
        assert!(actual.get(&driver).is_some_and(|&faces| faces > 0));
        assert!(actual.get(&radioman).is_some_and(|&faces| faces > 0));
        Ok(())
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with current EU shell and gun definitions"]
    fn he_uses_separate_shell_detonation_and_armor_spall_profiles() -> Result<()> {
        let root = std::env::var_os("WOT_RESOURCE_DIR").context("WOT_RESOURCE_DIR")?;
        let fs = ResourceBundle::open(std::path::Path::new(&root))?;
        let mechanic = Actor::named("Mechanic").who_can(CombatModels::load(&fs)?);
        for (nation, name, explosion_radius, spall_radius) in [
            ("france", "_100mm_HE_OE_F1", 1.91, 1.76),
            ("uk", "_183mm_HESH", 5.05, 5.05),
            ("uk", "_183mm_HESH_Mk_1_4005", 5.05, 5.05),
        ] {
            let shells = fs.read_xml(&format!(
                "scripts/item_defs/vehicles/{nation}/components/shells.xml"
            ))?;
            let guns = fs.read_xml(&format!(
                "scripts/item_defs/vehicles/{nation}/components/guns.xml"
            ))?;
            let shell = shells.get_child_element(name).context("national shell")?;
            let mounted = guns
                .get_child_element("shared")
                .context("shared guns")?
                .iter_child_elements()
                .find_map(|(_, gun)| gun.get_child_element("shots")?.get_child_element(name))
                .with_context(|| format!("mounted shell {name}"))?;
            let ballistics = mechanic
                .asks(|models| models.shell_ballistics(None, Some(mounted), shell, false))
                .context("ballistics")?;
            let he = ballistics.explosive.context("HE shell")?;
            assert_eq!(he.explosion_radius, explosion_radius, "{name}");
            assert_eq!(he.spall_radius, spall_radius, "{name}");
            assert_eq!(he.artillery_radius, 0.0, "{name}");
            assert!(he.spall_cone_cos.abs() < 0.00001);
            if nation == "uk" {
                assert_eq!(ballistics.far_damage, 1750.0);
                assert_eq!(he.spall_damage, [875.0; 2]);
                assert!(ballistics.device_damage[0] > he.spall_device_damage[0]);
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with current EU SPG ammunition"]
    fn standard_and_alternative_spg_he_keep_their_distinct_indirect_protections() -> Result<()> {
        let root = std::env::var_os("WOT_RESOURCE_DIR").context("WOT_RESOURCE_DIR")?;
        let fs = ResourceBundle::open(std::path::Path::new(&root))?;
        let mechanic = Actor::named("Mechanic").who_can(CombatModels::load(&fs)?);
        let shells = fs.read_xml("scripts/item_defs/vehicles/usa/components/shells.xml")?;
        let guns = fs.read_xml("scripts/item_defs/vehicles/usa/components/guns.xml")?;
        let shots = guns
            .get_child_element("shared")
            .and_then(|guns| guns.get_child_element("_155mm_Howitzer_M45"))
            .and_then(|gun| gun.get_child_element("shots"))
            .context("M45 shots")?;
        let driver = mechanic.asks(|models| models.materials["driver"].0);
        for (name, radius, stuns) in [
            ("_155mm_HE_M102", 6.7, true),
            ("_155mm_HE_M107", 4.0, false),
        ] {
            let national = shells.get_child_element(name).context("national shell")?;
            let shell = mechanic
                .asks(|models| {
                    models.shell_ballistics(None, shots.get_child_element(name), national, true)
                })
                .context("mounted shell")?;
            let he = shell.explosive.context("HE shell")?;
            assert_eq!(he.artillery_radius, radius);
            assert_eq!(he.explosion_radius, radius);
            assert_eq!(he.stun.is_some(), stuns);
            if let Some(stun) = he.stun {
                assert_eq!(
                    (
                        stun.view_range,
                        stun.guaranteed_effect,
                        stun.damage_effect_coefficient
                    ),
                    (0.75, 0.75, 0.25),
                );
            }
            assert_eq!(shell.device_protection.indirect.contains(driver), stuns);
            assert!(!shell.device_protection.direct.contains(driver));
        }
        Ok(())
    }

    fn mounted_shell(kind: &str) -> (Actor<CombatModels>, Element, Element) {
        let mechanic = Actor::named("Mechanic").who_can(CombatModels {
            materials: BTreeMap::new(),
            module_groups: BTreeMap::new(),
            projectile_speed_factor: 0.5,
            explosion_factors: [0.0; 4],
            stun_defaults: stun_defaults(None),
        });
        let mut shell = Element::new();
        shell.add_children("kind", Value::String(kind.into()));
        shell.add_children("caliber", Value::Integer(100));
        let mut damage = Element::new();
        damage.add_children("armor", Value::Integer(100));
        shell.add_children("damage", Value::Element(Box::new(damage)));
        let mut shared_shot = Element::new();
        shared_shot.add_children("piercingPower", Value::Integer(100));
        shared_shot.add_children("speed", Value::Integer(800));
        shared_shot.add_children("gravity", Value::Integer(8));
        (mechanic, shared_shot, shell)
    }

    #[test]
    fn disabling_spalls_on_the_gun_preserves_the_shell_explosion() {
        let (mechanic, shared, mut shell) = mounted_shell("HIGH_EXPLOSIVE");
        let mut damage = Element::new();
        damage.add_children("armor", Value::Integer(50));
        damage.add_children("devices", Value::Integer(20));
        let mut spalls = Element::new();
        spalls.add_children("impactRadius", Value::Integer(2));
        spalls.add_children("damage", Value::Element(Box::new(damage)));
        shell.add_children("armorSpalls", Value::Element(Box::new(spalls)));
        shell.add_children("explosionRadius", Value::Integer(5));
        let profile = |local: Option<&Element>| {
            mechanic
                .asks(|models| models.shell_ballistics(local, Some(&shared), &shell, false))
                .unwrap()
                .explosive
                .unwrap()
        };
        let inherited = profile(None);
        assert_eq!(inherited.spall_damage, [50.0; 2]);
        assert_eq!(inherited.spall_device_damage, [20.0; 2]);
        assert_eq!(inherited.spall_radius, 2.0);

        let mut disabled = Element::new();
        disabled.add_children("isActive", Value::Boolean(false));
        let mut local = Element::new();
        local.add_children("armorSpalls", Value::Element(Box::new(disabled)));
        let overridden = profile(Some(&local));
        assert_eq!(overridden.spall_damage, [0.0; 2]);
        assert_eq!(overridden.spall_device_damage, [0.0; 2]);
        assert_eq!(overridden.spall_radius, 0.0);
        assert_eq!(overridden.explosion_radius, 5.0);
    }

    #[test]
    fn direct_fire_shells_scale_inherited_and_overridden_gravity() {
        let (mechanic, shared_shot, shell) = mounted_shell("ARMOR_PIERCING");
        let mut local_shot = Element::new();
        local_shot.add_children("gravity", Value::Integer(16));

        let inherited = mechanic
            .asks(|materials| materials.shell_ballistics(None, Some(&shared_shot), &shell, false))
            .unwrap();
        assert_eq!((inherited.speed, inherited.gravity), (400.0, 2.0));
        let overridden = mechanic
            .asks(|materials| {
                materials.shell_ballistics(Some(&local_shot), Some(&shared_shot), &shell, false)
            })
            .unwrap();
        assert_eq!((overridden.speed, overridden.gravity), (400.0, 4.0));
    }
}

pub fn shell_damage(
    local_shot: Option<&Element>,
    shared_shot: Option<&Element>,
    shell: &Element,
) -> Option<u16> {
    let path = ["damage", "armor"];
    let value = local_shot
        .and_then(|shot| shot.get_child_value_at(&path))
        .or_else(|| shared_shot.and_then(|shot| shot.get_child_value_at(&path)))
        .or_else(|| shell.get_child_value_at(&path))?;
    // The optional second value is nominal damage at range. The first is the
    // midpoint of the ordinary random damage bounds at short range.
    let damage = value
        .as_vec2()
        .map(|pair| pair.x)
        .or_else(|| value.as_float())?;
    let midpoint = damage.round();
    (damage >= 0.0 && midpoint <= f32::from(u16::MAX)).then_some(midpoint as u16)
}

#[cfg(test)]
mod nominal_damage_tests {
    use super::*;
    use wot_screenplay::Actor;
    #[test]
    fn shell_damage_prefers_gun_overrides_and_uses_nominal_short_range_damage() {
        fn definition(armor: Value) -> Element {
            let mut damage = Element::new();
            damage.add_children("armor", armor);
            let mut definition = Element::new();
            definition.add_children("damage", Value::Element(Box::new(damage)));
            definition
        }

        let gunner = Actor::named("Gunner").who_can(definition(Value::Integer(90)));
        let shared = definition(Value::Integer(100));
        let local = definition(Value::String("125 80".into()));
        assert_eq!(
            gunner.asks(|shell| shell_damage(None, None, shell)),
            Some(90)
        );
        assert_eq!(
            gunner.asks(|shell| shell_damage(None, Some(&shared), shell)),
            Some(100)
        );
        assert_eq!(
            gunner.asks(|shell| shell_damage(Some(&local), Some(&shared), shell)),
            Some(125)
        );
        let invalid = definition(Value::Integer(-1));
        assert_eq!(
            gunner.asks(|shell| shell_damage(Some(&invalid), Some(&shared), shell)),
            None
        );
    }
}
