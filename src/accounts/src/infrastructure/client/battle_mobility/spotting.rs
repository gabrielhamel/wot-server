use super::{BattleCrew, BattleMobility, CatalogVehicle, Element, Vehicle, perk, raw_id};
use std::sync::Arc;
use wot_resources::ResourceBundle;
use wot_shared_kernel::{SpottingCrew, SpottingPerks, SpottingSeat, VehicleSpotting};

pub(in crate::infrastructure::client) fn level_values(
    node: &Element,
    name: &str,
) -> Option<[f32; 2]> {
    let value = node.get_child_value(name)?;
    let levels = value
        .as_vec2()
        .map(|value| value.to_array())
        .or_else(|| value.as_float().map(|v| [v; 2]))?;
    levels.iter().all(|v| v.is_finite()).then_some(levels)
}

pub(super) struct VisionEquipment {
    archetype: String,
    optics: [f32; 2],
    binoculars: [f32; 2],
    activation_seconds: f32,
    concealment: [f32; 2],
    is_net: bool,
    moving: [f32; 2],
    foliage: [f32; 2],
    enemy_seconds: [f32; 2],
    own_seconds: [f32; 2],
    directive_optics: f32,
    directive_exhaust: f32,
    directive_camouflage: f32,
    directive_perk_multiplier: f32,
}

impl VisionEquipment {
    pub(super) fn read(item: &Element) -> Self {
        let neutral = Element::new();
        let script = item.get_child_element("script").unwrap_or(&neutral);
        let stat = |attribute, operation| {
            script
                .get_child_element("factors")?
                .iter_child_elements()
                .find_map(|(_, factor)| {
                    (factor.get_child_string("attribute")?.trim() == attribute
                        && factor.get_child_string("type")?.trim() == operation)
                        .then(|| level_values(factor, "valueByLevel"))
                        .flatten()
                })
        };
        let directive = script.get_child_element("level");
        let concealment = script
            .get_child_element("overridableFactors")
            .and_then(|factors| level_values(factors, "invisibilityBonus"));
        Self {
            archetype: item
                .get_child_string("archetype")
                .unwrap_or_default()
                .trim()
                .to_owned(),
            optics: stat("miscAttrs/circularVisionRadiusFactor", "mul").unwrap_or([1.0; 2]),
            binoculars: level_values(script, "circularVisionRadius").unwrap_or_default(),
            activation_seconds: script
                .get_child_float("activateWhenStillSec")
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or_default(),
            concealment: concealment.unwrap_or_default(),
            is_net: concealment.is_some() && script.get_child("activateWhenStillSec").is_some(),
            moving: stat("miscAttrs/demaskMovingFactor", "mul").unwrap_or([1.0; 2]),
            foliage: stat("miscAttrs/demaskFoliageFactor", "mul").unwrap_or([1.0; 2]),
            enemy_seconds: stat("miscAttrs/increaseEnemySpottingTime", "add").unwrap_or_default(),
            own_seconds: stat("miscAttrs/decreaseOwnSpottingTime", "add").unwrap_or_default(),
            directive_optics: directive
                .and_then(|node| node.get_child_float("factor"))
                .unwrap_or(1.0),
            directive_exhaust: directive
                .and_then(|node| level_values(node, "factors"))
                .map_or(0.0, |[add, _]| add),
            directive_perk_multiplier: script.get_child_float("perkLevelMultiplier").unwrap_or(1.0),
            directive_camouflage: script
                .get_child_float("efficiencyFactor")
                .unwrap_or_default(),
        }
    }
}

pub(super) fn load_perks(fs: &ResourceBundle) -> anyhow::Result<SpottingPerks> {
    let [
        recon,
        damaged_optics,
        mentor,
        awareness,
        jamming,
        interception,
        designated_target,
        threat_search,
    ] = fs
        .crew_skill_parameters([
            ("commander_eagleEye", "circularVisionRadius"),
            ("commander_eagleEye", "penaltyToDamagedSurveyingDevice"),
            ("commander_tutor", "woundedCrewEfficiency"),
            ("radioman_finder", "vehicleCircularVisionRadius"),
            ("radioman_interference", "vehicleOwnSpottingTime"),
            ("radioman_signalInterception", "commanderLampDelay"),
            ("gunner_rancorous", "vehicleEnemySpottingTime"),
            ("radioman_threatSearch", "vehicleCircularVisionRadius"),
        ])?
        .map(|per_level| per_level * 100.0);
    Ok(SpottingPerks {
        recon,
        damaged_optics: -damaged_optics,
        mentor,
        awareness,
        jamming,
        interception,
        designated_target,
        threat_search,
    })
}

