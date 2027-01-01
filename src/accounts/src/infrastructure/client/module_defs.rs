use super::{
    battle_mobility, battle_performance,
    item_defs::{self, VehicleDef},
    item_prices::ItemPrices,
    items::{IntCompactDescr, VehicleDescr},
};
use crate::{
    AmmunitionRules, AttachmentSlot, InscriptionSlot, ModuleDefinition, ModuleKind, ModuleLoadout,
    ModuleRules, PaintRegion, ProjectionDecalSlot, ResearchStep, ShellPrice, VehicleCosmeticSlots,
    VehicleSurface,
};
use anyhow::{Context, Result};
use glam::Vec3;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use wot_resources::pxml::Element;
use wot_resources::{
    ResourceBundle,
    catalog::{CombatModels, VehicleModuleIndex, VehicleSection, read_device_health},
};
use wot_shared_kernel::{
    ArmorMesh, Device, DeviceHealth, GunPerformance, Mobility, MountedArmor, VehiclePerformance,
    VehicleSpotting,
};

const METRIC_HORSEPOWER_TO_WATTS: f32 = 735.5;

#[cfg(feature = "integration-test-support")]
impl super::GarageCatalog {
    pub fn set_fixture_stock_gun_dispersion(&mut self, vehicle: &str, radians: f32) {
        let cached = self.templates.get_mut().unwrap().get_mut(vehicle).unwrap();
        let modules = &mut Arc::get_mut(cached).unwrap().modules;
        let stock = &modules.rules.stock;
        let mount = (stock[&ModuleKind::Turret], stock[&ModuleKind::Gun]);
        modules
            .gun_performance
            .get_mut(&mount)
            .unwrap()
            .base_dispersion_angle = Some(radians);
    }
}

pub(super) struct VehicleModules {
    pub rules: ModuleRules,
    economics: crate::BattleEconomics,
    module_repair: BTreeMap<(i32, Device), f32>,
    pub ammunition: BTreeMap<(i32, i32), AmmunitionRules>,
    pub(super) module_name_keys: BTreeMap<i32, String>,
    pub(super) shell_name_keys: BTreeMap<i32, String>,
    exterior_slots: BTreeMap<(i32, i32), VehicleCosmeticSlots>,
    chassis_exteriors: BTreeMap<i32, ChassisExterior>,
    artillery: bool,
    speed_limits: Option<[f32; 2]>,
    rotation_is_still: bool,
    hydraulic_siege: Option<wot_shared_kernel::HydraulicSiege>,
    hull_traverse: BTreeMap<i32, f32>,
    chassis_mobility: BTreeMap<i32, Mobility>,
    engine_power_hp: BTreeMap<i32, f32>,
    devices: BTreeMap<i32, DeviceHealth>,
    gunner_materials: Vec<u32>,
    hull_positions: BTreeMap<i32, Vec3>,
    turret_position: Option<Vec3>,
    gun_performance: BTreeMap<(i32, i32), GunPerformance>,
    hull_armor: Option<Arc<ArmorMesh>>,
    chassis_armor: BTreeMap<i32, Arc<ArmorMesh>>,
    turret_armor: BTreeMap<i32, Arc<ArmorMesh>>,
    turret_bounds: BTreeMap<i32, [Vec3; 2]>,
    gun_armor: BTreeMap<(i32, i32), MountedArmor>,
    pub(super) training_health: BTreeMap<i32, i16>,
    hull_bounds: Option<[Vec3; 2]>,
    concealment: Option<[f32; 2]>,
    pub(super) camouflage_bonus: f32,
    pub(super) custom_default_camouflage: bool,
    fire_penalty: f32,
    commander_material: Option<u32>,
    pub(super) seat_materials: Vec<Option<u32>>,
    pub(super) concealment_device_overrides: BTreeMap<String, [f32; 2]>,
    turret_vision: BTreeMap<i32, (f32, f32, Vec3, f32)>,
    radio_ranges: BTreeMap<i32, f32>,
    firing_concealment: BTreeMap<(i32, i32), f32>,
}

struct ChassisExterior {
    paintable: bool,
    effect_slot: bool,
    projection_slots: BTreeMap<u16, ProjectionDecalSlot>,
    attachment_slots: BTreeMap<u16, AttachmentSlot>,
    stat_tracker_slots: BTreeSet<u16>,
}

impl VehicleModules {
    pub(super) fn economics(&self, modules: &ModuleLoadout) -> crate::BattleEconomics {
        let mut economics = self.economics.clone();
        for (&(item, device), &price) in &self.module_repair {
            if modules.values().any(|&id| id == item) {
                economics.module_repair_per_hp.insert(device, price);
            }
        }
        economics
    }

