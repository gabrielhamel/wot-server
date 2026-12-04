use super::{ArmorHit, ArmorOutcome, ArmorPath, ArmorPoses, ImpactArmor, Shot, Surface, Tank};
use crate::domain::{
    devices::{DEVICE_STRIKE_CAPACITY, DeviceStrike},
    parameters::BattleParameters,
};
use glam::Vec3;
use std::collections::BTreeMap;
use wot_shared_kernel::{Device, ExplosiveShell, MaterialMask, shell_value_at_distance};

#[derive(Default)]
pub(crate) struct BlastDevices(BTreeMap<Device, (Surface, u16)>);

impl BlastDevices {
    pub fn sample(
        &mut self,
        path: &ArmorPath,
        shell: ExplosiveShell,
        nominal_damage: f32,
        internal_reach: f32,
        protected: MaterialMask,
    ) {
        self.sample_surfaces(
            path.surfaces.iter().copied(),
            shell,
            nominal_damage,
            internal_reach,
            protected,
        );
    }

    pub(super) fn sample_surfaces(
        &mut self,
        surfaces: impl Iterator<Item = Surface>,
        shell: ExplosiveShell,
        nominal_damage: f32,
        internal_reach: f32,
        protected: MaterialMask,
    ) {
        let mut absorbed_mm = 0.0;
        let mut entered = false;
        let mut passed = Vec::new();
        for surface in surfaces {
            let distance = surface.distance;
            if distance > shell.artillery_radius || (entered && distance > internal_reach) {
                break;
            }
            let plate = surface.plate;
            if !surface.first_contact(&mut passed) {
                continue;
            }
            if plate.damage_factor > 0.0 && plate.device.is_none() {
                if entered {
                    break;
                }
                entered = true;
                absorbed_mm += surface.blast_armor_mm;
                continue;
            }
            if let Some(device) = plate
                .device
                .filter(|_| !protected.contains(surface.material))
            {
                let falloff = 1.0 - (1.0 - shell.edge_factor) * distance / shell.artillery_radius;
                let damage = (nominal_damage * shell.splash_factor * falloff
                    - (absorbed_mm + plate.thickness_mm) * shell.armor_absorption)
                    .round() as u16;
                self.include(device.device, surface, damage);
            }
            absorbed_mm += plate.thickness_mm;
        }
    }

    fn include(&mut self, device: Device, surface: Surface, damage: u16) {
        if damage > 0
            && self
                .0
                .get(&device)
                .is_none_or(|(_, previous)| damage > *previous)
        {
            self.0.insert(device, (surface, damage));
        }
    }

    pub fn strikes(
        self,
        shot: &Shot,
        parameters: &BattleParameters,
    ) -> [Option<DeviceStrike>; DEVICE_STRIKE_CAPACITY] {
        let mut strikes = [None; DEVICE_STRIKE_CAPACITY];
        for (_, (surface, damage)) in self.0 {
            shot.record_device_damage(surface, true, damage, &mut strikes, parameters);
        }
        strikes
    }
}

#[derive(Clone, Copy)]
pub(crate) struct BlastTarget<'a> {
    pub tank: &'a Tank,
    pub armor: &'a ImpactArmor,
    pub poses: ArmorPoses,
}

struct InteriorBlast {
    axis: Vec3,
    cone_cos: f32,
    radius: f32,
    damage: f32,
    falloff_per_metre: f32,
    armor_absorption: f32,
    pierced_armor_mm: f32,
    piercing: bool,
    protected: MaterialMask,
}

type InteriorContacts = BTreeMap<(Device, u8, u32), Vec<(Surface, u16)>>;

impl InteriorBlast {
    fn sample(&self, surfaces: impl Iterator<Item = Surface>, candidates: &mut InteriorContacts) {
        let mut absorbed_mm = self.pierced_armor_mm;
        let mut visits = BTreeMap::new();
        let mut seen = Vec::new();
        for contact in surfaces {
            if contact.distance > self.radius {
                break;
            }
            if !contact.first_contact(&mut seen) {
                continue;
            }
            if contact.plate.damage_factor > 0.0 && contact.plate.device.is_none() {
                break;
            }
            absorbed_mm += contact.plate.thickness_mm;
            if let Some(device) = contact.plate.device
                && !self.protected.contains(contact.material)
            {
                let falloff = 1.0 - self.falloff_per_metre * contact.distance;
                let damage =
                    (self.damage * falloff - absorbed_mm * self.armor_absorption).round() as u16;
                if damage > 0 {
                    let key = (device.device, contact.segment.part, contact.material);
                    let visit = visits.entry(key).or_insert(0);
                    let contacts = candidates.entry(key).or_default();
                    if let Some(previous) = contacts.get_mut(*visit) {
                        if damage > previous.1 {
                            *previous = (contact, damage);
                        }
                    } else {
                        contacts.push((contact, damage));
                    }
                    *visit += 1;
                }
            }
            if !self.piercing && contact.plate.thickness_mm > 0.0 {
                break;
            }
        }
    }
}