impl BattleMobility {
    pub(super) fn apply_vision(
        &self,
        profile: &mut VehicleSpotting,
        vehicle: &Vehicle,
        catalog: &CatalogVehicle,
        crew: Option<&BattleCrew<'_>>,
        inventory_id: i64,
        equipment_crew_bonus: f32,
    ) -> Option<Arc<SpottingCrew>> {
        let mods = &mut profile.modifiers;
        let mut optics = 1.0;
        let mut binoculars = 0.0;
        for (&id, slot) in vehicle
            .equipment
            .iter()
            .zip(&catalog.supply_slots.optional_device_categories)
        {
            let Some(item) = self.devices.get(&raw_id(id)).filter(|_| id != 0) else {
                continue;
            };
            let device = &item.vision;
            let level = usize::from(
                item.categories
                    .iter()
                    .any(|category| slot.contains(category)),
            );
            optics *= device.optics[level];
            if device.binoculars[level] > 0.0 {
                binoculars = device.binoculars[level];
                mods.binocular_delay_seconds = device.activation_seconds;
            }
            mods.moving_target_factor *= device.moving[level];
            mods.foliage_factor *= device.foliage[level];
            mods.enemy_spotted_seconds += device.enemy_seconds[level];
            mods.own_spotted_seconds -= device.own_seconds[level];
            let bonus = catalog
                .modules
                .concealment_device_overrides
                .get(&device.archetype)
                .unwrap_or(&device.concealment)[level];
            if device.is_net {
                mods.camouflage_net_bonus = bonus;
                mods.net_delay_seconds = device.activation_seconds;
            } else {
                mods.static_concealment_bonus += bonus;
            }
        }
        let mut camouflage_directive = 0.0;
        let mut designated_directive = None;
        let mut optics_directive = 1.0;
        if let Some(item) = vehicle
            .directive
            .and_then(|id| self.supplies.get(&raw_id(id)))
        {
            match item.name.as_str() {
                "coatedOpticsBattleBooster" if optics > 1.0 => {
                    optics_directive = item.vision.directive_optics
                }
                "additInvisibilityDeviceBattleBooster" if mods.static_concealment_bonus > 0.0 => {
                    // The directive is independent of the competition between the exhaust and the net.
                    mods.static_concealment_bonus += item.vision.directive_exhaust;
                    mods.camouflage_net_bonus += item.vision.directive_exhaust;
                }
                "rancorousBattleBooster" => {
                    designated_directive = Some(item.vision.directive_perk_multiplier)
                }
                "camouflageBattleBooster" => {
                    camouflage_directive = item.vision.directive_camouflage
                }
                _ => {}
            }
        }
        mods.stationary_view_range = profile.view_range * binoculars * optics_directive;
        profile.view_range *= optics * optics_directive;
        let Some(crew) = crew else {
            profile.moving_concealment *= 0.57;
            profile.still_concealment *= 0.57;
            return None;
        };
        let seats = crew.roster.seats(inventory_id, catalog.crew_roles.len());
        let seats = catalog
            .crew_roles
            .iter()
            .zip(seats)
            .zip(&catalog.modules.seat_materials)
            .map(|((roles, id), &material)| {
                let member = id
                    .and_then(|id| crew.roster.members.get(&id))
                    .filter(|m| m.dismissed_at.is_none());
                let trained = member.filter(|_| id.is_some_and(|id| crew.trained.contains(&id)));
                let qualification = |role, skill| {
                    trained
                        .filter(|_| roles.contains(&role))
                        .map_or(0.0, |m| perk(m, skill, m.role))
                };
                SpottingSeat {
                    material,
                    occupied: member.is_some(),
                    commander: roles.first() == Some(&1),
                    radio_operator: roles.contains(&2),
                    gunner: roles.contains(&4),
                    efficiency: member.map_or(0.0, |m| {
                        m.training.efficiency_xp.min(super::MAX_EFFICIENCY_XP) as f32
                            / super::MAX_EFFICIENCY_XP as f32
                    }),
                    brothers_in_arms: trained.map_or(0.0, |m| perk(m, 9, m.role)),
                    camouflage: trained.map_or(0.0, |m| perk(m, 8, m.role)),
                    can_use_camouflage_directive: member
                        .is_some_and(|m| m.training.can_use_perk_directive(8, m.role, roles)),
                    can_use_designated_directive: member
                        .is_some_and(|m| m.training.can_use_perk_directive(40, m.role, roles)),
                    training: SpottingPerks {
                        recon: qualification(1, 17),
                        mentor: qualification(1, 16),
                        awareness: qualification(2, 54),
                        jamming: qualification(2, 57),
                        interception: qualification(2, 58),
                        designated_target: qualification(4, 40),
                        threat_search: qualification(2, 62),
                        ..Default::default()
                    },
                }
            })
            .collect();
        let crew = Arc::new(SpottingCrew {
            seats,
            equipment_bonus: equipment_crew_bonus / 100.0,
            camouflage_directive,
            designated_directive,
            coefficients: self.vision_skills,
            equipment: *profile,
        });
        *profile = crew.effective_profile(|_| false, false);
        Some(crew)
    }
}