    pub(super) fn battle_performance(&self, modules: &ModuleLoadout) -> Option<VehiclePerformance> {
        let [forward_speed, reverse_speed] = self.speed_limits?;
        let chassis = modules.get(&ModuleKind::Chassis)?;
        let hull_traverse = *self.hull_traverse.get(chassis)?;
        let turret = *modules.get(&ModuleKind::Turret)?;
        let gun_id = *modules.get(&ModuleKind::Gun)?;
        let gun = self.gun_performance.get(&(turret, gun_id))?.clone();
        let mounted = |mesh: Option<&Arc<ArmorMesh>>, offset| {
            mesh.map(|mesh| MountedArmor {
                offset,
                mesh: mesh.clone(),
            })
        };
        let armor = [
            mounted(self.chassis_armor.get(chassis), Vec3::ZERO),
            mounted(
                self.hull_armor.as_ref(),
                self.hull_positions
                    .get(chassis)
                    .copied()
                    .unwrap_or_default(),
            ),
            mounted(self.turret_armor.get(&turret), Vec3::ZERO),
            self.gun_armor.get(&(turret, gun_id)).cloned(),
        ];
        let mut mobility = self
            .chassis_mobility
            .get(chassis)
            .cloned()
            .unwrap_or_default();
        if let Some((power, mass)) = modules
            .get(&ModuleKind::Engine)
            .and_then(|engine| self.engine_power_hp.get(engine))
            .zip(self.rules.loadout_weight(modules))
            .filter(|(_, mass)| mass.is_finite() && *mass > 0.0)
        {
            mobility.mass_kg = mass;
            mobility.power_per_kg = (power * METRIC_HORSEPOWER_TO_WATTS / mass).clamp(1.0, 100.0);
        }
        mobility.rotation_is_still = self.rotation_is_still;
        mobility.hydraulic_siege = self.hydraulic_siege;
        let stock_mass = self.rules.loadout_weight(&self.rules.stock);
        let installed_mass = self.rules.loadout_weight(modules);
        let stock_power = self
            .rules
            .stock
            .get(&ModuleKind::Engine)
            .and_then(|id| self.engine_power_hp.get(id));
        let installed_power = modules
            .get(&ModuleKind::Engine)
            .and_then(|id| self.engine_power_hp.get(id));
        let traverse = match (stock_mass, installed_mass, stock_power, installed_power) {
            (Some(stock_mass), Some(mass), Some(&stock_power), Some(&power))
                if stock_mass > 0.0 && mass > 0.0 && stock_power > 0.0 =>
            {
                hull_traverse * (power / stock_power * stock_mass / mass).clamp(0.1, 4.0)
            }
            _ => hull_traverse,
        };
        let device_health = [
            (ModuleKind::Engine, Device::Engine),
            (ModuleKind::FuelTank, Device::Fuel),
            (ModuleKind::Chassis, Device::TrackLeft),
            (ModuleKind::Chassis, Device::TrackRight),
            (ModuleKind::Chassis, Device::Wheel),
            (ModuleKind::Gun, Device::Gun),
            (ModuleKind::Radio, Device::Radio),
        ]
        .into_iter()
        .filter_map(|(kind, device)| Some((device, *self.devices.get(modules.get(&kind)?)?)))
        .collect();
        Some(VehiclePerformance {
            artillery: self.artillery,
            forward_speed,
            reverse_speed,
            hull_traverse: traverse,
            mobility,
            ramming: Default::default(),
            turret_pivot: self
                .hull_positions
                .get(chassis)
                .copied()
                .zip(self.turret_position)
                .map(|(hull, turret)| hull + turret),
            turret_bounds: self.turret_bounds.get(&turret).copied(),
            gun,
            armor,
            device_health,
            crew_hit_chance_factor: 1.0,
            gunner_materials: self.gunner_materials.clone(),
            spotting: self.spotting(modules),
            spotting_crew: None,
        })
    }

    fn spotting(&self, modules: &ModuleLoadout) -> Option<VehicleSpotting> {
        let [still_concealment, moving_concealment] = self.concealment?;
        let turret = *modules.get(&ModuleKind::Turret)?;
        let gun = *modules.get(&ModuleKind::Gun)?;
        let &(view_range, turret_top, gun_mount, turret_concealment) =
            self.turret_vision.get(&turret)?;
        Some(VehicleSpotting {
            view_range,
            radio_range: *self.radio_ranges.get(modules.get(&ModuleKind::Radio)?)?,
            still_concealment: still_concealment * turret_concealment,
            moving_concealment: moving_concealment * turret_concealment,
            modifiers: wot_shared_kernel::SpottingModifiers {
                fire_penalty: self.fire_penalty,
                commander_material: self.commander_material,
                ..Default::default()
            },
            firing_multiplier: *self.firing_concealment.get(&(turret, gun))?,
            hull_bounds: self.hull_bounds?,
            hull_offset: *self
                .hull_positions
                .get(modules.get(&ModuleKind::Chassis)?)?,
            turret_offset: self.turret_position?,
            turret_top,
            gun_mount,
        })
    }

