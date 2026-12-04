use wot_shared_kernel::collision::{clip_ray, triangle_distance};
mod blast;
mod impact;
pub(crate) use blast::BlastDevices;
pub(crate) use impact::ImpactArmor;

use super::{
    devices::{DEVICE_STRIKE_CAPACITY, DeviceStrike, TRACKS},
    parameters::BattleParameters,
    vehicle::{Shot, Tank},
};
use glam::{Quat, Vec3};
use wot_shared_kernel::{
    ArmorPlate, Device, EngineCompartment, ShellKind, shell_value_at_distance,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArmorOutcome {
    Penetrated,
    Blocked,
    Ricochet,
    ScreenPenetrated,
    ScreenBlocked,
    Spall,
    DirectBlast,
}

impl ArmorOutcome {
    pub fn name(self) -> &'static str {
        match self {
            Self::Penetrated => "penetrated",
            Self::Blocked => "armor_blocked",
            Self::Ricochet => "ricochet",
            Self::ScreenPenetrated => "screen_penetrated",
            Self::ScreenBlocked => "screen_blocked",
            Self::Spall => "spall",
            Self::DirectBlast => "direct_blast",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ImpactSegment {
    pub part: u8,
    pub start: [u8; 3],
    pub end: [u8; 3],
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ArmorHit {
    pub distance: f32,
    pub segment: ImpactSegment,
    pub material: u32,
    pub outcome: ArmorOutcome,
    pub first_pierced_screen: Option<ImpactSegment>,
    pub device_pierced: bool,
    pub device_blocked: bool,
    pub damage: u16,
    reflected: Option<Vec3>,
    pub devices: [Option<DeviceStrike>; DEVICE_STRIKE_CAPACITY],
    pub thickness_mm: f32,
    effective_mm: f32,
    remaining_mm: f32,
}

pub(crate) type ArmorMaterial = (u8, u32);

pub(crate) struct ArmorPath {
    surfaces: Vec<Surface>,
    external_limit: f32,
}

impl ArmorPath {
    pub fn exposed_blast_armor(&self) -> Option<(f32, f32)> {
        let mut armor_mm = 0.0;
        let mut passed = Vec::new();
        for contact in &self.surfaces {
            if !contact.first_contact(&mut passed) {
                continue;
            }
            armor_mm += contact.blast_armor_mm;
            if contact.plate.damage_factor > 0.0 {
                return Some((contact.distance, armor_mm));
            }
        }
        None
    }

    pub fn first_distance(&self) -> f32 {
        self.surfaces
            .first()
            .map_or(f32::INFINITY, |surface| surface.distance)
    }

    pub fn limit_external_contacts(&mut self, step: f32) {
        self.external_limit = self.external_limit.min(step);
    }

    pub fn skip_gun(&mut self) {
        const GUN_PART: u8 = 3;
        self.surfaces
            .retain(|surface| surface.segment.part != GUN_PART);
    }

    pub fn skip_pierced_screens(&mut self, materials: &[ArmorMaterial]) {
        self.surfaces.retain(|surface| {
            surface.plate.damage_factor > 0.0
                || !surface.plate.once
                || !materials.contains(&(surface.segment.part, surface.material))
        });
    }

    pub fn pierced_screens(&self, distance: f32) -> impl Iterator<Item = ArmorMaterial> + '_ {
        self.surfaces
            .iter()
            .take_while(move |surface| surface.distance <= distance)
            .filter(|surface| surface.plate.once && surface.plate.damage_factor <= 0.0)
            .map(|surface| (surface.segment.part, surface.material))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ArmorPoses([(Vec3, Quat); 4]);

impl Tank {
    fn armor_component(&self, part: usize) -> Option<&wot_shared_kernel::MountedArmor> {
        self.performance
            .as_ref()?
            .armor
            .get(part)?
            .as_ref()
            .filter(|part| !part.mesh.triangles.is_empty())
    }

    fn solid_bounds(&self, part: usize) -> Option<[Vec3; 2]> {
        self.armor_component(part)
            .map(|part| part.mesh.bounds)
            .or_else(|| {
                (part == 1).then(|| {
                    let (half, center) = self.collision_extents();
                    [center - half, center + half]
                })
            })
    }
}

impl ArmorPoses {
    pub fn of(tank: &Tank) -> Self {
        Self(std::array::from_fn(|index| {
            let offset = tank
                .armor_component(index)
                .map_or(Vec3::ZERO, |part| part.offset);
            tank.armor_pose(index, offset)
        }))
    }

    pub fn contains(&self, tank: &Tank, point: Vec3) -> bool {
        self.0
            .iter()
            .enumerate()
            .any(|(index, (origin, rotation))| {
                let Some([min, max]) = tank.solid_bounds(index) else {
                    return false;
                };
                let local = rotation.inverse() * (point - *origin);
                local.cmpge(min).all() && local.cmple(max).all()
            })
    }

    pub fn at(self, end: Self, fraction: f32) -> Self {
        if fraction == 0.0 || self == end {
            return self;
        }
        if fraction == 1.0 {
            return end;
        }
        Self(std::array::from_fn(|index| {
            let (origin, rotation) = self.0[index];
            let (end_origin, end_rotation) = end.0[index];
            (
                origin.lerp(end_origin, fraction),
                rotation.slerp(end_rotation, fraction),
            )
        }))
    }
}

struct ArmorRay {
    origin: Vec3,
    direction: Vec3,
    local_metres_per_metre: f32,
    start_rotation: Quat,
    end_rotation: Quat,
    local_step: f32,
}

impl ArmorRay {
    fn new(shot: &Shot, start: (Vec3, Quat), end: (Vec3, Quat), step: f32) -> Option<Self> {
        let (start_position, start_rotation) = start;
        let (end_position, end_rotation) = end;
        let origin = start_rotation.inverse() * (shot.origin - start_position);
        let direction = if start == end {
            start_rotation.inverse() * shot.direction
        } else {
            let endpoint = shot.origin + shot.direction * step;
            (end_rotation.inverse() * (endpoint - end_position) - origin) / step
        };
        let local_metres_per_metre = direction.length();
        Some(Self {
            origin,
            direction: direction.try_normalize()?,
            local_metres_per_metre,
            start_rotation,
            end_rotation,
            local_step: step * local_metres_per_metre,
        })
    }

    fn world_normal(&self, normal: Vec3, distance: f32) -> Vec3 {
        if self.start_rotation == self.end_rotation {
            return self.start_rotation * normal;
        }
        self.start_rotation.slerp(
            self.end_rotation,
            (distance / self.local_step).clamp(0.0, 1.0),
        ) * normal
    }
}

#[derive(Clone, Copy)]
struct Surface {
    distance: f32,
    segment: ImpactSegment,
    material: u32,
    plate: ArmorPlate,
    cosine: f32,
    normal: Vec3,
    track_damage_factor: f32,
    blast_armor_mm: f32,
}

impl Surface {
    fn first_contact(&self, seen: &mut Vec<ArmorMaterial>) -> bool {
        if self.plate.once {
            let key = (self.segment.part, self.material);
            if seen.contains(&key) {
                return false;
            }
            seen.push(key);
        }
        true
    }
}

impl Shot {
    pub fn launch_clearance(&self, tank: &Tank) -> f32 {
        ArmorPoses::of(tank)
            .0
            .into_iter()
            .enumerate()
            .filter_map(|(part, (origin, rotation))| {
                let inverse = rotation.inverse();
                let [_, exit] = clip_ray(
                    tank.solid_bounds(part)?,
                    inverse * (self.origin - origin),
                    inverse * self.direction,
                )?;
                Some(exit)
            })
            .fold(0.0, f32::max)
    }

    #[tracing::instrument(name = "battles.resolve_armor", skip_all, fields(
        ddd.bounded_context.name = "battles", input.target.entity_id = target_id,
        input.shell.caliber_mm = self.ballistics.caliber_mm, input.battle.combat_rng = parameters.combat_rng,
        input.shell.range_metres = self.max_distance,
        output.part.index = tracing::field::Empty, output.material.kind = tracing::field::Empty,
        output.plate.thickness_mm = tracing::field::Empty, output.plate.effective_mm = tracing::field::Empty,
        output.penetration.remaining_mm = tracing::field::Empty, output.damage = tracing::field::Empty,
        output.engine.damage_hp = tracing::field::Empty,
        output.fuel.damage_hp = tracing::field::Empty,
        output.tracks.left_damage_hp = tracing::field::Empty,
        output.tracks.right_damage_hp = tracing::field::Empty,
        output.outcome = tracing::field::Empty,
    ))]
    pub fn resolve_armor(
        &self,
        target_id: u32,
        path: &ArmorPath,
        parameters: &BattleParameters,
        roll_devices: bool,
    ) -> Option<ArmorHit> {
        let hit = self.resolve_surfaces_with_limit(
            &path.surfaces,
            parameters,
            path.external_limit,
            roll_devices,
        );
        if let Some(hit) = hit {
            let span = tracing::Span::current();
            span.record("output.part.index", hit.segment.part);
            span.record("output.material.kind", hit.material);
            span.record("output.plate.thickness_mm", hit.thickness_mm);
            span.record("output.plate.effective_mm", hit.effective_mm);
            span.record("output.penetration.remaining_mm", hit.remaining_mm);
            span.record("output.damage", hit.damage);
            for (device, attribute) in [
                (TRACKS[0], "output.tracks.left_damage_hp"),
                (TRACKS[1], "output.tracks.right_damage_hp"),
                (Device::Engine, "output.engine.damage_hp"),
                (Device::Fuel, "output.fuel.damage_hp"),
            ] {
                if let Some(strike) = hit
                    .devices
                    .iter()
                    .flatten()
                    .find(|strike| strike.device == device)
                {
                    span.record(attribute, strike.damage);
                }
            }
            span.record("output.outcome", hit.outcome.name());
        } else {
            tracing::Span::current().record("output.outcome", "miss");
        }
        hit
    }

    pub fn armor_contact_distance(
        &self,
        path: &ArmorPath,
        parameters: &BattleParameters,
    ) -> Option<f32> {
        self.resolve_surfaces_with_limit(&path.surfaces, parameters, path.external_limit, false)
            .map(|hit| hit.distance)
    }

    fn rolled_penetration_at(&self, distance: f32) -> f32 {
        shell_value_at_distance(self.ballistics.penetration_mm, self.travelled + distance)
            * self.penetration_roll
    }

    pub fn penetration_at(&self, distance: f32) -> f32 {
        let penetration = (self.rolled_penetration_at(distance) - self.penetration_loss).max(0.0);
        if let Some(origin) = self.heat_jet_origin
            && let ShellKind::HollowCharge { jet_loss_per_metre } = self.ballistics.kind
        {
            let gap = (self.travelled + distance - origin).max(0.0);
            return penetration * (1.0 - gap * jet_loss_per_metre).max(0.0);
        }
        penetration
    }

    pub fn continue_from(
        self,
        distance: f32,
        direction: Vec3,
        parameters: &BattleParameters,
    ) -> Option<Self> {
        let advance = distance + parameters.projectile_contact_clearance_metres;
        let max_distance = self.max_distance - advance;
        (max_distance > 0.0).then_some(Self {
            origin: self.origin
                + self.direction * distance
                + direction * parameters.projectile_contact_clearance_metres,
            travelled: self.travelled + advance,
            max_distance,
            direction,
            ..self
        })
    }

    fn account_for_screen(&mut self, hit: &ArmorHit) {
        self.penetration_loss =
            (self.rolled_penetration_at(hit.distance) - hit.remaining_mm).max(0.0);
        if matches!(self.ballistics.kind, ShellKind::HollowCharge { .. }) {
            self.heat_jet_origin = Some(self.travelled + hit.distance + hit.thickness_mm * 0.001);
        }
    }

    pub fn through_screen(mut self, hit: ArmorHit, parameters: &BattleParameters) -> Option<Self> {
        if hit.outcome != ArmorOutcome::ScreenPenetrated {
            return None;
        }
        if hit.remaining_mm <= 0.0
            && !matches!(
                self.ballistics.kind,
                ShellKind::HighExplosive {
                    shield_penetration: true,
                    ..
                }
            )
        {
            return None;
        }
        self.account_for_screen(&hit);
        self.continue_from(hit.distance, self.direction, parameters)
    }

    pub fn ricochet_from(self, hit: ArmorHit, parameters: &BattleParameters) -> Option<Self> {
        let mut shot = self.continue_from(hit.distance, hit.reflected?, parameters)?;
        if parameters.ricochet_range_calibers >= 0.0 {
            let limit = self.ballistics.caliber_mm * (parameters.ricochet_range_calibers / 1000.0)
                - parameters.projectile_contact_clearance_metres;
            if limit <= 0.0 {
                return None;
            }
            shot.max_distance = shot.max_distance.min(limit);
        }
        let retention = if matches!(self.ballistics.kind, ShellKind::ArmorPiercing) {
            parameters.ap_ricochet_penetration_retention
        } else {
            1.0
        };
        shot.penetration_loss +=
            (self.penetration_at(hit.distance) - hit.remaining_mm * retention).max(0.0);
        shot.ricocheted = true;
        Some(shot)
    }

    pub fn armor_path(&self, target: &Tank, range: f32) -> Option<ArmorPath> {
        let poses = ArmorPoses::of(target);
        self.swept_armor_path(target, poses, poses, 1.0, range)
    }

    pub fn fallback_hull_contact(
        &self,
        target: &Tank,
        start: ArmorPoses,
        end: ArmorPoses,
        step: f32,
        range: f32,
    ) -> Option<(f32, ImpactSegment)> {
        if target.armor_component(1).is_some() {
            return None;
        }
        let bounds = target.solid_bounds(1)?;
        let ray = ArmorRay::new(self, start.0[1], end.0[1], step)?;
        let [near, far] = clip_ray(bounds, ray.origin, ray.direction)?;
        let contact = near.max(0.0);
        let distance = contact / ray.local_metres_per_metre;
        (far >= 0.0 && distance <= range).then(|| {
            (
                distance,
                impact_segment(1, bounds, ray.origin, ray.direction, near, far, contact),
            )
        })
    }

    pub fn swept_armor_path(
        &self,
        target: &Tank,
        start: ArmorPoses,
        end: ArmorPoses,
        step: f32,
        range: f32,
    ) -> Option<ArmorPath> {
        let mut surfaces = Vec::new();
        let profile = target.performance.as_ref()?;
        for (index, mounted) in profile.armor.iter().enumerate() {
            let Some(mounted) = mounted else {
                continue;
            };
            let Some(ray) = ArmorRay::new(self, start.0[index], end.0[index], step) else {
                continue;
            };
            let origin = ray.origin;
            let direction = ray.direction;
            let range = range * ray.local_metres_per_metre;
            let bounds = mounted.mesh.bounds;
            let Some([near, far]) = clip_ray(bounds, origin, direction) else {
                continue;
            };
            if near > range || far < 0.0 {
                continue;
            }
            let mut first_hull = f32::INFINITY;
            for triangle in &mounted.mesh.triangles {
                let [a, b, c] = triangle.vertices;
                let Some(distance) = triangle_distance(a, b, c, origin, direction)
                    .filter(|&distance| distance <= range)
                else {
                    continue;
                };
                if triangle.plate.damage_factor > 0.0 {
                    first_hull = first_hull.min(distance);
                }
                let normal = (b - a).cross(c - a).normalize_or_zero();
                let segment =
                    impact_segment(index as u8, bounds, origin, direction, near, far, distance);
                let track_damage_factor = profile.mobility.track_damage.map_or(1.0, |tracks| {
                    let [rear, front] = tracks.protected_z;
                    let z = origin.z + direction.z * distance;
                    if index == 0 && (rear..=front).contains(&z) {
                        tracks.bulk_health_factor.recip()
                    } else {
                        1.0
                    }
                });
                let normal = ray.world_normal(normal, distance);
                let mut plate = triangle.plate;
                if let Some(device) = &mut plate.device
                    && matches!(device.device, Device::Crew(_))
                {
                    device.projectile_chance *= profile.crew_hit_chance_factor;
                    device.explosion_chance *= profile.crew_hit_chance_factor;
                }
                surfaces.push(Surface {
                    distance: distance / ray.local_metres_per_metre,
                    material: triangle.material,
                    plate,
                    cosine: normal.dot(self.direction).abs().clamp(0.0, 1.0),
                    normal,
                    track_damage_factor,
                    blast_armor_mm: plate.thickness_mm
                        * if plate.uses_spall_liner {
                            profile.ramming.armor_protection_factor
                        } else {
                            1.0
                        },
                    segment,
                });
            }
            if let Some(engine) = mounted.mesh.engine_compartment
                && let Some(compartment) = engine_bounds(bounds, engine, &target.parameters)
                && let Some([entry, exit]) = clip_ray(compartment, origin, direction)
            {
                let distance = entry.max(first_hull + 0.001);
                if distance < exit && distance <= range {
                    surfaces.push(Surface {
                        distance: distance / ray.local_metres_per_metre,
                        material: engine.material,
                        plate: ArmorPlate {
                            thickness_mm: 0.0,
                            uses_spall_liner: false,
                            damage_factor: 0.0,
                            angled: false,
                            ricochets: false,
                            caliber_ricochet: false,
                            caliber_normalization: false,
                            once: true,
                            device: Some(engine.device),
                        },
                        cosine: 1.0,
                        normal: Vec3::ZERO,
                        track_damage_factor: 1.0,
                        blast_armor_mm: 0.0,
                        segment: impact_segment(
                            index as u8,
                            bounds,
                            origin,
                            direction,
                            near,
                            far,
                            distance,
                        ),
                    });
                }
            }
        }
        surfaces.sort_unstable_by(|a, b| {
            a.distance
                .total_cmp(&b.distance)
                .then(a.segment.part.cmp(&b.segment.part))
                .then(a.material.cmp(&b.material))
        });
        surfaces.dedup_by(|a, b| {
            a.segment.part == b.segment.part
                && a.material == b.material
                && (a.distance - b.distance).abs() < 0.001
        });
        (!surfaces.is_empty()).then_some(ArmorPath {
            surfaces,
            external_limit: range,
        })
    }

    pub fn damage_at(&self, distance: f32) -> f32 {
        shell_value_at_distance(
            [f32::from(self.damage), self.ballistics.far_damage],
            self.travelled + distance,
        ) * self.damage_roll
    }

    #[cfg(test)]
    fn resolve_surfaces(
        &self,
        surfaces: &[Surface],
        parameters: &BattleParameters,
    ) -> Option<ArmorHit> {
        self.resolve_surfaces_with_limit(surfaces, parameters, f32::INFINITY, true)
    }

    fn resolve_surfaces_with_limit(
        &self,
        surfaces: &[Surface],
        parameters: &BattleParameters,
        external_limit: f32,
        roll_devices: bool,
    ) -> Option<ArmorHit> {
        let shell = self.ballistics;
        let mut projectile = *self;
        let mut last_hit = None;
        let mut first_pierced_screen = None;
        let mut device_pierced = false;
        let mut seen = Vec::new();
        let mut devices = [None; DEVICE_STRIKE_CAPACITY];
        for (index, &surface) in surfaces.iter().enumerate() {
            let Surface {
                distance,
                segment,
                material,
                plate,
                cosine,
                normal,
                ..
            } = surface;
            if distance > external_limit {
                break;
            }
            if !surface.first_contact(&mut seen) {
                continue;
            }
            let thickness = plate.thickness_mm;
            let ratio = shell.caliber_mm / thickness;
            let ap = matches!(shell.kind, ShellKind::ArmorPiercing);
            let heat = matches!(shell.kind, ShellKind::HollowCharge { .. });
            let cosine = if plate.angled { cosine } else { 1.0 };
            let penetration = projectile.penetration_at(distance);
            let mut hit = ArmorHit {
                distance,
                segment,
                material,
                thickness_mm: thickness,
                effective_mm: thickness,
                remaining_mm: penetration,
                outcome: ArmorOutcome::Blocked,
                first_pierced_screen,
                device_pierced,
                device_blocked: false,
                damage: 0,
                reflected: None,
                devices,
            };
            if (ap || heat)
                && projectile.heat_jet_origin.is_none()
                && plate.ricochets
                && thickness > 0.0
                && cosine <= shell.ricochet_cos
                && (!ap
                    || !plate.caliber_ricochet
                    || ratio <= parameters.ap_ricochet_overmatch_ratio)
            {
                hit.outcome = ArmorOutcome::Ricochet;
                if !self.ricocheted && shell.trace_ricochet {
                    hit.reflected = Some(
                        (self.direction - 2.0 * self.direction.dot(normal) * normal)
                            .normalize_or_zero(),
                    );
                }
                return Some(hit);
            }
            let effective = self.effective_thickness(surface, parameters);
            hit.effective_mm = effective;
            if plate.damage_factor > 0.0 {
                if penetration >= effective && !matches!(shell.kind, ShellKind::Other) {
                    hit.outcome = ArmorOutcome::Penetrated;
                    if plate.device.is_some() {
                        hit.device_pierced = true;
                        if roll_devices {
                            self.record_device(surface, false, &mut hit.devices, parameters);
                        }
                    }
                    let internal_range =
                        shell.caliber_mm * (parameters.internal_projectile_range_calibers / 1000.0);
                    let mut internal_penetration = penetration - effective;
                    let mut internal_materials = seen.clone();
                    for internal in &surfaces[index + 1..] {
                        if internal.distance - distance > internal_range
                            || (internal.plate.damage_factor > 0.0
                                && internal.plate.device.is_none())
                            || internal_penetration <= 0.0
                        {
                            break;
                        }
                        if !internal.first_contact(&mut internal_materials) {
                            continue;
                        }
                        if ap && is_track(*internal) {
                            break;
                        }
                        if internal_penetration < internal.plate.thickness_mm {
                            hit.device_blocked = internal.plate.device.is_some();
                            break;
                        }
                        hit.device_pierced |= internal.plate.device.is_some();
                        if roll_devices {
                            self.record_device(*internal, false, &mut hit.devices, parameters);
                        }
                        internal_penetration -= internal.plate.thickness_mm;
                    }
                    hit.remaining_mm = penetration - effective;
                    let onward = &surfaces[index + 1..];
                    if ap && onward.iter().copied().any(is_track) {
                        self.strike_tracks_beyond_hull(
                            surface,
                            onward,
                            &mut seen,
                            &mut hit,
                            parameters,
                            roll_devices,
                        );
                    }
                    hit.damage = rolled_damage(
                        shell_value_at_distance(
                            [f32::from(self.damage), shell.far_damage],
                            self.travelled + distance,
                        ),
                        self.damage_roll,
                        plate.damage_factor,
                    );
                } else if let Some(he) = shell.explosive {
                    let travel = self.travelled + distance;
                    let spall = shell_value_at_distance(he.spall_damage, travel);
                    let fragments = (shell_value_at_distance(he.fragment_damage, travel)
                        - surface.blast_armor_mm * he.fragment_absorption)
                        .max(0.0);
                    if spall > 0.0 || fragments > 0.0 {
                        hit.outcome = ArmorOutcome::Spall;
                        // The current client supplies damage curves and absorption factors,
                        // but the server's spall transfer function is not in its scripts.
                        let spall = spall * shell.penetration_mm[0]
                            / (shell.penetration_mm[0] + surface.blast_armor_mm).max(1.0);
                        hit.damage = rolled_damage(
                            spall.max(fragments),
                            self.damage_roll,
                            plate.damage_factor,
                        )
                        .max(1);
                    } else if he.artillery_radius > 0.0 {
                        if roll_devices {
                            let mut blast_devices = BlastDevices::default();
                            let from_impact = surfaces[index..].iter().map(|&contact| Surface {
                                distance: contact.distance - distance,
                                ..contact
                            });
                            blast_devices.sample_surfaces(
                                from_impact,
                                he,
                                shell_value_at_distance(shell.device_damage, travel)
                                    * self.damage_roll,
                                shell.caliber_mm
                                    * (parameters.internal_projectile_range_calibers / 1000.0),
                                shell.device_protection.indirect,
                            );
                            blast_devices.add_strikes(self, parameters, &mut hit.devices);
                        }
                        let damage = self.damage_at(distance) * he.splash_factor
                            - surface.blast_armor_mm * he.armor_absorption;
                        hit.damage = damage.round() as u16;
                        if hit.damage > 0 {
                            hit.outcome = ArmorOutcome::DirectBlast;
                        }
                    }
                }
                if hit.outcome != ArmorOutcome::Penetrated && plate.device.is_some() {
                    hit.device_blocked = true;
                }
                if roll_devices
                    && hit.outcome == ArmorOutcome::Spall
                    && let Some(he) = shell.explosive
                    && surface.cosine >= he.spall_cone_cos
                {
                    for internal in &surfaces[index + 1..] {
                        if internal.distance - distance > he.spall_radius
                            || (internal.plate.damage_factor > 0.0
                                && internal.plate.device.is_none())
                        {
                            break;
                        }
                        if !internal.first_contact(&mut seen) {
                            continue;
                        }
                        self.record_device(*internal, true, &mut hit.devices, parameters);
                        if !he.piercing_spalls && internal.plate.thickness_mm > 0.0 {
                            break;
                        }
                    }
                }
                return Some(hit);
            }
            let loss_factor = match shell.kind {
                ShellKind::HighExplosive {
                    shield_penetration: true,
                    ..
                } => parameters.he_screen_penetration_loss_factor,
                ShellKind::HighExplosive {
                    shield_penetration: false,
                    ..
                } => {
                    hit.outcome = ArmorOutcome::ScreenBlocked;
                    hit.device_blocked = plate.device.is_some();
                    return Some(hit);
                }
                _ => 1.0,
            };
            if penetration < effective || matches!(shell.kind, ShellKind::Other) {
                hit.outcome = ArmorOutcome::ScreenBlocked;
                hit.device_blocked = plate.device.is_some();
                return Some(hit);
            }
            if roll_devices {
                self.record_device(surface, false, &mut devices, parameters);
            }
            hit.devices = devices;
            hit.remaining_mm = (penetration - effective * loss_factor).max(0.0);
            hit.outcome = ArmorOutcome::ScreenPenetrated;
            device_pierced |= plate.device.is_some();
            hit.device_pierced = device_pierced;
            first_pierced_screen.get_or_insert(segment);
            hit.first_pierced_screen = first_pierced_screen;
            last_hit = Some(hit);
            projectile.account_for_screen(&hit);
            if hit.remaining_mm <= 0.0 && !matches!(shell.kind, ShellKind::HighExplosive { .. }) {
                break;
            }
        }
        last_hit
    }
    fn effective_thickness(&self, surface: Surface, parameters: &BattleParameters) -> f32 {
        let plate = surface.plate;
        let ap = matches!(self.ballistics.kind, ShellKind::ArmorPiercing);
        let ratio = self.ballistics.caliber_mm / plate.thickness_mm;
        let mut normalization = if ap {
            self.ballistics.normalization
        } else {
            0.0
        };
        if ap
            && plate.caliber_normalization
            && plate.thickness_mm > 0.0
            && ratio > parameters.ap_normalization_overmatch_ratio
        {
            normalization *= parameters.ap_normalization_caliber_factor * ratio;
        }
        plate.effective_thickness_mm(surface.cosine, normalization)
    }

    fn strike_tracks_beyond_hull(
        &self,
        entry: Surface,
        surfaces: &[Surface],
        seen: &mut Vec<(u8, u32)>,
        hit: &mut ArmorHit,
        parameters: &BattleParameters,
        roll_devices: bool,
    ) {
        let entering = entry.normal.dot(self.direction);
        let mut exited = false;
        let mut remaining = hit.remaining_mm;
        for &surface in surfaces {
            if surface.distance <= entry.distance {
                continue;
            }
            if surface.plate.damage_factor > 0.0 {
                if exited || surface.segment.part != entry.segment.part {
                    break;
                }
                if surface.normal.dot(self.direction) * entering >= 0.0 {
                    continue;
                }
                remaining -= self.effective_thickness(surface, parameters);
                if remaining < 0.0 {
                    break;
                }
                exited = true;
            } else {
                if !surface.first_contact(seen) {
                    continue;
                }
                remaining -= self.effective_thickness(surface, parameters);
                if remaining < 0.0 {
                    hit.device_blocked |= exited && is_track(surface);
                    break;
                }
                if exited && is_track(surface) {
                    hit.device_pierced = true;
                    if roll_devices {
                        self.record_device(surface, false, &mut hit.devices, parameters);
                    }
                }
            }
        }
    }

    fn record_device(
        &self,
        hit: Surface,
        explosion: bool,
        devices: &mut [Option<DeviceStrike>],
        parameters: &BattleParameters,
    ) {
        let damage = if !explosion && is_track(hit) {
            (self.damage_at(hit.distance) * hit.track_damage_factor).round() as u16
        } else {
            let curve = if explosion {
                self.ballistics
                    .explosive
                    .map_or([0.0; 2], |he| he.spall_device_damage)
            } else {
                self.ballistics.device_damage
            };
            rolled_damage(
                shell_value_at_distance(curve, self.travelled + hit.distance),
                self.damage_roll,
                1.0,
            )
        };
        self.record_device_damage(hit, explosion, damage, devices, parameters);
    }

    fn record_device_damage(
        &self,
        hit: Surface,
        explosion: bool,
        damage: u16,
        devices: &mut [Option<DeviceStrike>],
        parameters: &BattleParameters,
    ) {
        let Some(device) = hit.plate.device else {
            return;
        };
        let protection = self.ballistics.device_protection;
        let protected = if explosion {
            protection.indirect
        } else {
            protection.direct
        };
        if protected.contains(hit.material) {
            return;
        }
        if devices
            .iter()
            .flatten()
            .any(|existing| existing.device == device.device)
        {
            return;
        }
        let chance = if explosion {
            device.explosion_chance
        } else {
            device.projectile_chance
        };
        if parameters.combat_rng && (chance <= 0.0 || fastrand::f32() >= chance) {
            return;
        }
        if damage > 0
            && let Some(slot) = devices
                .iter_mut()
                .take(parameters.max_device_hits)
                .find(|slot| slot.is_none())
        {
            *slot = Some(DeviceStrike {
                explosion,
                device: device.device,
                can_ignite_engine: device.can_ignite_engine,
                health: device.health,
                damage,
                impact: hit.segment,
            });
        }
    }
}

fn is_track(surface: Surface) -> bool {
    surface
        .plate
        .device
        .is_some_and(|device| TRACKS.contains(&device.device))
}

fn rolled_damage(nominal: f32, roll: f32, factor: f32) -> u16 {
    (nominal * roll * factor).round() as u16
}

pub(crate) fn roll(magnitude: f32, uniform: bool, parameters: &BattleParameters) -> f32 {
    if !parameters.combat_rng || magnitude == 0.0 {
        return 1.0;
    }
    let unit = fastrand::f32;
    let sample = if uniform {
        2.0 * unit() - 1.0
    } else {
        // Approximate the client armor inspector's truncated normal distribution.
        (0..parameters.normal_roll_max_samples)
            .map(|_| {
                (-2.0 * (1.0 - unit()).ln()).sqrt()
                    * (std::f32::consts::TAU * unit()).cos()
                    * parameters.normal_roll_standard_deviation
            })
            .find(|sample| sample.abs() <= 1.0)
            .unwrap_or(0.0)
    };
    1.0 + magnitude * sample
}

fn engine_bounds(
    [min, max]: [Vec3; 2],
    engine: EngineCompartment,
    parameters: &BattleParameters,
) -> Option<[Vec3; 2]> {
    let half = (max - min)
        * Vec3::new(
            parameters.engine_compartment_width,
            parameters.engine_compartment_height,
            parameters.engine_compartment_length,
        )
        * 0.5;
    if half.min_element() <= 0.0 {
        return None;
    }
    let mut centre = (min + max) * 0.5;
    centre.z = engine.exhaust_z.max(min.z + half.z).min(max.z - half.z);
    Some([centre - half, centre + half])
}

fn impact_segment(
    part: u8,
    [min, max]: [Vec3; 2],
    origin: Vec3,
    direction: Vec3,
    near: f32,
    far: f32,
    distance: f32,
) -> ImpactSegment {
    let quantize = |at: f32| {
        let point = (origin + direction * at - min) / (max - min);
        point
            .to_array()
            .map(|axis| (axis.clamp(0.0, 1.0) * 255.0).round() as u8)
    };
    // A short lead-in selects this plate even when the same component has
    // another surface farther back along the ray.
    ImpactSegment {
        part,
        start: quantize((distance - 0.05).max(near)),
        end: quantize((distance + 0.5).min(far)),
    }
}

#[cfg(test)]
mod tests;
