use anyhow::{Context, Result};
use wot_resources::{
    NATIONS, ResourceBundle,
    catalog::{
        CombatModels, GunGeometry, VehicleSection, module_vector, shell_damage, shell_range,
        track_carrying_point, turret_position,
    },
};
use wot_shared_kernel::ShellKind;

use crate::domain::{Loadout, PitchLimit, ShellFamily, ShellRange};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct EquippedVehicle {
    vehicle: u32,
    chassis: i32,
    turret: i32,
    gun: i32,
}

impl EquippedVehicle {
    pub(super) fn from_loadout(loadout: &wot_bot_protocol::Loadout) -> Option<Self> {
        let vehicle = u32::try_from(loadout.vehicle_type_id?).ok()?;
        if vehicle & 15 != 1 {
            return None;
        }
        let fittings = loadout.fittings.as_ref()?;
        Some(Self {
            vehicle,
            chassis: fittings.chassis?,
            turret: fittings.turret?,
            gun: fittings.gun?,
        })
    }

    pub(super) fn read(self, resources: &ResourceBundle, models: &CombatModels) -> Result<Loadout> {
        let nation_id = (self.vehicle >> 4) & 15;
        let nation = NATIONS
            .get(nation_id as usize)
            .context("Unknown vehicle nation")?;
        let id = u16::try_from(self.vehicle >> 8)?;
        let (source, name) = resources
            .vehicle_catalog_by_id(nation, id)
            .context("Unknown vehicle")?;
        let modules = source.module_index()?;
        let mut stock = Loadout {
            artillery: modules
                .vehicle_tags(&name)
                .split_whitespace()
                .any(|tag| tag == "SPG"),
            ..Default::default()
        };
        let compact = |id: u16, kind| (i32::from(id) << 8) | ((nation_id as i32) << 4) | kind;
        let definition = source.vehicle(&name)?;
        let chassis = modules
            .mounted_modules(VehicleSection::Chassis, &definition)
            .flatten()
            .find(|module| compact(module.id, 2) == self.chassis)
            .context("Unknown equipped chassis")?;
        stock.track_half_width = track_carrying_point(chassis.local, chassis.base)
            .context("Missing equipped chassis width")?
            .x;
        stock.gun_pivot = module_vector(chassis.local, chassis.base, "hullPosition")
            .zip(
                definition
                    .get_child_element("hull")
                    .and_then(turret_position),
            )
            .map(|(hull, turret)| hull + turret);
        let turret = modules
            .mounted_modules(VehicleSection::Turrets, &definition)
            .flatten()
            .find(|module| compact(module.id, 3) == self.turret)
            .context("Unknown equipped turret")?;
        let gun = modules
            .turret_guns(&turret)?
            .flatten()
            .find(|module| compact(module.id, 4) == self.gun)
            .context("Unknown equipped gun")?;
        let gun_position = module_vector(turret.local, turret.base, "gunPosition");
        let geometry =
            GunGeometry::read(gun.local, gun.base, gun_position).context("Missing gun geometry")?;
        let pitch_limit = |(yaw_fraction, radians)| PitchLimit {
            yaw_fraction,
            radians,
        };
        stock.shot_position = geometry.shot_position;
        stock.gun_yaw_limits = geometry.yaw_limits.map(|[min, max]| (min, max));
        stock.gun_min_pitch = geometry.min_pitch.into_iter().map(pitch_limit).collect();
        stock.gun_max_pitch = geometry.max_pitch.into_iter().map(pitch_limit).collect();
        let scenery = resources.destructible_shot_rules()?;
        let local = gun.local.and_then(|d| d.get_child_element("shots"));
        let shared = gun.shared.and_then(|d| d.get_child_element("shots"));
        for (name, _) in local
            .or(shared)
            .into_iter()
            .flat_map(|shots| shots.iter_children_all())
        {
            let Ok((id, shell)) = modules.shell(name) else {
                continue;
            };
            let local = local.and_then(|shots| shots.get_child_element(name));
            let shared = shared.and_then(|shots| shots.get_child_element(name));
            let Some(metres) = shell_range(local, shared) else {
                continue;
            };
            let Some(profile) = models.shell_ballistics(local, shared, shell, stock.artillery)
            else {
                continue;
            };
            let damage = shell_damage(local, shared, shell).unwrap_or_default();
            let shell = compact(id, 10);
            stock.shell_ranges.push(ShellRange {
                shell,
                metres: metres.min(profile.damage_limited_range),
                speed_mps: profile.speed,
                gravity_mps2: profile.gravity,
                family: match profile.kind {
                    ShellKind::ArmorPiercing => ShellFamily::Ap,
                    ShellKind::HollowCharge { .. } => ShellFamily::Heat,
                    ShellKind::HighExplosive { .. } => ShellFamily::He,
                    ShellKind::Other => ShellFamily::Unknown,
                },
                penetration_mm: profile.penetration_mm,
                penetration_spread: Some(profile.penetration_randomization),
                uniform_penetration: profile.uniform_penetration,
                ricochet_cos: profile.ricochet_cos,
                obstacle_damage_hp: profile.obstacle_damage_hp(damage),
                obstacle_penetration: profile.penetrates_obstacles(),
                max_obstacle_health_hp: scenery.max_health,
                obstacle_penetration_loss_mm: profile
                    .obstacle_penetration_loss
                    .unwrap_or_else(|| scenery.loss_mm(None, profile.penetration_mm[0])),
            });
        }
        Ok(stock)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_bot_protocol as api;
    use wot_screenplay::Actor;

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn equipped_vehicle_identifiers_resolve_gun_geometry_and_chassis_from_client_resources() {
        let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(std::path::Path::new(&path)).unwrap();
        let mechanic = Actor::named("Mechanic").who_can(CombatModels::load(&resources).unwrap());
        let stock = resources.stock_vehicle("ussr", "R02_SU-85").unwrap();
        let compact = |id: u16, kind| (i32::from(id) << 8) | (i32::from(stock.nation) << 4) | kind;
        let wire = api::Loadout {
            vehicle_type_id: Some(i64::from(compact(stock.type_id, 1))),
            fittings: Some(api::InstalledFittings {
                chassis: Some(compact(stock.chassis, 2)),
                turret: Some(compact(stock.turret, 3)),
                gun: Some(compact(stock.gun, 4)),
                ..Default::default()
            }),
            ..Default::default()
        };
        let equipped = EquippedVehicle::from_loadout(&wire).unwrap();
        let loadout = mechanic
            .asks(|models| equipped.read(&resources, models))
            .unwrap();
        let (left, right) = loadout.gun_yaw_limits.unwrap();
        assert!(left < 0.0 && right > 0.0 && right - left < std::f32::consts::PI);
        assert!(loadout.gun_min_pitch.len() >= 2 && loadout.gun_max_pitch.len() >= 2);
        assert!(loadout.gun_pivot.unwrap().length() > 0.0);
        assert!(loadout.shot_position.unwrap().is_finite());
        assert!(loadout.track_half_width > 0.0);
        let (source, _) = resources
            .vehicle_catalog_by_id("ussr", stock.type_id)
            .unwrap();
        let guns = source.section(VehicleSection::Guns).unwrap();
        let shells = source.section(VehicleSection::Shells).unwrap();
        let factor = resources
            .armor_definitions()
            .unwrap()
            .unwrap()
            .projectile_speed_factor;
        let shots = guns
            .get_child_element("shared")
            .unwrap()
            .get_child_element("_85mm_D-5S")
            .unwrap()
            .get_child_element("shots")
            .unwrap();
        let scenery = resources.destructible_shot_rules().unwrap();
        for shell_name in ["_85mm_UBR_365K_SU_85", "_85mm_UBR_365P_SU_85"] {
            let shot = shots.get_child_element(shell_name).unwrap();
            let shell_id = shells
                .get_child_element(shell_name)
                .unwrap()
                .get_child_integer("id")
                .unwrap();
            let shell = compact(u16::try_from(shell_id).unwrap(), 10);
            let round = loadout
                .shell_ranges
                .iter()
                .find(|round| round.shell == shell)
                .unwrap();
            assert!(round.obstacle_penetration);
            assert_eq!(round.max_obstacle_health_hp, scenery.max_health);
            assert_eq!(
                round.obstacle_penetration_loss_mm,
                scenery.loss_mm(None, round.penetration_mm[0])
            );
            assert_eq!(round.metres, shot.get_child_float("maxDistance").unwrap());
            assert_eq!(
                round.speed_mps,
                shot.get_child_float("speed").unwrap() * factor
            );
            assert_eq!(
                round.gravity_mps2,
                shot.get_child_float("gravity").unwrap() * factor.powi(2)
            );
        }
        assert!(
            mechanic
                .asks(|models| EquippedVehicle {
                    chassis: equipped.gun,
                    ..equipped
                }
                .read(&resources, models))
                .is_err()
        );
    }
}