    pub(super) fn exterior_slots(&self, modules: &ModuleLoadout) -> Option<VehicleCosmeticSlots> {
        let mut exterior = self
            .exterior_slots
            .get(&(
                *modules.get(&ModuleKind::Turret)?,
                *modules.get(&ModuleKind::Gun)?,
            ))?
            .clone();
        if let Some(chassis) = modules
            .get(&ModuleKind::Chassis)
            .and_then(|id| self.chassis_exteriors.get(id))
        {
            if chassis.paintable {
                exterior.paints.insert(PaintRegion::Chassis);
            }
            exterior.effect_slot |= chassis.effect_slot;
            exterior.projection_slots.extend(
                chassis
                    .projection_slots
                    .iter()
                    .map(|(&id, slot)| (id, slot.clone())),
            );
            exterior.attachment_slots.extend(
                chassis
                    .attachment_slots
                    .iter()
                    .map(|(&id, slot)| (id, slot.clone())),
            );
            exterior
                .stat_tracker_slots
                .extend(&chassis.stat_tracker_slots);
        }
        Some(exterior)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn load(
        fs: &ResourceBundle,
        nation: &str,
        name: &str,
        stock: &VehicleDef,
        prices: &ItemPrices,
        shell_prices: &BTreeMap<i32, ShellPrice>,
        effects: &super::shell_effects::ShellEffectCatalog,
        armor: &CombatModels,
    ) -> Result<Self> {
        let source = fs
            .vehicle_catalog_by_name(nation, name)
            .context("Missing vehicle directory")?;
        let vehicle = source.vehicle(name)?;
        let nation_id = stock.descr.nation;
        let modules = source.module_index()?;
        let mut rules = ModuleRules {
            vehicle: stock.descr.int_descr().to_int() as i32,
            stock: loadout(&stock.descr),
            hull_weight: vehicle
                .get_child_element("hull")
                .and_then(|h| h.get_child_float("weight"))
                .context("Missing hull weight")?,
            ..Default::default()
        };
        read_research(&vehicle, &modules, nation_id, &[], &mut rules.research)?;
        let mut ammunition = BTreeMap::new();
        let mut exterior_slots = BTreeMap::new();
        let mut chassis_exteriors = BTreeMap::new();
        let hull_paints: BTreeSet<_> = paint_regions(vehicle.get_child_element("hull")).collect();
        let hull_projection_slots =
            projection_decal_slots(vehicle.get_child_element("hull")).collect::<BTreeMap<_, _>>();
        let hull_attachment_slots =
            attachment_slots(vehicle.get_child_element("hull")).collect::<BTreeMap<_, _>>();
        let hull_stat_tracker_slots: BTreeSet<_> =
            stat_tracker_slots(vehicle.get_child_element("hull")).collect();
        let hull_effect_slot = has_effect_slot(vehicle.get_child_element("hull"));
        let hull_inscriptions = inscription_slots(vehicle.get_child_element("hull"));
        let hull_camouflage = vehicle
            .get_child_element("hull")
            .is_some_and(|hull| super::cosmetic_catalog::has_camouflage_area(hull, "HULL"));
        let hull_health = vehicle
            .get_child_element("hull")
            .and_then(|hull| hull.get_child_integer("maxHealth"));
        let speed_limits = battle_performance::speed_limits(&vehicle);
        let tags = modules.vehicle_tags(name);
        let rotation_is_still = battle_performance::rotation_is_still(&vehicle);
        let hydraulic_siege = if tags.split_whitespace().any(|tag| tag == "hydraulicChassis")
            && tags.split_whitespace().any(|tag| tag == "AT-SPG")
            && !tags.split_whitespace().any(|tag| tag == "autoSiege")
            && let Some(siege) = vehicle.get_child_element("siege_mode")
        {
            let mode = source.vehicle(&format!("{name}_siege_mode"))?;
            battle_performance::hydraulic_siege(siege, &mode, speed_limits)
        } else {
            None
        };
        let artillery = tags.split_whitespace().any(|tag| tag == "SPG");
        let wheeled = tags.split_whitespace().any(|tag| tag == "wheeledVehicle");
        let track_lock = !wheeled
            && tags
                .split_whitespace()
                .any(|tag| matches!(tag, "lightTank" | "mediumTank" | "heavyTank"));
        let mut hull_traverse = BTreeMap::new();
        let detailed = vehicle
            .get_child_element("physics")
            .and_then(|physics| physics.get_child_element("detailed"));
        let mut chassis_mobility = BTreeMap::new();
        let mut engine_power_hp = BTreeMap::new();
        let mut devices = BTreeMap::new();
        let mut module_repair = BTreeMap::new();
        let mut hull_positions = BTreeMap::new();
        let mut chassis_armor = BTreeMap::new();
        let mut turret_armor = BTreeMap::new();
        let mut turret_bounds = BTreeMap::new();
        let overturned_shot_interval = vehicle
            .get_child_element("mechanics")
            .and_then(|mechanics| mechanics.get_child_element("reactiveDebuffs"))
            .and_then(|debuffs| debuffs.get_child_element("overturn"))
            .and_then(|debuff| {
                debuff.iter_children("mul").find_map(|value| {
                    let change = value.as_element()?;
                    if change.get_child_string("name")?.trim()
                        == "autoShootAttrs/shotIntervalMultFactor"
                    {
                        change.get_child_float("value")
                    } else {
                        None
                    }
                })
            })
            .filter(|factor| factor.is_finite() && *factor > 0.0)
            .unwrap_or(1.0);
        let mut gun_armor = BTreeMap::new();
        let hull_armor = match vehicle.get_child_element("hull") {
            Some(hull) => armor.mesh(fs, None, hull)?,
            None => None,
        };
        let hull_bounds = match vehicle.get_child_element("hull") {
            Some(hull) => battle_performance::collision_bounds(fs, None, hull)?,
            None => None,
        };
        let turret_position = vehicle
            .get_child_element("hull")
            .and_then(wot_resources::catalog::turret_position);
        let mut gun_performance = BTreeMap::new();
        let mut training_health = BTreeMap::new();
        let mut turret_vision = BTreeMap::new();
        let mut radio_ranges = BTreeMap::new();
        let mut firing_concealment = BTreeMap::new();
        let visibility_delta = |field| {
            vehicle
                .get_child_element("invisibility")
                .and_then(|v| v.get_child_float(field))
                .filter(|v| (0.0..=1.0).contains(v))
                .unwrap_or_default()
        };
        let concealment_device_overrides = vehicle
            .get_child_element("optDevsOverrides")
            .into_iter()
            .flat_map(Element::iter_child_elements)
            .filter_map(|(name, entry)| {
                Some((
                    name.to_owned(),
                    battle_mobility::level_values(entry, "invisibilityBonus")?,
                ))
            })
            .collect();
        let concealment = vehicle
            .get_child_element("invisibility")
            .and_then(|values| {
                let read = |key| {
                    values
                        .get_child_float(key)
                        .filter(|value| (0.0..=1.0).contains(value))
                };
                Some([read("still")?, read("moving")?])
            });
        let mut module_name_keys = BTreeMap::new();
        let mut shell_name_keys = BTreeMap::new();
        for section in VehicleSection::MOUNTED {
            for module in modules.mounted_modules(section, &vehicle) {
                let module = module?;
                let name = module.name;
                let local = module.local;
                let base = module.base;
                let descriptor = component_descriptor(module.section, nation_id, module.id);
                let kind = descriptor.item_type;
                let id = descriptor.to_int() as i32;
                if let Some(key) = local
                    .and_then(|l| l.get_child_string("userString"))
                    .or_else(|| base.get_child_string("userString"))
                {
                    module_name_keys.insert(id, key.to_owned());
                }
                let number = |key| {
                    local
                        .and_then(|l| l.get_child_float(key))
                        .or_else(|| base.get_child_float(key))
                };
                if kind != 3
                    && let Some(health) = read_device_health(local, base)
                {
                    devices.insert(id, health);
                    if let Some(price) = number("repairCost").filter(valid_cost) {
                        let kinds: &[Device] = match module_kind(kind)? {
                            ModuleKind::Chassis => {
                                &[Device::TrackLeft, Device::TrackRight, Device::Wheel]
                            }
                            ModuleKind::Engine => &[Device::Engine],
                            ModuleKind::FuelTank => &[Device::Fuel],
                            ModuleKind::Radio => &[Device::Radio],
                            _ => &[],
                        };
                        for &device in kinds {
                            module_repair.insert((id, device), price);
                        }
                    }
                }
                if kind == 3 {
                    for (name, device) in [
                        ("turretRotatorHealth", Device::Turret),
                        ("surveyingDeviceHealth", Device::Optics),
                    ] {
                        if let Some(price) = local
                            .and_then(|element| component_cost(element, name))
                            .or_else(|| component_cost(base, name))
                        {
                            module_repair.insert((id, device), price);
                        }
                    }
                }
                let price = prices
                    .prices
                    .iter()
                    .find(|(cd, _)| cd.to_int() == i64::from(id))
                    .filter(|(cd, p)| p.currency == "credits" && !prices.not_in_shop.contains(cd))
                    .map(|(_, p)| p.amount);
                rules.modules.insert(
                    id,
                    ModuleDefinition {
                        kind: module_kind(kind)?,
                        price,
                        weight: number("weight").context("Missing module weight")?,
                        max_weight: if kind == 2 { number("maxLoad") } else { None },
                    },
                );
                if kind == 5 {
                    let power = detailed
                        .and_then(|physics| {
                            physics.get_child_value_at(&["engines", name, "smplEnginePower"])
                        })
                        .and_then(|power| power.as_float())
                        .or_else(|| number("power"))
                        .filter(|power| power.is_finite() && *power > 0.0);
                    if let Some(power) = power {
                        engine_power_hp.insert(id, power);
                    }
                }
                if kind == 2 {
                    let physics = detailed
                        .and_then(|physics| physics.get_child_element("chassis"))
                        .and_then(|chassis| chassis.get_child_element(name));
                    let mut mobility = battle_performance::mobility(local, base, physics, wheeled);
                    mobility.track_lock = track_lock;
                    let hull_position = battle_performance::vector(local, base, "hullPosition");
                    if let Some(position) = hull_position {
                        hull_positions.insert(id, position);
                    }
                    if let Some(mesh) = armor.mesh(fs, local, base)? {
                        if !wheeled {
                            mobility.track_damage =
                                battle_performance::track_damage(local, base, &mesh);
                        }
                        chassis_armor.insert(id, mesh);
                    }
                    let chassis_bounds = battle_performance::collision_bounds(fs, local, base)?;
                    let mounted_hull = hull_bounds
                        .zip(hull_position)
                        .map(|(bounds, position)| bounds.map(|point| point + position));
                    mobility.collision_bounds = match (chassis_bounds, mounted_hull) {
                        (Some([chassis_min, chassis_max]), Some([hull_min, hull_max])) => {
                            Some([chassis_min.min(hull_min), chassis_max.max(hull_max)])
                        }
                        (Some(bounds), None) => Some(bounds),
                        (None, _) => None,
                    };
                    chassis_mobility.insert(id, mobility);
                    if let Some(traverse) = battle_performance::traverse(local, base) {
                        hull_traverse.insert(id, traverse);
                    }
                    chassis_exteriors.insert(
                        id,
                        ChassisExterior {
                            paintable: paint_regions(Some(base))
                                .any(|region| region == PaintRegion::Chassis),
                            effect_slot: has_effect_slot(Some(base)),
                            projection_slots: projection_decal_slots(Some(base)).collect(),
                            attachment_slots: attachment_slots(Some(base)).collect(),
                            stat_tracker_slots: stat_tracker_slots(Some(base)).collect(),
                        },
                    );
                }
                if kind == 7
                    && let Some(range) =
                        number("distance").filter(|range| range.is_finite() && *range >= 0.0)
                {
                    radio_ranges.insert(id, range);
                }
                if kind == 3 {
                    if let Some(mesh) = armor.mesh(fs, local, base)? {
                        turret_armor.insert(id, mesh);
                    }
                    let bounds = battle_performance::collision_bounds(fs, local, base)?;
                    if let Some(bounds) = bounds {
                        turret_bounds.insert(id, bounds);
                    }
                    let gun_position = battle_performance::vector(local, base, "gunPosition");
                    if let (Some(range), Some([_, top]), Some(mount)) = (
                        number("circularVisionRadius")
                            .filter(|range| range.is_finite() && *range >= 0.0),
                        bounds,
                        gun_position,
                    ) {
                        let concealment_factor = number("invisibilityFactor")
                            .filter(|v| v.is_finite() && *v >= 0.0)
                            .unwrap_or(1.0);
                        turret_vision.insert(id, (range, top.y, mount, concealment_factor));
                    }
                    if let Some(health) = hull_health
                        .zip(number("maxHealth"))
                        .map(|(hull, turret)| hull as f32 + turret)
                        .filter(|&health| health > 0.0 && health <= f32::from(i16::MAX))
                    {
                        training_health.insert(id, health as i16);
                    }
                    let mut compatible = BTreeSet::new();
                    for gun_module in modules.turret_guns(&module)? {
                        let gun_module = gun_module?;
                        let gun = component_descriptor(gun_module.section, nation_id, gun_module.id)
                            .to_int() as i32;
                        compatible.insert(gun);
                        let gun_local = gun_module.local;
                        let gun_shared = gun_module.shared;
                        let gun_base = gun_module.base;
                        if let Some(key) = gun_local
                            .and_then(|l| l.get_child_string("userString"))
                            .or_else(|| gun_base.get_child_string("userString"))
                        {
                            module_name_keys.insert(gun, key.to_owned());
                        }
                        if let Some((mesh, offset)) =
                            armor.mesh(fs, gun_local, gun_base)?.zip(gun_position)
                        {
                            gun_armor.insert((id, gun), MountedArmor { mesh, offset });
                        }
                        let surfaces = [
                            (VehicleSurface::Hull, hull_camouflage),
                            (
                                VehicleSurface::Turret,
                                super::cosmetic_catalog::has_camouflage_area(base, "TURRET"),
                            ),
                            (
                                VehicleSurface::Gun,
                                gun_local.is_some_and(|gun| {
                                    super::cosmetic_catalog::has_camouflage_area(gun, "GUN")
                                }),
                            ),
                        ];
                        use InscriptionSlot::*;
                        let show_on_gun = base.get_child_boolean("showEmblemsOnGun") == Some(true);
                        let turret_slots = inscription_slots(Some(base));
                        let gun_slot_definition = gun_local
                            .filter(|gun| {
                                gun.get_child("emblemSlots").is_some()
                                    || gun.get_child("customizationSlots").is_some()
                            })
                            .unwrap_or(gun_base);
                        let gun_slots = inscription_slots(Some(gun_slot_definition));
                        let inscription_regions = [
                            ([HullFirst, HullSecond], hull_inscriptions),
                            (
                                [TurretFirst, TurretSecond],
                                if show_on_gun { 0 } else { turret_slots },
                            ),
                            (
                                [GunFirst, GunSecond],
                                if show_on_gun { turret_slots } else { gun_slots },
                            ),
                        ];
                        exterior_slots.insert(
                            (id, gun),
                            VehicleCosmeticSlots {
                                paints: hull_paints
                                    .iter()
                                    .copied()
                                    .chain(paint_regions(Some(base)))
                                    .chain(paint_regions(gun_local))
                                    .collect(),
                                effect_slot: hull_effect_slot
                                    || has_effect_slot(Some(base))
                                    || has_effect_slot(Some(gun_slot_definition)),
                                projection_slots: projection_decal_slots(Some(gun_slot_definition))
                                    .chain(projection_decal_slots(Some(base)))
                                    .chain(
                                        hull_projection_slots
                                            .iter()
                                            .map(|(&id, slot)| (id, slot.clone())),
                                    )
                                    .collect(),
                                attachment_slots: attachment_slots(Some(gun_slot_definition))
                                    .chain(attachment_slots(Some(base)))
                                    .chain(
                                        hull_attachment_slots
                                            .iter()
                                            .map(|(&id, slot)| (id, slot.clone())),
                                    )
                                    .collect(),
                                stat_tracker_slots: stat_tracker_slots(Some(gun_slot_definition))
                                    .chain(stat_tracker_slots(Some(base)))
                                    .chain(hull_stat_tracker_slots.iter().copied())
                                    .collect(),
                                camouflage: surfaces
                                    .into_iter()
                                    .filter_map(|(surface, supported)| supported.then_some(surface))
                                    .collect(),
                                inscriptions: inscription_regions
                                    .into_iter()
                                    .flat_map(|(slots, count)| slots.into_iter().take(count))
                                    .collect(),
                            },
                        );
                        let gun_number = |key| {
                            gun_local
                                .and_then(|l| l.get_child_float(key))
                                .or_else(|| gun_base.get_child_float(key))
                        };
                        let price = prices
                            .prices
                            .iter()
                            .find(|(cd, _)| cd.to_int() == i64::from(gun))
                            .filter(|(cd, p)| {
                                p.currency == "credits" && !prices.not_in_shop.contains(cd)
                            })
                            .map(|(_, p)| p.amount);
                        rules.modules.insert(
                            gun,
                            ModuleDefinition {
                                kind: ModuleKind::Gun,
                                price,
                                weight: gun_number("weight").context("Missing gun weight")?,
                                max_weight: None,
                            },
                        );
                        if let Some(multiplier) = gun_number("invisibilityFactorAtShot")
                            .filter(|value| (0.0..=1.0).contains(value))
                        {
                            firing_concealment.insert((id, gun), multiplier);
                        }
                        if let Some(health) = read_device_health(gun_local, gun_base) {
                            devices.insert(gun, health);
                            if let Some(price) = gun_number("repairCost").filter(valid_cost) {
                                module_repair.insert((gun, Device::Gun), price);
                            }
                        }
                        let max_ammo = gun_local
                            .and_then(|l| l.get_child_integer("maxAmmo"))
                            .or_else(|| gun_base.get_child_integer("maxAmmo"))
                            .context("Missing gun capacity")?;
                        let capacity = u32::try_from(max_ammo).context("Invalid gun capacity")?;
                        let local_shots = gun_local.and_then(|l| l.get_child_element("shots"));
                        let shared_shots = gun_shared.and_then(|g| g.get_child_element("shots"));
                        let shots = local_shots.or(shared_shots).context("Missing gun shots")?;
                        let mut defaults = Vec::new();
                        let mut shell_damage = BTreeMap::new();
                        let mut shell_ranges = BTreeMap::new();
                        let mut shell_effects = BTreeMap::new();
                        let mut ballistics = BTreeMap::new();
                        for (name, shot) in shots.iter_children_all() {
                            let (shell_id, shell) = modules.shell(name)?;
                            let shell_id =
                                component_descriptor(VehicleSection::Shells, nation_id, shell_id)
                                    .to_int() as i32;
                            if let Some(key) = shell.get_child_string("userString") {
                                shell_name_keys
                                    .entry(shell_id)
                                    .or_insert_with(|| key.to_owned());
                            }
                            let portion = shot
                                .as_element()
                                .and_then(|s| s.get_child_float("defaultPortion"))
                                .unwrap_or(0.0);
                            defaults.push((shell_id, (portion * capacity as f32).round() as u32));
                            let local = local_shots.and_then(|s| s.get_child_element(name));
                            let shared = shared_shots.and_then(|s| s.get_child_element(name));
                            if let Some(damage) =
                                wot_resources::catalog::shell_damage(local, shared, shell)
                            {
                                shell_damage.insert(shell_id, damage);
                            }
                            if let Some(range) = wot_resources::catalog::shell_range(local, shared)
                            {
                                shell_ranges.insert(shell_id, range);
                            }
                            if let Some(profile) =
                                armor.shell_ballistics(local, shared, shell, artillery)
                            {
                                ballistics.insert(shell_id, profile);
                            }
                            if let Some(effect) = effects.resolve(local.or(shared), shell) {
                                shell_effects.insert(shell_id, effect);
                            }
                        }
                        if let Some(mut performance) = battle_performance::traverse(local, base)
                            .and_then(|traverse| {
                                battle_performance::gun(
                                    gun_local,
                                    gun_base,
                                    traverse,
                                    gun_position,
                                    shell_damage,
                                    shell_ranges,
                                    shell_effects,
                                )
                            })
                        {
                            performance.barrel_tip_z = match gun_armor.get(&(id, gun)) {
                                Some(part) => Some(part.mesh.bounds[1].z),
                                None => {
                                    battle_performance::collision_bounds(fs, gun_local, gun_base)?
                                        .map(|[_, max]| max.z)
                                }
                            };
                            if gun_local
                                .and_then(|gun| gun.get_child_element("autoShoot"))
                                .or_else(|| gun_base.get_child_element("autoShoot"))
                                .is_some()
                            {
                                performance.overturned_shot_interval_factor =
                                    overturned_shot_interval;
                            }
                            performance.shell_ballistics = ballistics;
                            gun_performance.insert((id, gun), performance);
                        }
                        let total: u64 = defaults.iter().map(|(_, n)| u64::from(*n)).sum();
                        if let Some((_, first)) = defaults.first_mut() {
                            *first = u32::try_from(
                                (u64::from(*first) + u64::from(capacity)).saturating_sub(total),
                            )?;
                        }
                        let prices = defaults
                            .iter()
                            .filter_map(|(id, _)| Some((*id, *shell_prices.get(id)?)))
                            .collect();
                        ammunition.insert(
                            (id, gun),
                            AmmunitionRules {
                                capacity,
                                defaults,
                                prices,
                                gold_to_credits: super::shop::AMMO_EXCHANGE_RATE,
                            },
                        );
                        if let Some(local) = gun_local {
                            read_research(
                                local,
                                &modules,
                                nation_id,
                                &[gun, id],
                                &mut rules.research,
                            )?;
                        }
                    }
                    rules.turret_guns.insert(id, compatible);
                }
                if let Some(local) = local {
                    read_research(local, &modules, nation_id, &[id], &mut rules.research)?;
                }
            }
        }
        let mut requirements: BTreeMap<i32, BTreeSet<i32>> = BTreeMap::new();
        for step in &rules.research {
            requirements
                .entry(step.item)
                .or_default()
                .extend(step.prerequisites.iter().copied());
        }
        for _ in 0..requirements.len() {
            let previous = requirements.clone();
            for deps in requirements.values_mut() {
                for id in deps.clone() {
                    if let Some(inherited) = previous.get(&id) {
                        deps.extend(inherited);
                    }
                }
            }
            if requirements == previous {
                break;
            }
        }
        for step in &mut rules.research {
            step.prerequisites = requirements
                .get(&step.item)
                .into_iter()
                .flatten()
                .copied()
                .collect();
        }
        let factor = |name, default| {
            vehicle
                .get_child_float(name)
                .filter(|value| value.is_finite() && *value >= 0.0)
                .unwrap_or(default)
        };
        Ok(Self {
            economics: crate::BattleEconomics {
                repair_per_hp: factor("repairCost", 0.0),
                module_repair_per_hp: vehicle
                    .get_child_element("hull")
                    .and_then(|hull| component_cost(hull, "ammoBayHealth"))
                    .map(|cost| (Device::AmmoRack, cost))
                    .into_iter()
                    .collect(),
                crew_xp_factor: factor("crewXpFactor", 1.0),
                premium_xp_percent: (factor("premiumVehicleXPFactor", 0.0) * 100.0).round() as u32,
            },
            module_repair,
            rules,
            ammunition,
            module_name_keys,
            shell_name_keys,
            exterior_slots,
            chassis_exteriors,
            training_health,
            hull_armor,
            chassis_armor,
            turret_armor,
            turret_bounds,
            gun_armor,
            artillery,
            speed_limits,
            rotation_is_still,
            hydraulic_siege,
            hull_traverse,
            chassis_mobility,
            engine_power_hp,
            devices,
            gunner_materials: armor.crew_materials(&stock.crew_roles, 4),
            commander_material: armor.crew_materials(&stock.crew_roles, 1).first().copied(),
            seat_materials: armor.crew_seat_materials(&stock.crew_roles),
            hull_positions,
            turret_position,
            gun_performance,
            hull_bounds,
            concealment,
            camouflage_bonus: visibility_delta("camouflageBonus"),
            custom_default_camouflage: vehicle
                .get_child_boolean("customDefaultCamouflage")
                .unwrap_or(false),
            fire_penalty: visibility_delta("firePenalty"),
            concealment_device_overrides,
            turret_vision,
            radio_ranges,
            firing_concealment,
        })
    }

    pub fn project(&self, descr: &mut VehicleDescr, installed: &ModuleLoadout) -> Result<()> {
        for (&kind, &id) in installed {
            anyhow::ensure!(
                self.rules.modules.get(&id).is_some_and(|m| m.kind == kind),
                "Invalid saved module"
            );
            let id = IntCompactDescr::from_int(i64::from(id)).id;
            match kind {
                ModuleKind::Chassis => descr.chassis = id,
                ModuleKind::Turret => descr.turret = id,
                ModuleKind::Gun => descr.gun = id,
                ModuleKind::Engine => descr.engine = id,
                ModuleKind::FuelTank => descr.fuel_tank = id,
                ModuleKind::Radio => descr.radio = id,
            }
        }
        Ok(())
    }
}

fn paint_regions(part: Option<&Element>) -> impl Iterator<Item = PaintRegion> + '_ {
    part.and_then(|part| {
        part.get_child_value_at(&["customization", "customizableVehicleAreas", "paint"])
    })
    .and_then(|areas| areas.as_string())
    .unwrap_or_default()
    .split_whitespace()
    .filter_map(super::cosmetic_catalog::paint_region)
}