impl Shot {
    pub(super) fn resolve_interior_blast(
        &self,
        hit: &mut ArmorHit,
        shell: ExplosiveShell,
        entry: Surface,
        onward: &[Surface],
        target: Option<BlastTarget<'_>>,
        parameters: &BattleParameters,
    ) {
        let travel = self.travelled + entry.distance;
        let normal = if self.direction.dot(entry.normal) >= 0.0 {
            entry.normal
        } else {
            -entry.normal
        };
        let damage = |curve| shell_value_at_distance(curve, travel) * self.damage_roll;
        let blast = match hit.outcome {
            ArmorOutcome::Penetrated => InteriorBlast {
                axis: normal,
                cone_cos: 0.0,
                radius: shell.explosion_radius,
                damage: damage(self.ballistics.device_damage),
                falloff_per_metre: (1.0 - shell.edge_factor)
                    / shell.explosion_radius.max(f32::MIN_POSITIVE),
                armor_absorption: shell.armor_absorption,
                pierced_armor_mm: 0.0,
                piercing: true,
                protected: self.ballistics.device_protection.direct,
            },
            ArmorOutcome::Spall => InteriorBlast {
                axis: normal,
                cone_cos: shell.spall_cone_cos,
                radius: shell.spall_radius,
                damage: damage(shell.spall_device_damage),
                falloff_per_metre: 0.0,
                armor_absorption: 0.0,
                pierced_armor_mm: 0.0,
                piercing: shell.piercing_spalls,
                protected: self.ballistics.device_protection.indirect,
            },
            ArmorOutcome::Blocked | ArmorOutcome::DirectBlast if shell.artillery_radius > 0.0 => {
                InteriorBlast {
                    axis: self.direction,
                    cone_cos: (parameters.artillery_blast_cone_degrees * 0.5)
                        .to_radians()
                        .cos(),
                    radius: shell.artillery_radius.min(
                        self.ballistics.caliber_mm
                            * (parameters.internal_projectile_range_calibers / 1000.0),
                    ),
                    damage: damage(self.ballistics.device_damage) * shell.splash_factor,
                    falloff_per_metre: (1.0 - shell.edge_factor) / shell.artillery_radius,
                    armor_absorption: shell.armor_absorption,
                    pierced_armor_mm: entry.blast_armor_mm,
                    piercing: true,
                    protected: self.ballistics.device_protection.indirect,
                }
            }
            _ => return,
        };
        if blast.radius <= 0.0 || blast.damage <= 0.0 {
            return;
        }
        let mut candidates = InteriorContacts::new();
        if self.direction.dot(blast.axis) >= blast.cone_cos {
            blast.sample(
                onward.iter().map(|&contact| Surface {
                    distance: contact.distance - entry.distance,
                    ..contact
                }),
                &mut candidates,
            );
        }
        if let Some(target) = target {
            let origin = self.origin + self.direction * entry.distance;
            for point in target.armor.blast_sample_points(target.tank, target.poses) {
                let Some(direction) = (point - origin).try_normalize() else {
                    continue;
                };
                if direction.dot(blast.axis) < blast.cone_cos || direction.dot(normal) < 0.0 {
                    continue;
                }
                // Start outside the entry plane so the mesh intersection remains stable at the surface.
                const ORIGIN_TOLERANCE: f32 = 0.001;
                let probe = Shot {
                    origin: origin - direction * ORIGIN_TOLERANCE,
                    direction,
                    ..*self
                };
                let radius = blast.radius + ORIGIN_TOLERANCE;
                if let Some(path) =
                    probe.swept_armor_path(target.tank, target.poses, target.poses, radius, radius)
                {
                    let interior = path
                        .surfaces
                        .into_iter()
                        .filter(|surface| {
                            surface.distance > ORIGIN_TOLERANCE * 2.0
                                || (surface.material, surface.segment.part)
                                    != (entry.material, entry.segment.part)
                        })
                        .map(|contact| Surface {
                            distance: (contact.distance - ORIGIN_TOLERANCE).max(0.0),
                            ..contact
                        });
                    blast.sample(interior, &mut candidates);
                }
            }
        }
        hit.explosion_reached_device = !candidates.is_empty();
        let mut contacts: Vec<_> = candidates.into_values().flatten().collect();
        contacts.sort_by(|(near, _), (far, _)| near.distance.total_cmp(&far.distance));
        for (contact, damage) in contacts {
            self.record_device_damage(contact, true, damage, &mut hit.devices, parameters);
        }
    }
}