fn has_effect_slot(part: Option<&Element>) -> bool {
    // Vehicle falls back to the style anchor when there is no explicit effect anchor.
    part.and_then(|part| part.get_child_element("customizationSlots"))
        .into_iter()
        .flat_map(Element::iter_child_elements)
        .any(|(_, slot)| matches!(slot.get_child_string("slotType"), Some("style" | "effect")))
}

fn stat_tracker_slots(part: Option<&Element>) -> impl Iterator<Item = u16> {
    part.and_then(|part| part.get_child_element("customizationSlots"))
        .into_iter()
        .flat_map(Element::iter_child_elements)
        .filter(|(_, slot)| {
            slot.get_child_string("slotType") == Some("statTracker")
                && user_customization_slot(slot)
        })
        .filter_map(|(_, slot)| u16::try_from(slot.get_child_integer("slotId")?).ok())
}

fn attachment_slots(part: Option<&Element>) -> impl Iterator<Item = (u16, AttachmentSlot)> {
    part.and_then(|part| part.get_child_element("customizationSlots"))
        .into_iter()
        .flat_map(Element::iter_child_elements)
        .filter_map(|(_, slot)| {
            if slot.get_child_string("slotType") != Some("attachment")
                || !user_customization_slot(slot)
            {
                return None;
            }
            let id = u16::try_from(slot.get_child_integer("slotId")?).ok()?;
            let apply_type = slot
                .get_child_string("applyType")
                .unwrap_or_default()
                .to_owned();
            let scale = super::cosmetic_catalog::attachment_scale(slot.get_child_string("size"))?;
            Some((id, AttachmentSlot { apply_type, scale }))
        })
}

fn user_customization_slot(slot: &Element) -> bool {
    !item_defs::xml_flag(slot, "hiddenForUser")
        && slot
            .get_child_string("compatibleModels")
            .is_none_or(|models| models.split_whitespace().any(|model| model == "default"))
}

fn projection_decal_slots(
    part: Option<&Element>,
) -> impl Iterator<Item = (u16, ProjectionDecalSlot)> {
    part.and_then(|part| part.get_child_element("customizationSlots"))
        .into_iter()
        .flat_map(Element::iter_child_elements)
        .filter_map(|(_, slot)| {
            if slot.get_child_string("slotType") != Some("projectionDecal")
                || !user_customization_slot(slot)
            {
                return None;
            }
            let id = u16::try_from(slot.get_child_integer("slotId")?).ok()?;
            let forms = slot
                .get_child_string("tags")
                .unwrap_or_default()
                .split_whitespace()
                .filter(|tag| tag.starts_with("formfactor_"))
                .map(str::to_owned)
                .collect();
            Some((
                id,
                ProjectionDecalSlot {
                    forms,
                    vertical_mirror: item_defs::xml_flag(slot, "verticalMirror"),
                },
            ))
        })
}

fn inscription_slots(part: Option<&Element>) -> usize {
    let Some(part) = part else { return 0 };
    if let Some(slots) = part.get_child_element("emblemSlots") {
        return slots
            .iter_child_elements()
            .filter(|(name, _)| *name == "inscription")
            .count();
    }
    part.get_child_element("customizationSlots")
        .into_iter()
        .flat_map(Element::iter_child_elements)
        .filter(|(_, slot)| slot.get_child_string("slotType") == Some("inscription"))
        .count()
}

fn read_research(
    xml: &Element,
    index: &VehicleModuleIndex,
    nation: u8,
    prerequisites: &[i32],
    steps: &mut Vec<ResearchStep>,
) -> Result<()> {
    for unlock in index.research_unlocks(xml)? {
        anyhow::ensure!(unlock.cost >= 0, "Negative research cost");
        steps.push(ResearchStep {
            item: component_descriptor(unlock.section, nation, unlock.id).to_int() as i32,
            xp: unlock.cost,
            prerequisites: prerequisites.to_vec(),
        });
    }
    Ok(())
}

fn component_descriptor(section: VehicleSection, nation: u8, id: u16) -> IntCompactDescr {
    use super::items::item_type;
    let item_type = match section {
        VehicleSection::Vehicles => item_type::VEHICLE,
        VehicleSection::Chassis => item_type::CHASSIS,
        VehicleSection::Turrets => item_type::TURRET,
        VehicleSection::Guns => item_type::GUN,
        VehicleSection::Engines => item_type::ENGINE,
        VehicleSection::FuelTanks => item_type::FUEL_TANK,
        VehicleSection::Radios => item_type::RADIO,
        VehicleSection::Shells => item_type::SHELL,
    };
    IntCompactDescr {
        item_type,
        nation,
        id,
    }
}

pub(super) fn loadout(descr: &VehicleDescr) -> ModuleLoadout {
    descr
        .module_int_descrs()
        .into_iter()
        .filter_map(|cd| Some((module_kind(cd.item_type).ok()?, cd.to_int() as i32)))
        .collect()
}

fn valid_cost(value: &f32) -> bool {
    value.is_finite() && *value >= 0.0
}

fn component_cost(part: &Element, name: &str) -> Option<f32> {
    part.get_child_element(name)?
        .get_child_float("repairCost")
        .filter(valid_cost)
}

fn module_kind(kind: u8) -> Result<ModuleKind> {
    Ok(match kind {
        2 => ModuleKind::Chassis,
        3 => ModuleKind::Turret,
        4 => ModuleKind::Gun,
        5 => ModuleKind::Engine,
        6 => ModuleKind::FuelTank,
        7 => ModuleKind::Radio,
        _ => anyhow::bail!("Invalid module kind"),
    })
}
