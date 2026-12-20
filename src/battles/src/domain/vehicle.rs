mod aiming;
mod siege;

use super::{
    ammunition::{Ammunition, Reload},
    armor::roll,
    consumables::{
        ActiveVehicleEffects, Consumable, ConsumableActivation, ConsumableEffect, ConsumableKind,
        ConsumableRejection,
    },
    devices::{Condition, Criticals, DeviceStrike, TRACKS},
    movement::{BRAKE, Drive, DriveDemand, GroundContact, approach},
    parameters::{BattleParameters, MAX_ARENA_SECONDS, MAX_VEHICLE_MASS_KG, MIN_VEHICLE_MASS_KG},
    recovery::OverturnRecovery,
    spotting::{Combatant, SightGeometry, local_checkpoints},
};
use glam::{EulerRot, Quat, Vec2, Vec3, Vec3Swizzles};
use std::time::{Duration, Instant};
use wot_shared_kernel::{ShellBallistics, ShellEffects, VehiclePerformance};

pub(crate) struct Tank {
    pub position: Vec3,
    pub yaw: f32,
    hull_tilt: Vec2,
    physics_grounded: bool,
    physics_tipped: bool,
    physics_roof_down: bool,
    body_supported: bool,
    pub(crate) recovery: OverturnRecovery,
    pub health: i16,
    pub max_health: i16,
    last_hp_loss: Option<Instant>,
    pub performance: Option<VehiclePerformance>,
    ammunition: Ammunition,
    pub(crate) consumables: Vec<Consumable>,
    drive: Drive,
    aim: Option<Aim>,
    gun_yaw: f32,
    gun_pitch: f32,
    turret_yaw_rate: f32,
    dispersion_factor: f64,
    pub(crate) side_factors: super::recovery::SideFactors,
    stun_traverse: Option<f32>,
    stun_vision: std::collections::BTreeMap<u32, f32>,
    impact_crew_traverse: Option<f32>,
    last_shot: Option<Instant>,
    threat_search_until: Option<Instant>,
    siege: siege::SiegeMode,
    stationary_seconds: f32,
    stationary_since: Option<Instant>,
    pub(crate) season: wot_shared_kernel::ArenaSeason,
    pub(crate) condition: Condition,
    pub(crate) parameters: BattleParameters,
}

pub(crate) enum Aim {
    WorldPoint(Vec3),
    HullAngles { yaw: f32, pitch: f32 },
}

pub(crate) enum AmmunitionCommand {
    SelectInitial(i32),
    QueueShell(i32),
    ChangeShell(i32),
    ReloadMagazine,
}

#[derive(Clone, Copy)]
pub(crate) struct Shot {
    pub origin: Vec3,
    pub direction: Vec3,
    pub damage: u16,
    pub max_distance: f32,
    pub effects: ShellEffects,
    pub ballistics: ShellBallistics,
    pub penetration_roll: f32,
    pub damage_roll: f32,
    pub travelled: f32,
    pub penetration_loss: f32,
    pub ricocheted: bool,
    pub heat_jet_origin: Option<f32>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct GunRay {
    pub origin: Vec3,
    pub direction: Vec3,
    pub speed: f32,
}

impl Tank {
    pub fn new(
        parameters: BattleParameters,
        position: Vec3,
        direction: Vec3,
        health: i16,
        ammo: Vec<(i32, u16)>,
        mut performance: Option<VehiclePerformance>,
    ) -> Self {
        if let Some(vehicle) = &mut performance {
            let scale_rotation = |rate: f32, multiplier: f32| {
                (f64::from(rate) * f64::from(multiplier)).min(f64::from(f32::MAX)) as f32
            };
            let hull_multiplier = parameters.hull_rotation_speed_multiplier;
            vehicle.mobility.traverse_limit = vehicle
                .mobility
                .traverse_limit
                .map(|rate| scale_rotation(rate, hull_multiplier));
            vehicle.hull_traverse = scale_rotation(vehicle.hull_traverse, hull_multiplier);
            vehicle.gun.turret_traverse = scale_rotation(
                vehicle.gun.turret_traverse,
                parameters.turret_rotation_speed_multiplier,
            );

            let reload = f64::from(parameters.reload_time_multiplier);
            let scale_reload =
                |seconds: f32| (f64::from(seconds) * reload).min(MAX_ARENA_SECONDS as f64) as f32;
            let loading = &mut vehicle.gun.loading;
            loading.reload_time = scale_reload(loading.reload_time);
            loading.intra_clip_time = scale_reload(loading.intra_clip_time);
            loading.forced_reload_time = scale_reload(loading.forced_reload_time);
            for seconds in &mut loading.autoreload_times {
                *seconds = scale_reload(*seconds);
            }
            for shell in vehicle.gun.shell_ballistics.values_mut() {
                shell.speed = parameters.shell_velocity_mps(shell.speed);
            }
        }
        let capacity = performance
            .as_ref()
            .map_or(0, |vehicle| vehicle.gun.loading.capacity);
        let mut tank = Self {
            position,
            yaw: direction.z,
            hull_tilt: direction.xy(),
            physics_grounded: true,
            physics_tipped: false,
            physics_roof_down: false,
            body_supported: false,
            recovery: OverturnRecovery::default(),
            health,
            performance,
            max_health: health,
            last_hp_loss: None,
            ammunition: Ammunition::new(ammo, capacity, parameters.unlimited_ammo),
            consumables: Vec::new(),
            drive: Drive::default(),
            aim: None,
            gun_yaw: 0.0,
            gun_pitch: 0.0,
            turret_yaw_rate: 0.0,
            dispersion_factor: 0.0,
            side_factors: super::recovery::SideFactors::UPRIGHT,
            stun_traverse: None,
            stun_vision: Default::default(),
            impact_crew_traverse: None,
            last_shot: None,
            threat_search_until: None,
            siege: Default::default(),
            stationary_seconds: 0.0,
            stationary_since: None,
            season: Default::default(),
            condition: Condition::default(),
            parameters,
        };
        tank.advance_gun(0.0);
        tank
    }

    pub fn drive(&mut self, flags: u8) -> bool {
        if flags & 0x80 != 0 {
            return false;
        }
        self.drive.set_flags(flags);
        true
    }

    pub(crate) fn stop_control(&mut self) {
        self.drive.set_flags(BRAKE);
        self.aim = None;
    }

    pub(crate) fn activate_consumable(
        &mut self,
        id: u16,
        active: ActiveVehicleEffects,
        now: Instant,
    ) -> Result<ConsumableActivation, ConsumableRejection> {
        if self.health <= 0 {
            return Err(ConsumableRejection::VehicleUnavailable);
        }
        let item = self
            .consumables
            .iter_mut()
            .find(|item| item.definition.id == id)
            .ok_or(ConsumableRejection::NotInstalled)?;
        if !item.ready() {
            return Err(ConsumableRejection::NotReady);
        }
        let effect = match item.definition.kind {
            ConsumableKind::Repair => {
                let restored = self.condition.restore(false);
                if restored.is_empty() {
                    return Err(ConsumableRejection::NoEffect);
                }
                ConsumableEffect::ModulesRepaired(restored)
            }
            ConsumableKind::Medical => {
                let restored = self.condition.restore(true);
                self.impact_crew_traverse = None;
                if active.stunned {
                    self.stun_traverse = None;
                    self.stun_vision.clear();
                } else if restored.is_empty() {
                    return Err(ConsumableRejection::NoEffect);
                }
                ConsumableEffect::CrewTreated {
                    restored,
                    stun_removed: active.stunned,
                }
            }
            ConsumableKind::Extinguisher if active.on_fire => {
                self.condition.extinguish();
                ConsumableEffect::FireExtinguished
            }
            ConsumableKind::Extinguisher => return Err(ConsumableRejection::NoEffect),
        };
        item.consume(now);
        Ok(ConsumableActivation {
            effect,
            cooldown_started: item.ready_at.is_some(),
        })
    }

    pub fn set_hull_tilt(&mut self, direction: Vec3) {
        self.hull_tilt = direction.xy();
    }

    pub(crate) fn water_sensor_points(&self) -> [Vec3; 2] {
        let origin = self
            .performance
            .as_ref()
            .and_then(|profile| profile.turret_pivot)
            .unwrap_or_else(|| {
                let (half, center) = self.collision_extents();
                Vec3::new(
                    center.x,
                    center.y - half.y + 2.0 * half.y * self.parameters.engine_compartment_height,
                    center.z - half.z + half.z * self.parameters.engine_compartment_length,
                )
            });
        let hull = self.hull_rotation();
        [self.parameters.drowning_warning_height_ratio, 1.0]
            .map(|ratio| self.position + hull * Vec3::new(origin.x, origin.y * ratio, origin.z))
    }

    pub fn collision_extents(&self) -> (Vec3, Vec3) {
        let mobility = self.performance.as_ref().map(|p| &p.mobility);
        let [min, max] = mobility
            .and_then(|profile| profile.collision_bounds)
            .unwrap_or_else(|| {
                let size = mobility.map_or(
                    Vec2::new(
                        self.parameters.fallback_hull_half_width_metres,
                        self.parameters.fallback_hull_half_length_metres,
                    ),
                    |profile| Vec2::new(profile.track_half_width, profile.track_half_length),
                );
                [
                    Vec3::new(-size.x, 0.0, -size.y),
                    Vec3::new(size.x, self.parameters.hull_height_metres, size.y),
                ]
            });
        let half = (max - min) * 0.5;
        let center = (max + min) * 0.5;
        if center.is_finite()
            && half.is_finite()
            && half.min_element() >= super::parameters::MIN_COLLIDER_HALF_EXTENT
        {
            (half, center)
        } else {
            let half = Vec3::new(
                self.parameters.fallback_hull_half_width_metres,
                self.parameters.hull_height_metres * 0.5,
                self.parameters.fallback_hull_half_length_metres,
            );
            (half, Vec3::Y * half.y)
        }
    }

    pub fn is_tipped(&self) -> bool {
        self.physics_tipped
    }

    pub fn is_resting_on_side(&self) -> bool {
        self.is_tipped() && !self.is_roof_down() && (self.body_supported || self.physics_grounded)
    }

    pub fn gun_locked_by_overturn(&self) -> bool {
        self.health > 0 && self.is_roof_down() && self.body_supported
    }

    pub fn is_roof_down(&self) -> bool {
        self.physics_roof_down
    }

    fn base_mass_kg(&self) -> f32 {
        self.performance
            .as_ref()
            .map(|profile| profile.mobility.mass_kg)
            .filter(|mass| mass.is_finite() && *mass > 0.0)
            .unwrap_or(self.parameters.fallback_mass_kg)
    }

    pub fn effective_mass_kg(&self) -> f32 {
        (f64::from(self.base_mass_kg()) * f64::from(self.parameters.weight_multiplier)).clamp(
            f64::from(MIN_VEHICLE_MASS_KG),
            f64::from(MAX_VEHICLE_MASS_KG),
        ) as f32
    }

    fn effective_power_watts(&self) -> f64 {
        let base_power = self.performance.as_ref().map_or(
            f64::from(self.parameters.fallback_engine_power_watts),
            |profile| f64::from(self.base_mass_kg()) * f64::from(profile.mobility.power_per_kg),
        );
        if self.siege.switching() {
            0.0
        } else {
            base_power * f64::from(self.parameters.horsepower_multiplier)
        }
    }

    pub fn scenery_push_load(&self, seconds: f32, turning: bool) -> f32 {
        let powered = if turning {
            self.drive.has_steering()
        } else {
            self.drive.throttle() != 0.0
        };
        if self.health <= 0
            || !powered
            || !self.physics_grounded
            || self.is_tipped()
            || self.condition.immobilized()
        {
            return 0.0;
        }
        (f64::from(self.parameters.traction_multiplier)
            * self.effective_power_watts()
            * f64::from(self.parameters.scenery_push_force_scale)
            * f64::from(seconds)
            * 0.5)
            .min(f64::from(f32::MAX)) as f32
    }

    pub fn scenery_push_direction(&self) -> Vec2 {
        let (sin, cos) = self.yaw.sin_cos();
        Vec2::new(sin, cos) * self.drive.throttle()
    }

    pub fn powered_travel_direction(&self) -> f32 {
        if self.health > 0
            && !self.is_tipped()
            && !self.condition.immobilized()
            && self.effective_power_watts() > 0.0
            && self.parameters.traction_multiplier > 0.0
            && self.parameters.traction_acceleration_mps2 > 0.0
            && self.performance.is_some()
        {
            self.drive.throttle()
        } else {
            0.0
        }
    }

    pub fn drive_readback(&self) -> (u8, f32, f32) {
        (self.drive.flags, self.drive.speed, self.drive.yaw_rate)
    }

    pub fn track_speeds(&self) -> [f32; 2] {
        let half_width = self
            .performance
            .as_ref()
            .map_or(1.25, |profile| profile.mobility.track_half_width);
        self.drive.track_speeds(half_width)
    }

    pub fn engine_mode(&self) -> [u8; 2] {
        if self.siege.switching() || self.condition.immobilized() {
            [1, 0]
        } else {
            self.drive.engine_mode()
        }
    }

    pub fn engine_audio(&self) -> (u8, f32) {
        if let Some(profile) = self.performance.as_ref().filter(|_| self.health > 0) {
            return self.drive.engine_audio(profile, &self.parameters);
        }
        (0, self.parameters.engine_idle_rpm_ratio)
    }

    pub fn wheel_motion(&self) -> impl Iterator<Item = (f32, Option<f32>)> {
        self.performance
            .iter()
            .flat_map(|profile| self.drive.wheel_motion(profile))
    }

    pub fn is_driving(&self) -> bool {
        self.drive.is_active()
    }

    pub fn aim_at(&mut self, aim: Aim) -> bool {
        if self.gun_locked_by_overturn() {
            return false;
        }
        let valid = match aim {
            Aim::WorldPoint(point) => point.is_finite() && point.abs().max_element() <= 100_000.0,
            Aim::HullAngles { yaw, pitch } => {
                yaw.is_finite()
                    && pitch.is_finite()
                    && yaw.abs() <= 4.0 * std::f32::consts::PI
                    && pitch.abs() <= std::f32::consts::FRAC_PI_2
            }
        };
        if valid {
            self.aim = Some(aim);
        }
        valid
    }

    pub fn drive_demand(
        &mut self,
        seconds: f32,
        ground: GroundContact,
        forward_speed: f32,
        yaw_rate: f32,
    ) -> DriveDemand {
        let Some(performance) = &self.performance else {
            return DriveDemand::default();
        };
        if self.is_tipped()
            || seconds <= 0.0
            || !seconds.is_finite()
            || !forward_speed.is_finite()
            || !yaw_rate.is_finite()
            || !ground.pitch.is_finite()
            || ground.surface_loads == [0.0; 3]
        {
            return DriveDemand::default();
        }
        if self.health <= 0 {
            return Drive::default().demand(
                performance,
                ground,
                seconds,
                &self.parameters,
                [forward_speed, yaw_rate],
                0.0,
            );
        }
        if self.siege.switching()
            || TRACKS
                .into_iter()
                .any(|track| self.condition.disabled(track))
        {
            let mut brakes = Drive::default();
            brakes.set_flags(BRAKE);
            return brakes.demand(
                performance,
                ground,
                seconds,
                &self.parameters,
                [forward_speed, yaw_rate],
                0.0,
            );
        }
        if self.condition.immobilized() {
            return DriveDemand::default();
        }
        let power_per_kg = self.effective_power_watts() / f64::from(self.effective_mass_kg());
        self.drive.demand(
            performance,
            ground,
            seconds,
            &self.parameters,
            [forward_speed, yaw_rate],
            power_per_kg,
        )
    }

    pub fn sync_physics(
        &mut self,
        position: Vec3,
        direction: Vec3,
        forward_speed: f32,
        yaw_rate: f32,
        grounded: bool,
    ) {
        self.position = position;
        self.yaw = direction.z;
        self.set_hull_tilt(direction);
        self.drive.speed = forward_speed;
        self.drive.yaw_rate = yaw_rate;
        self.physics_grounded = grounded;
        let up_y = direction.x.cos() * direction.y.cos();
        self.body_supported = false;
        let roof_down = up_y <= self.parameters.overturn_roll_radians.cos();
        self.physics_roof_down = roof_down;
        self.physics_tipped = roof_down || up_y <= self.parameters.tip_terrain_roll_radians.cos();
    }

    pub(crate) fn set_body_support(&mut self, supported: bool) {
        self.body_supported = supported;
        if self.gun_locked_by_overturn() {
            self.aim = Some(Aim::HullAngles {
                yaw: self.gun_yaw,
                pitch: self.gun_pitch,
            });
        }
    }

    pub fn apply_stun_vision(&mut self, until_tick: u32, factor: f32) {
        if self
            .stun_vision
            .range(until_tick..)
            .next()
            .is_some_and(|(_, &existing)| existing <= factor)
        {
            return;
        }
        // Only keep effects that can become strongest before they expire.
        self.stun_vision
            .retain(|&tick, existing| tick > until_tick || *existing < factor);
        self.stun_vision.insert(until_tick, factor);
    }

    pub fn expire_stun_vision(&mut self, tick: u32) -> bool {
        let mut expired = false;
        while self
            .stun_vision
            .first_key_value()
            .is_some_and(|(&until, _)| until <= tick)
        {
            self.stun_vision.pop_first();
            expired = true;
        }
        expired
    }

    pub fn set_stun_traverse(&mut self, factor: Option<f32>) {
        self.stun_traverse = factor;
        if factor.is_none() {
            self.stun_vision.clear();
        }
    }

    pub fn advance_gun(&mut self, seconds: f32) -> bool {
        self.advance_gun_with_clearance(seconds, |_, yaw| yaw)
    }

    pub fn advance_gun_with_clearance(
        &mut self,
        seconds: f32,
        clear_yaw: impl FnOnce(f32, f32) -> f32,
    ) -> bool {
        let previous_yaw = self.gun_yaw;
        let pending = self.rotate_gun(seconds, clear_yaw);
        if seconds > 0.0 {
            self.turret_yaw_rate = angle(self.gun_yaw - previous_yaw) / seconds;
            self.advance_dispersion(seconds, 0.0);
        }
        pending
    }

    fn rotate_gun(&mut self, seconds: f32, clear_yaw: impl FnOnce(f32, f32) -> f32) -> bool {
        if self.gun_locked_by_overturn() {
            return false;
        }
        let [turret_rate, gun_rate] = self.traverse_rates();
        let Some(gun) = self.performance.as_ref().map(|vehicle| &vehicle.gun) else {
            return false;
        };
        let (desired_yaw, desired_pitch) = match self.aim {
            Some(Aim::WorldPoint(target)) => self.world_aim_angles(target, gun),
            Some(Aim::HullAngles { yaw, pitch }) => (angle(yaw), pitch),
            None => (0.0, 0.0),
        };
        let yaw_step = turret_rate * seconds;
        let desired_yaw = if let Some([min, max]) = gun.yaw_limits {
            self.gun_yaw = self.gun_yaw.clamp(min, max);
            let nearest = angle(desired_yaw - (min + max) / 2.0) + (min + max) / 2.0;
            nearest.clamp(min, max)
        } else {
            self.gun_yaw + angle(desired_yaw - self.gun_yaw)
        };
        self.gun_yaw = clear_yaw(self.gun_yaw, approach(self.gun_yaw, desired_yaw, yaw_step));
        let yaw_pending = yaw_step > 0.0 && self.gun_yaw != desired_yaw;
        if gun.yaw_limits.is_none() {
            self.gun_yaw = angle(self.gun_yaw);
        }

        let (min, max) = pitch_limits(gun, self.gun_yaw);
        let desired_pitch = desired_pitch.clamp(min, max);
        self.gun_pitch = if gun.gun_traverse > 0.0 {
            approach(self.gun_pitch, desired_pitch, gun_rate * seconds)
        } else {
            desired_pitch
        }
        .clamp(min, max);

        yaw_pending || self.gun_pitch != desired_pitch
    }

    fn world_aim_angles(
        &self,
        target: Vec3,
        gun: &wot_shared_kernel::GunPerformance,
    ) -> (f32, f32) {
        let (pivot, shot_position) = self.gun_mount();
        let hull = self.hull_rotation();
        let (speed, gravity) = gun
            .shell_ballistics
            .get(&self.ammunition.settings()[0])
            .map_or((0.0, 0.0), |shell| (shell.speed, shell.gravity));
        wot_shared_kernel::ballistics::gun_aim_angles(
            target - self.position - hull * pivot,
            hull,
            shot_position,
            self.gun_yaw,
            speed,
            gravity,
        )
    }

    pub fn packed_gun_angles(&self) -> u16 {
        self.pack_gun_angles(self.absolute_gun_pitch_bounds())
    }

    fn pack_gun_angles(&self, [min, max]: [f32; 2]) -> u16 {
        let yaw = (((self.gun_yaw + std::f32::consts::PI) / std::f32::consts::TAU * 1024.0).round()
            as u16)
            & 1023;
        let pitch = if max > min {
            (((self.gun_pitch - min) / (max - min)).clamp(0.0, 1.0) * 63.0).round() as u16
        } else {
            0
        };
        yaw << 6 | pitch
    }

    fn absolute_gun_pitch_bounds(&self) -> [f32; 2] {
        let Some(profile) = &self.performance else {
            return [0.0; 2];
        };
        let gun = &profile.gun;
        [
            gun.min_pitch
                .iter()
                .map(|&(_, pitch)| pitch)
                .reduce(f32::min)
                .unwrap_or(0.0),
            gun.max_pitch
                .iter()
                .map(|&(_, pitch)| pitch)
                .reduce(f32::max)
                .unwrap_or(0.0),
        ]
    }

    pub fn fire(&mut self, now: Instant) -> Result<Shot, &'static str> {
        if self.health <= 0 {
            return Err("vehicle_unavailable");
        }
        if self.condition.disabled(wot_shared_kernel::Device::Gun) {
            return Err("gun_disabled");
        }
        if self.siege.switching() {
            return Err("siege_switch_in_progress");
        }
        if self.gun_lock_active() {
            return Err("vehicle_overturned");
        }
        let Some(performance) = &self.performance else {
            return Err("vehicle_unavailable");
        };
        let shell = self.ammunition.settings()[0];
        let damage = match performance.gun.shell_damage.get(&shell) {
            Some(&damage) => damage,
            None if self.ammunition.loaded(shell) == 0 => 0,
            None => return Err("shell_damage_unavailable"),
        };
        let effects = performance
            .gun
            .shell_effects
            .get(&shell)
            .copied()
            .unwrap_or_default();
        let max_distance = match performance.gun.shell_ranges.get(&shell) {
            Some(&distance) => distance,
            None if self.ammunition.loaded(shell) == 0 => 0.0,
            None => return Err("shell_range_unavailable"),
        };
        let ballistics = performance.gun.shell_ballistics.get(&shell).copied();
        if ballistics.is_none() && self.ammunition.loaded(shell) > 0 {
            return Err("shell_ballistics_unavailable");
        }
        let after_shot = performance.gun.dispersion_after_shot;
        let ray = self.gun_ray();
        self.ammunition.fire(&performance.gun.loading, now)?;
        let ballistics = ballistics.ok_or("shell_ballistics_unavailable")?;
        let dispersion = self.dispersion_angle().unwrap_or(0.0);
        tracing::Span::current().record("input.gun.dispersion_radians", dispersion);
        let direction =
            super::shot_dispersion::launch_direction(ray.direction, dispersion, &self.parameters);
        tracing::Span::current().record(
            "output.shot.deviation_radians",
            ray.direction
                .cross(direction)
                .length()
                .atan2(ray.direction.dot(direction)),
        );
        self.advance_dispersion(0.0, after_shot);
        self.last_shot = Some(now);
        Ok(Shot {
            origin: ray.origin,
            travelled: 0.0,
            penetration_loss: 0.0,
            ricocheted: false,
            heat_jet_origin: None,
            direction,
            damage,
            max_distance: max_distance.min(ballistics.damage_limited_range),
            effects,
            ballistics,
            penetration_roll: roll(
                ballistics.penetration_randomization,
                ballistics.uniform_penetration,
                &self.parameters,
            ),
            damage_roll: roll(
                ballistics.damage_randomization,
                ballistics.uniform_damage,
                &self.parameters,
            ),
        })
    }

    pub fn spotting_state(
        &self,
        entity: u32,
        team: u8,
        moving: bool,
        fresh_shot: bool,
        now: Instant,
    ) -> Combatant {
        let profile = self.effective_spotting();
        let firing = fresh_shot
            || self.last_shot.is_some_and(|shot| {
                now.saturating_duration_since(shot)
                    < std::time::Duration::from_millis(
                        u64::from(self.parameters.spotting_shot_ticks) * 100,
                    )
            });
        let geometry = profile.map(|profile| {
            let hull = self.hull_rotation();
            let checkpoints = local_checkpoints(&profile).map(|point| self.position + hull * point);
            let turret = Quat::from_rotation_y(self.gun_yaw);
            let mount = profile.hull_offset + profile.turret_offset + turret * profile.gun_mount;
            SightGeometry {
                checkpoints,
                ports: [checkpoints[0], self.position + hull * mount],
            }
        });
        let concealment = profile.map_or(0.0, |profile| {
            let base = if moving {
                profile.moving_concealment
            } else {
                profile.still_concealment
            };
            let mods = profile.modifiers;
            let season = match self.season {
                wot_shared_kernel::ArenaSeason::Winter => 0,
                wot_shared_kernel::ArenaSeason::Summer => 1,
                wot_shared_kernel::ArenaSeason::Desert => 2,
            };
            let equipment = if !moving && self.stationary_seconds >= mods.net_delay_seconds {
                mods.camouflage_net_bonus.max(mods.static_concealment_bonus)
            } else {
                mods.static_concealment_bonus
            };
            let concealed = base + mods.seasonal_camouflage[season] + equipment;
            let after_shot = if firing {
                concealed * profile.firing_multiplier
            } else {
                concealed
            };
            (after_shot
                - if self.condition.burning() {
                    mods.fire_penalty
                } else {
                    0.0
                })
            .max(0.0)
        });
        Combatant {
            entity,
            team,
            position: self.position,
            geometry,
            view_range: self.view_range(),
            radio_range: profile.map_or(0.0, |profile| self.radio_range(profile)),
            concealment,
            gun_direction: profile
                .filter(|p| p.modifiers.designated_target_seconds > 0.0)
                .map(|_| self.gun_ray().direction),
            modifiers: profile.map(|p| p.modifiers).unwrap_or_default(),
            moving,
            sixth_sense_available: !self.commander_injured(),
            fresh_shot,
            foliage_after_shot: profile.filter(|_| firing).map(|p| p.firing_multiplier),
        }
    }

    fn tipped_with_support(&self) -> bool {
        self.is_resting_on_side() || self.gun_locked_by_overturn()
    }

    fn posture_factors(&self) -> super::recovery::SideFactors {
        if self.tipped_with_support() {
            self.side_factors
        } else {
            super::recovery::SideFactors::UPRIGHT
        }
    }

    pub(crate) fn gun_lock_active(&self) -> bool {
        self.health > 0 && (self.gun_locked_by_overturn() || !self.posture_factors().firing_allowed)
    }

    pub(crate) fn receive_sixth_sense(&mut self, now: Instant) {
        if self.parameters.spotting_threat_search_ticks > 0
            && self
                .performance
                .as_ref()
                .and_then(|profile| profile.spotting)
                .is_some_and(|spotting| spotting.modifiers.threat_search_view_bonus > 0.0)
        {
            self.threat_search_until = now.checked_add(Duration::from_millis(
                u64::from(self.parameters.spotting_threat_search_ticks) * 100,
            ));
        }
    }

    pub(crate) fn update_spotting_motion(
        &self,
        anchor: &mut Option<(Vec3, Vec3)>,
        pose: (Vec3, Vec3),
    ) -> bool {
        let previous = *anchor.get_or_insert(pose);
        let travel = pose.0 - previous.0;
        let tolerance = self.parameters.spotting_rest_distance_metres;
        let yaw = angle(pose.1.z - previous.1.z).abs();
        let angle_tolerance = self.parameters.spotting_rest_angle_degrees.to_radians();
        let turning = yaw > angle_tolerance || (self.drive.has_steering() && yaw > 0.0);
        let rotation_is_still = self.rotation_is_still();
        let driven =
            self.drive.throttle() != 0.0 && self.drive.speed != 0.0 && travel.xz() != Vec2::ZERO;
        let moving = travel.length_squared() > tolerance * tolerance
            || driven
            || (turning && !rotation_is_still);
        // Keep a rest reference across small successive displacements so an external push or slow coast still releases the equipment.
        if moving || (rotation_is_still && turning) {
            *anchor = Some(pose);
        }
        moving
    }

    pub(crate) fn advance_spotting_effects(&mut self, moving: bool, now: Instant) {
        if self.threat_search_until.is_some_and(|until| now >= until) {
            self.threat_search_until = None;
        }
        if moving {
            self.stationary_since = None;
            self.stationary_seconds = 0.0;
        } else {
            let start = *self.stationary_since.get_or_insert(now);
            self.stationary_seconds = now.saturating_duration_since(start).as_secs_f32();
        }
    }

    fn effective_spotting(&self) -> Option<wot_shared_kernel::VehicleSpotting> {
        let vehicle = self.performance.as_ref()?;
        let fitted = vehicle.spotting?;
        let Some(crew) = &vehicle.spotting_crew else {
            return Some(fitted);
        };
        let burning = self.condition.burning();
        if !burning && self.condition.injured_crew().next().is_none() {
            return Some(fitted);
        }
        let mut effective = crew.effective_profile(
            |id| self.condition.disabled(wot_shared_kernel::Device::Crew(id)),
            burning,
        );
        effective.modifiers.seasonal_camouflage = fitted.modifiers.seasonal_camouflage;
        Some(effective)
    }

    fn commander_injured(&self) -> bool {
        self.performance
            .as_ref()
            .and_then(|vehicle| vehicle.spotting?.modifiers.commander_material)
            .is_some_and(|id| self.condition.disabled(wot_shared_kernel::Device::Crew(id)))
    }

    fn radio_range(&self, profile: wot_shared_kernel::VehicleSpotting) -> f32 {
        use super::devices::DeviceDamage;
        match self
            .condition
            .damage_state(wot_shared_kernel::Device::Radio)
        {
            Some(DeviceDamage::Destroyed) => 0.0,
            Some(DeviceDamage::Critical) => {
                profile.radio_range * self.parameters.spotting_damaged_radio_factor
            }
            _ => profile.radio_range,
        }
    }

    pub(crate) fn view_range(&self) -> f32 {
        self.effective_spotting().map_or(0.0, |spotting| {
            let mods = spotting.modifiers;
            let range = if self.stationary_seconds >= mods.binocular_delay_seconds {
                spotting.view_range.max(mods.stationary_view_range)
            } else {
                spotting.view_range
            };
            let commander = if self
                .performance
                .as_ref()
                .is_some_and(|p| p.spotting_crew.is_none())
                && self.commander_injured()
            {
                0.57
            } else {
                1.0
            };
            let optics = if self.condition.disabled(wot_shared_kernel::Device::Optics) {
                1.0 - (1.0 - self.parameters.spotting_destroyed_optics_factor)
                    * (1.0 - mods.recon_damage_mitigation.clamp(0.0, 1.0))
            } else {
                1.0
            };
            let threat_search = if self.threat_search_until.is_some() {
                1.0 + f64::from(mods.threat_search_view_bonus)
            } else {
                1.0
            };
            (f64::from(range)
                * threat_search
                * f64::from(self.posture_factors().vision)
                * f64::from(optics)
                * self
                    .stun_vision
                    .first_key_value()
                    .map_or(1.0, |(_, &factor)| f64::from(factor))
                * commander)
                .min(f64::from(f32::MAX)) as f32
        })
    }

    pub(crate) fn barrel_tip(&self) -> Vec3 {
        let ray = self.gun_ray();
        let length = self
            .performance
            .as_ref()
            .and_then(|profile| profile.gun.barrel_tip_z)
            .unwrap_or_default();
        ray.origin + ray.direction * length
    }

    pub fn gun_ray(&self) -> GunRay {
        let hull = self.hull_rotation();
        let turret = Quat::from_rotation_y(self.gun_yaw);
        let (pivot, shot_position) = self.gun_mount();
        let speed = self
            .performance
            .as_ref()
            .and_then(|profile| {
                profile
                    .gun
                    .shell_ballistics
                    .get(&self.ammunition.settings()[0])
            })
            .map_or(self.parameters.fallback_gun_ray_speed_mps, |shell| {
                shell.speed
            });
        GunRay {
            speed,
            origin: self.position + hull * (pivot + turret * shot_position),
            direction: hull * turret * Quat::from_rotation_x(self.gun_pitch) * Vec3::Z,
        }
    }

    pub fn rounds(&self) -> impl Iterator<Item = (i32, u16, u16)> + '_ {
        self.ammunition
            .rounds
            .iter()
            .map(|&(shell, total)| (shell, total, self.ammunition.loaded(shell)))
    }

    pub fn shell_settings(&self) -> [i32; 2] {
        self.ammunition.settings()
    }

    pub fn reload_timers(&self) -> [Option<Reload>; 2] {
        self.performance.as_ref().map_or([None; 2], |vehicle| {
            self.ammunition.timers(&vehicle.gun.loading)
        })
    }

    fn reload_factors(&self) -> (f32, f32) {
        let interval = if self.tipped_with_support() {
            self.performance
                .as_ref()
                .map_or(1.0, |p| p.gun.overturned_shot_interval_factor)
        } else {
            1.0
        };
        (self.posture_factors().reload_time, interval)
    }

    pub(crate) fn base_reload_times(&self) -> [f32; 3] {
        use super::ammunition::scaled_reload_time;
        let Some(profile) = &self.performance else {
            return [0.0; 3];
        };
        let gun = &profile.gun.loading;
        let (reload, interval) = self.reload_factors();
        [
            scaled_reload_time(gun.reload_time, reload),
            scaled_reload_time(gun.intra_clip_time, interval),
            scaled_reload_time(
                gun.autoreload_times.last().copied().unwrap_or_default(),
                reload,
            ),
        ]
    }

    pub fn advance_ammunition(&mut self, now: Instant) -> bool {
        if self.health <= 0 {
            return false;
        }
        let (reload, interval) = self.reload_factors();
        let retimed = self.ammunition.update_reload_factors(now, reload, interval);
        let advanced = self
            .performance
            .as_ref()
            .is_some_and(|vehicle| self.ammunition.advance(&vehicle.gun.loading, now));
        retimed || advanced
    }

    pub fn ammunition_command(&mut self, now: Instant, command: AmmunitionCommand) -> &'static str {
        if self.health <= 0 {
            return "vehicle_unavailable";
        }
        let Some(vehicle) = &self.performance else {
            return "vehicle_unavailable";
        };
        let gun = &vehicle.gun.loading;
        match command {
            AmmunitionCommand::SelectInitial(shell) => self.ammunition.select_initial(gun, shell),
            AmmunitionCommand::QueueShell(shell) => self.ammunition.select(gun, now, shell, false),
            AmmunitionCommand::ChangeShell(shell) => self.ammunition.select(gun, now, shell, true),
            AmmunitionCommand::ReloadMagazine => self.ammunition.manual_reload(gun, now),
        }
    }

    pub fn apply_criticals(&mut self, strikes: &[Option<DeviceStrike>], now: Instant) -> Criticals {
        let Some(performance) = &self.performance else {
            return Criticals::default();
        };
        let armed = self.ammunition.rounds.iter().any(|&(_, count)| count > 0);
        self.condition.apply(
            strikes,
            &performance.device_health,
            armed,
            now,
            &self.parameters,
        )
    }

    pub fn apply_impact_criticals(
        &mut self,
        strikes: &[Option<DeviceStrike>],
        crew_traverse: f32,
        now: Instant,
    ) -> Criticals {
        let criticals = self.apply_criticals(strikes, now);
        if criticals.crew > 0 {
            self.impact_crew_traverse = Some(
                self.impact_crew_traverse
                    .map_or(crew_traverse, |current| current.min(crew_traverse)),
            );
        }
        criticals
    }

    pub fn fire_tick_damage(&self, remaining_ticks: u8) -> u16 {
        let damage = f32::from(self.max_health)
            * self.parameters.fire_damage_percent
            * f32::from(remaining_ticks)
            / (100.0 * f32::from(self.parameters.fire_ticks.max(1)));
        (damage.round() as u16).max(1)
    }

    pub fn hit(&mut self, damage: u16, now: Instant) -> (i16, i16) {
        let previous = self.health;
        self.health = previous.saturating_sub_unsigned(damage).max(0);
        if self.health == 0 {
            self.last_hp_loss = None;
            self.last_shot = None;
            self.aim = None;
            self.ammunition.cancel_reload();
            for item in &mut self.consumables {
                item.ready_at = None;
            }
            self.condition.extinguish();
            self.drive.set_flags(0);
        } else if self.health < previous && self.parameters.regeneration {
            self.last_hp_loss = Some(now);
        }
        (previous, self.health)
    }

    pub fn regenerate(&mut self, now: Instant) -> Option<(i16, i16)> {
        let last_loss = self.last_hp_loss?;
        if now.saturating_duration_since(last_loss)
            < Duration::from_secs(self.parameters.regeneration_delay_seconds)
        {
            return None;
        }
        self.last_hp_loss = None;
        let previous = self.health;
        if previous <= 0 || previous >= self.max_health {
            return None;
        }
        self.health = self.max_health;
        Some((previous, self.health))
    }

    pub fn turret_pivot(&self) -> Vec3 {
        self.gun_mount().0
    }

    pub fn gun_angles(&self) -> [f32; 2] {
        [self.gun_yaw, self.gun_pitch]
    }

    pub fn turret_yaw(&self) -> f32 {
        self.gun_yaw
    }

    pub fn fixed_aim(&self) -> Option<[f32; 2]> {
        (self.gun_locked_by_overturn() && self.performance.is_some())
            .then_some([self.gun_yaw, self.gun_pitch])
    }

    pub fn armor_pose(&self, part: usize, offset: Vec3) -> (Vec3, Quat) {
        let hull = self.hull_rotation();
        let turret = hull * Quat::from_rotation_y(self.gun_yaw);
        let (pivot, _) = self.gun_mount();
        match part {
            2 => (self.position + hull * pivot + turret * offset, turret),
            3 => (
                self.position + hull * pivot + turret * offset,
                turret * Quat::from_rotation_x(self.gun_pitch),
            ),
            _ => (self.position + hull * offset, hull),
        }
    }

    fn hull_rotation(&self) -> Quat {
        Quat::from_euler(EulerRot::YXZ, self.yaw, self.hull_tilt.y, self.hull_tilt.x)
    }

    fn gun_mount(&self) -> (Vec3, Vec3) {
        let default_pivot = Vec3::Y * self.parameters.fallback_turret_height_metres;
        self.performance
            .as_ref()
            .map_or((default_pivot, Vec3::ZERO), |profile| {
                (
                    profile.turret_pivot.unwrap_or(default_pivot),
                    profile.gun.shot_position.unwrap_or_default(),
                )
            })
    }
}

pub(crate) fn angle(radians: f32) -> f32 {
    (radians + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

fn pitch_limits(gun: &wot_shared_kernel::GunPerformance, yaw: f32) -> (f32, f32) {
    use std::f32::consts::TAU;
    let revolution = yaw.rem_euclid(TAU) / TAU;
    let min = pitch_at(&gun.min_pitch, revolution);
    (min, pitch_at(&gun.max_pitch, revolution).max(min))
}

fn pitch_at(points: &[(f32, f32)], yaw: f32) -> f32 {
    for pair in points.windows(2) {
        let [(start, first), (end, last)] = pair else {
            continue;
        };
        if yaw <= *end {
            return first + (last - first) * ((yaw - start) / (end - start)).clamp(0.0, 1.0);
        }
    }
    points.last().map_or(0.0, |&(_, pitch)| pitch)
}

#[cfg(test)]
mod tests {
    mod consumables;
    mod dispersion;
    mod spotting;

    use super::*;
    use crate::domain::ballistics::Flight;
    use std::time::Duration;
    use wot_screenplay::Actor;
    use wot_shared_kernel::{GunLoading, GunPerformance};

    fn crew(tank: Tank) -> Actor<Tank> {
        Actor::named("Tank crew").who_can(tank)
    }

    fn drive(flags: u8) -> impl FnOnce(&mut Tank) -> bool {
        move |tank| tank.drive(flags)
    }

    fn drive_on(ground: GroundContact, speed: f32) -> impl FnOnce(&mut Tank) -> DriveDemand {
        move |tank| tank.drive_demand(0.1, ground, speed, 0.0)
    }

    fn aim_at(aim: Aim) -> impl FnOnce(&mut Tank) -> bool {
        move |tank| tank.aim_at(aim)
    }

    fn traverse_for(seconds: f32) -> impl FnOnce(&mut Tank) -> bool {
        move |tank| tank.advance_gun(seconds)
    }

    fn fire_at(now: Instant) -> impl FnOnce(&mut Tank) -> Result<Shot, &'static str> {
        move |tank| tank.fire(now)
    }

    fn take_hit(damage: u16, at: Instant) -> impl FnOnce(&mut Tank) -> (i16, i16) {
        move |tank| tank.hit(damage, at)
    }

    fn regenerate_at(at: Instant) -> impl FnOnce(&mut Tank) -> Option<(i16, i16)> {
        move |tank| tank.regenerate(at)
    }

    fn use_consumable(
        id: u16,
        active: ActiveVehicleEffects,
        at: Instant,
    ) -> impl FnOnce(&mut Tank) -> Result<ConsumableActivation, ConsumableRejection> {
        move |tank| tank.activate_consumable(id, active, at)
    }

    const FORWARD: u8 = 1;
    const REVERSE: u8 = 2;
    const LEFT: u8 = 4;
    const HALF_SPEED: u8 = 16;
    const BRAKE: u8 = 64;
    const HARD: GroundContact = GroundContact {
        surface_loads: [1.0, 0.0, 0.0],
        pitch: 0.0,
    };

    fn tank(ammo: Vec<(i32, u16)>) -> Tank {
        Tank::new(
            BattleParameters::default(),
            Vec3::ZERO,
            Vec3::ZERO,
            100,
            ammo,
            Some(VehiclePerformance {
                artillery: false,
                forward_speed: 12.0,
                reverse_speed: 4.0,
                hull_traverse: 0.8,
                mobility: Default::default(),
                ramming: Default::default(),
                turret_bounds: None,
                turret_pivot: None,
                armor: Default::default(),
                spotting: None,
                spotting_crew: None,
                device_health: Default::default(),
                crew_hit_chance_factor: 1.0,
                gunner_materials: vec![],
                gun: GunPerformance {
                    turret_traverse: 0.5,
                    gun_traverse: 0.0,
                    yaw_limits: None,
                    min_pitch: vec![(0.0, -0.4), (1.0, -0.4)],
                    max_pitch: vec![(0.0, 0.2), (1.0, 0.2)],
                    aiming_time: 2.0,
                    base_dispersion_angle: Some(0.005),
                    dispersion_turret_rotation: 0.0,
                    dispersion_after_shot: 0.0,
                    dispersion_multiplier: 1.0,
                    dispersion_additive_multiplier: 1.0,
                    dispersion_while_damaged: 1.0,
                    shot_position: None,
                    barrel_tip_z: None,
                    overturned_shot_interval_factor: 1.0,
                    shell_damage: [(10, 36), (20, 90)].into(),
                    shell_ranges: [(10, 720.0), (20, 600.0)].into_iter().collect(),
                    shell_ballistics: [
                        (
                            10,
                            test_ballistics(36.0, wot_shared_kernel::ShellKind::ArmorPiercing),
                        ),
                        (
                            20,
                            test_ballistics(
                                90.0,
                                wot_shared_kernel::ShellKind::HighExplosive {
                                    shield_penetration: true,
                                    obstacle_penetration: true,
                                },
                            ),
                        ),
                    ]
                    .into(),
                    shell_effects: [
                        (
                            10,
                            ShellEffects {
                                kind: 2,
                                caliber_mm: 37.0,
                                legacy_index: 17,
                                prefab_index: 2,
                                damage_log_type: Some(1),
                                premium: false,
                                pierced_sticker: None,
                                resisted_sticker: None,
                            },
                        ),
                        (
                            20,
                            ShellEffects {
                                kind: 1,
                                caliber_mm: 37.0,
                                legacy_index: 19,
                                prefab_index: 1,
                                damage_log_type: Some(7),
                                premium: false,
                                pierced_sticker: None,
                                resisted_sticker: None,
                            },
                        ),
                    ]
                    .into(),
                    loading: GunLoading {
                        capacity: 1,
                        reload_time: 3.0,
                        intra_clip_time: 0.0,
                        forced_reload_time: 0.0,
                        autoreload_times: vec![],
                    },
                },
            }),
        )
    }

    fn test_ballistics(damage: f32, kind: wot_shared_kernel::ShellKind) -> ShellBallistics {
        ShellBallistics {
            kind,
            caliber_mm: 37.0,
            penetration_mm: [100.0, 100.0],
            penetration_randomization: 0.0,
            damage_randomization: 0.0,
            uniform_penetration: false,
            uniform_damage: false,
            far_damage: damage,
            damage_limited_range: f32::INFINITY,
            device_damage: [0.0; 2],
            explosive: None,
            speed: BattleParameters::default().fallback_gun_ray_speed_mps,
            gravity: 0.0,
            normalization: 5.0_f32.to_radians(),
            ricochet_cos: 70.0_f32.to_radians().cos(),
            device_protection: Default::default(),
            trace_ricochet: true,
            obstacle_damage: None,
            obstacle_penetration_loss: None,
        }
    }

    #[test]
    fn shell_velocity_multiplier_scales_launch_and_flight() {
        let stock = tank(vec![(10, 1)]);
        for (multiplier, expected_speed) in [(2.0, 900.0), (0.001, 0.45), (0.0, 0.0)] {
            let parameters = BattleParameters {
                shell_velocity_multiplier: multiplier,
                ..BattleParameters::default()
            };
            let mut tuned_crew = crew(Tank::new(
                parameters,
                Vec3::ZERO,
                Vec3::ZERO,
                100,
                vec![(10, 1)],
                stock.performance.clone(),
            ));
            let shot = tuned_crew.attempts_to(fire_at(Instant::now())).unwrap();
            assert!((shot.ballistics.speed - expected_speed).abs() < 0.001);
            assert_eq!(tuned_crew.asks(Tank::gun_ray).speed, shot.ballistics.speed);
            let flight = Flight::new(shot, &parameters);
            if expected_speed == 0.0 {
                assert!(flight.step(1.0, &parameters).is_none());
            } else {
                let expected_seconds = shot.max_distance / expected_speed;
                let step = flight.step(expected_seconds + 1.0, &parameters).unwrap();
                assert_eq!(step.distance, shot.max_distance);
                assert!((step.seconds - expected_seconds).abs() < 0.001);
            }
        }
    }

    #[test]
    fn rescheduling_the_ruinberg_shell_preserves_its_in_flight_sample() {
        let parameters = BattleParameters::default();
        let mut gunner = crew(tank(vec![(10, 1)]));
        let mut shot = gunner.attempts_to(fire_at(Instant::now())).unwrap();
        let velocity = Vec3::new(-336.73807, 83.213104, 62.662617);
        shot.origin = Vec3::new(414.7236, 13.157646, -135.18816);
        shot.direction = velocity.normalize();
        shot.ballistics.speed = velocity.length();
        shot.ballistics.gravity = 95.965675;
        shot.max_distance = 10000.0;

        let mut full = Flight::new(shot, &parameters);
        let mut interrupted = Flight::new(shot, &parameters);
        let step = full.step(0.125, &parameters).unwrap();
        let split = 0.1;
        let sample = step.tracer_sample(split);
        let expected = shot.origin + velocity * split
            - Vec3::Y * (0.5 * shot.ballistics.gravity * split * split);
        assert!(sample.origin.distance(expected) < 0.001);
        interrupted.advance(&step, split);
        assert_eq!(interrupted.shot.origin, sample.origin);
        assert_eq!(interrupted.shot.travelled, sample.travelled);
        assert_eq!(interrupted.shot.max_distance, sample.max_distance);

        let remainder = interrupted.step(step.seconds - split, &parameters).unwrap();
        assert!(
            remainder
                .velocity_at(0.0)
                .distance(sample.direction * sample.ballistics.speed)
                < 0.001
        );
        interrupted.advance(&remainder, remainder.seconds);
        full.advance(&step, step.seconds);
        assert!(interrupted.shot.origin.distance(full.shot.origin) < 0.001);
        assert!((interrupted.shot.travelled - full.shot.travelled).abs() < 0.003);
        assert!((interrupted.shot.max_distance - full.shot.max_distance).abs() < 0.003);
        assert!(
            remainder
                .velocity_at(remainder.seconds)
                .distance(step.velocity_at(step.seconds))
                < 0.001
        );

        shot.max_distance = 2.625;
        let mut short = Flight::new(shot, &parameters);
        let last = short.step(0.125, &parameters).unwrap();
        let end = last.tracer_sample(last.seconds);
        short.advance(&last, last.seconds);
        assert_eq!(short.shot.origin, end.origin);
        assert_eq!(short.shot.travelled, shot.max_distance);
        assert_eq!(end.max_distance, 0.0);
        assert_eq!(short.shot.max_distance, 0.0);
        assert!(short.finished());
    }

    #[test]
    fn turret_multiplier_scales_horizontal_traverse_at_launch() {
        let mut profile = tank(vec![]).performance.unwrap();
        profile.gun.turret_traverse = 2.0;
        profile.gun.gun_traverse = 0.1;
        for (multiplier, yaw_limits, expected_yaw) in [
            (0.0, None, 0.0),
            (0.25, None, 0.125),
            (2.0, None, 1.0),
            (f32::MAX, None, 1.5),
            (0.25, Some([-0.2, 0.3]), 0.125),
            (2.0, Some([-0.2, 0.3]), 0.3),
            (2.0, Some([0.0, 0.0]), 0.0),
        ] {
            profile.gun.yaw_limits = yaw_limits;
            let mut gunner = crew(Tank::new(
                BattleParameters {
                    turret_rotation_speed_multiplier: multiplier,
                    ..BattleParameters::default()
                },
                Vec3::ZERO,
                Vec3::ZERO,
                100,
                Vec::new(),
                Some(profile.clone()),
            ));
            gunner.attempts_to(aim_at(Aim::HullAngles {
                yaw: 1.5,
                pitch: 0.2,
            }));
            gunner.attempts_to(traverse_for(0.25));
            assert!((gunner.asks(|vehicle| vehicle.gun_yaw) - expected_yaw).abs() < 0.001);
            assert!((gunner.asks(|vehicle| vehicle.gun_pitch) - 0.025).abs() < 0.001);
            assert!(
                gunner
                    .ability()
                    .performance
                    .as_ref()
                    .unwrap()
                    .gun
                    .turret_traverse
                    .is_finite()
            );
        }
    }

    #[test]
    fn battle_multipliers_scale_fitted_chassis_and_gun() {
        let now = Instant::now();
        let mut stock = tank(vec![(10, 4)]);
        let profile = stock.performance.as_mut().unwrap();
        profile.mobility.traverse_limit = Some(0.5);
        profile.gun.loading.intra_clip_time = 2.0;
        profile.gun.loading.forced_reload_time = 4.0;
        let tuned = Tank::new(
            BattleParameters {
                hull_rotation_speed_multiplier: 2.0,
                reload_time_multiplier: 0.5,
                ..BattleParameters::default()
            },
            Vec3::ZERO,
            Vec3::ZERO,
            100,
            vec![(10, 4)],
            stock.performance.clone(),
        );
        let mut stock_crew = crew(stock);
        stock_crew.attempts_to(drive(LEFT));
        let mut tuned_crew = crew(tuned);
        tuned_crew.attempts_to(drive(LEFT));
        let yaw_acceleration =
            |tank: &mut Tank| tank.drive_demand(0.1, HARD, 0.0, 0.0).yaw_acceleration;
        assert!(stock_crew.attempts_to(yaw_acceleration).abs() > 0.0);
        assert_eq!(
            tuned_crew.attempts_to(yaw_acceleration),
            2.0 * stock_crew.attempts_to(yaw_acceleration)
        );
        let tuned_profile = tuned_crew.ability().performance.as_ref().unwrap();
        assert_eq!(tuned_profile.gun.turret_traverse, 0.5);
        assert_eq!(tuned_profile.gun.loading.intra_clip_time, 1.0);
        assert_eq!(tuned_profile.gun.loading.forced_reload_time, 2.0);
        tuned_crew.attempts_to(fire_at(now)).unwrap();
        let timer = tuned_crew.asks(Tank::reload_timers)[0].unwrap();
        assert_eq!(timer.seconds, 1.5);
        assert!(
            !tuned_crew
                .attempts_to(|vehicle| vehicle.advance_ammunition(now + Duration::from_secs(1)))
        );
        assert!(tuned_crew.attempts_to(|vehicle| vehicle.advance_ammunition(timer.deadline)));
        assert!(tuned_crew.attempts_to(fire_at(timer.deadline)).is_ok());
    }

    #[test]
    fn gameplay_mobility_scales_power_and_mass_and_can_bypass_the_speed_governor() {
        let mut driver = crew(tank(vec![]));
        driver.attempts_to(drive(FORWARD));
        let mass = driver.asks(Tank::effective_mass_kg);
        let acceleration = driver
            .attempts_to(drive_on(HARD, 8.0))
            .longitudinal_acceleration;
        driver.ability_mut().parameters.horsepower_multiplier = 2.0;
        assert!(
            driver
                .attempts_to(drive_on(HARD, 8.0))
                .longitudinal_acceleration
                > acceleration
        );
        driver.ability_mut().parameters.weight_multiplier = 2.0;
        assert_eq!(driver.asks(Tank::effective_mass_kg), 2.0 * mass);
        assert_eq!(
            driver
                .attempts_to(drive_on(HARD, 8.0))
                .longitudinal_acceleration,
            acceleration
        );

        for (flags, speed) in [(FORWARD, 13.0), (REVERSE, -5.0)] {
            driver.attempts_to(drive(flags));
            assert!(
                driver
                    .attempts_to(drive_on(HARD, speed))
                    .longitudinal_acceleration
                    * speed
                    < 0.0
            );
            driver.ability_mut().parameters.speed_limit_enabled = false;
            assert!(
                driver
                    .attempts_to(drive_on(HARD, speed))
                    .longitudinal_acceleration
                    * speed
                    > 0.0
            );
            driver.ability_mut().parameters.speed_limit_enabled = true;
        }
        driver.ability_mut().parameters.horsepower_multiplier = 0.0;
        assert!(
            driver
                .attempts_to(drive_on(HARD, 0.0))
                .longitudinal_acceleration
                .abs()
                < f32::EPSILON
        );
    }

    #[test]
    fn throttle_can_cross_zero_in_the_same_step_after_rolling_the_other_way() {
        let tank = tank(vec![]);
        let step = crate::domain::parameters::PHYSICS_STEP_SECONDS;
        let mut driver = crew(tank);
        for (flags, sign) in [(FORWARD, 1.0), (REVERSE, -1.0)] {
            driver.attempts_to(drive(flags));
            let speed_after = |vehicle: &mut Tank, speed| {
                speed
                    + vehicle
                        .drive_demand(step, HARD, speed, 0.0)
                        .longitudinal_acceleration
                        * step
            };
            assert!(
                driver.attempts_to(|vehicle| speed_after(vehicle, -0.003 * sign)) * sign > 0.01
            );
            assert!(driver.attempts_to(|vehicle| speed_after(vehicle, -3.0 * sign)) * sign < 0.0);
        }
    }

    #[test]
    fn regeneration_waits_for_the_last_hp_loss_and_never_revives() {
        let tank = tank(vec![]);
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut commander = crew(tank);
        assert_eq!(commander.attempts_to(take_hit(20, start)), (100, 80));
        assert_eq!(commander.attempts_to(regenerate_at(at(10))), None);

        commander.ability_mut().parameters.regeneration = true;
        assert_eq!(
            commander.ability().parameters.regeneration_delay_seconds,
            10
        );
        assert_eq!(commander.attempts_to(take_hit(10, at(10))), (80, 70));
        assert_eq!(commander.attempts_to(take_hit(5, at(18))), (70, 65));
        assert_eq!(commander.attempts_to(take_hit(0, at(19))), (65, 65));
        assert_eq!(commander.attempts_to(regenerate_at(at(27))), None);
        assert_eq!(
            commander.attempts_to(regenerate_at(at(28))),
            Some((65, 100))
        );
        assert_eq!(commander.attempts_to(regenerate_at(at(28))), None);

        commander
            .ability_mut()
            .parameters
            .regeneration_delay_seconds = 2;
        assert_eq!(commander.attempts_to(take_hit(30, at(29))), (100, 70));
        assert_eq!(commander.attempts_to(regenerate_at(at(30))), None);
        assert_eq!(commander.attempts_to(take_hit(u16::MAX, at(31))), (70, 0));
        assert_eq!(commander.attempts_to(regenerate_at(at(31))), None);
        assert_eq!(commander.attempts_to(regenerate_at(at(60))), None);
    }

    #[test]
    fn physical_drive_uses_equipped_power_and_surface_without_integrating_gravity_or_pose() {
        let mut driver = crew(tank(vec![]));
        driver.attempts_to(drive(FORWARD));
        let demand = driver.attempts_to(drive_on(HARD, 2.0));
        let downhill = GroundContact { pitch: 0.2, ..HARD };
        let soft = GroundContact {
            surface_loads: [0.0, 0.0, 1.0],
            ..HARD
        };
        assert_eq!(
            demand.longitudinal_acceleration,
            driver
                .attempts_to(drive_on(downhill, 2.0))
                .longitudinal_acceleration
        );
        assert!(
            demand.longitudinal_acceleration
                > driver
                    .attempts_to(drive_on(soft, 2.0))
                    .longitudinal_acceleration
        );
        let standard = driver.attempts_to(drive_on(HARD, 8.0));
        let mobility = &mut driver.ability_mut().performance.as_mut().unwrap().mobility;
        mobility.power_per_kg *= 2.0;
        mobility.max_climb_angle = Some(0.1);
        assert!(
            driver
                .attempts_to(drive_on(HARD, 8.0))
                .longitudinal_acceleration
                > standard.longitudinal_acceleration
        );
        let uphill = GroundContact {
            pitch: -0.2,
            ..HARD
        };
        assert_eq!(
            driver
                .attempts_to(drive_on(uphill, 0.0))
                .longitudinal_acceleration,
            0.0
        );
        assert_eq!(driver.asks(|vehicle| vehicle.position), Vec3::ZERO);
        assert_eq!(driver.asks(Tank::track_speeds), [0.0, 0.0]);
    }

    #[test]
    fn physical_governor_preserves_coasting_braking_and_powered_downhill_limit() {
        let tank = tank(vec![]);
        let downhill = GroundContact { pitch: 0.2, ..HARD };
        let seconds = 1.0 / 60.0;
        let mut driver = crew(tank);
        for (flags, ground, expected) in [
            (FORWARD, HARD, 12.0),
            (REVERSE, HARD, -4.0),
            (FORWARD | HALF_SPEED, downhill, 6.0),
            (FORWARD, downhill, 18.0),
        ] {
            driver.attempts_to(drive(flags));
            let mut speed = 0.0;
            for _ in 0..2400 {
                let command =
                    driver.attempts_to(|vehicle| vehicle.drive_demand(seconds, ground, speed, 0.0));
                let gravity = driver.ability().parameters.gravity_mps2 * ground.pitch.sin();
                speed += (command.longitudinal_acceleration + gravity) * seconds;
            }
            assert!(
                (speed - expected).abs() < 0.001,
                "flags {flags}, speed {speed}"
            );
        }
        driver.attempts_to(|vehicle| vehicle.sync_physics(Vec3::ZERO, Vec3::ZERO, 8.0, 0.0, true));
        driver.attempts_to(drive(0));
        let coast = driver
            .attempts_to(|vehicle| vehicle.drive_demand(seconds, HARD, 8.0, 0.0))
            .longitudinal_acceleration;
        driver.attempts_to(drive(BRAKE));
        let brake = driver
            .attempts_to(|vehicle| vehicle.drive_demand(seconds, HARD, 8.0, 0.0))
            .longitudinal_acceleration;
        assert!((coast + driver.ability().parameters.coast_deceleration_mps2).abs() < 0.001);
        assert!(brake < coast && coast < 0.0);
    }

    #[test]
    fn physical_pivots_and_chassis_animation_use_track_geometry_and_solved_velocity() {
        let mut driver = crew(tank(vec![]));
        driver.attempts_to(drive(LEFT));
        let demand = driver.attempts_to(drive_on(HARD, 0.0));
        assert!(demand.yaw_acceleration < 0.0);
        assert_eq!(demand.longitudinal_acceleration, 0.0);
        assert!(!demand.requests_travel);
        assert!(driver.attempts_to(drive_on(HARD, -3.0)).yaw_acceleration > 0.0);
        driver
            .ability_mut()
            .performance
            .as_mut()
            .unwrap()
            .mobility
            .rotation_around_center = false;
        let demand = driver.attempts_to(drive_on(HARD, 0.0));
        assert!(demand.requests_travel && demand.longitudinal_acceleration > 0.0);
        let forward_speed = demand.longitudinal_acceleration * 0.1;
        let yaw_rate = demand.yaw_acceleration * 0.1;
        driver.attempts_to(|vehicle| {
            vehicle.sync_physics(Vec3::Z, Vec3::ZERO, forward_speed, yaw_rate, true)
        });
        let [left, right] = driver.asks(Tank::track_speeds);
        assert!(left.abs() < 0.001 && right > 0.0);
        driver
            .ability_mut()
            .performance
            .as_mut()
            .unwrap()
            .mobility
            .track_lock = true;
        driver.attempts_to(drive(BRAKE | LEFT));
        assert!(driver.attempts_to(drive_on(HARD, 8.0)).track_locked);
    }

    #[test]
    fn side_and_roof_thresholds_use_total_hull_tilt_and_arena_parameters() {
        let mut gunner = crew(tank(vec![]));
        for (roll, pitch, tipped, roof) in [
            (69.9_f32, 0.0_f32, false, false),
            (70.1, 0.0, true, false),
            (-119.9, 0.0, true, false),
            (-120.1, 0.0, true, true),
            (65.0, 65.0, true, false),
        ] {
            let angles = Vec3::new(roll.to_radians(), pitch.to_radians(), 0.0);
            gunner.attempts_to(|vehicle| vehicle.sync_physics(Vec3::ZERO, angles, 0.0, 0.0, false));
            assert_eq!(gunner.asks(Tank::is_tipped), tipped);
            assert_eq!(gunner.asks(Tank::is_roof_down), roof);
            assert!(
                !gunner.asks(Tank::is_resting_on_side)
                    && !gunner.asks(Tank::gun_locked_by_overturn)
            );
        }
        gunner.ability_mut().parameters.tip_terrain_roll_radians = 100.0_f32.to_radians();
        gunner.ability_mut().parameters.overturn_roll_radians = 140.0_f32.to_radians();
        gunner.attempts_to(|vehicle| {
            vehicle.sync_physics(Vec3::ZERO, Vec3::X * 90.0_f32.to_radians(), 0.0, 0.0, true)
        });
        assert!(!gunner.asks(Tank::is_tipped));
        gunner.attempts_to(|vehicle| {
            vehicle.sync_physics(Vec3::ZERO, Vec3::X * 130.0_f32.to_radians(), 0.0, 0.0, true)
        });
        assert!(gunner.asks(Tank::is_resting_on_side));
    }

    #[test]
    fn only_the_roof_down_pose_holds_aim_and_leaving_it_releases_the_lock() {
        let mut gunner = crew(tank(vec![]));
        for roll in [-100.0_f32, 100.0] {
            gunner.attempts_to(|vehicle| {
                vehicle.sync_physics(Vec3::Y, Vec3::X * roll.to_radians(), 0.0, 0.0, false)
            });
            assert!(gunner.asks(Tank::is_tipped));
            assert_eq!(gunner.asks(Tank::fixed_aim), None);
            let previous = gunner.asks(Tank::turret_yaw);
            assert!(gunner.attempts_to(aim_at(Aim::HullAngles {
                yaw: roll.signum(),
                pitch: 0.0
            })));
            gunner.attempts_to(traverse_for(1.0));
            assert_ne!(gunner.asks(Tank::turret_yaw), previous);
        }
        assert!(gunner.attempts_to(aim_at(Aim::HullAngles {
            yaw: 1.0,
            pitch: -0.2
        })));
        gunner.attempts_to(traverse_for(0.2));
        let packed = gunner.asks(Tank::packed_gun_angles);
        let angles = [
            gunner.asks(|vehicle| vehicle.gun_yaw),
            gunner.asks(|vehicle| vehicle.gun_pitch),
        ];
        gunner.attempts_to(|vehicle| {
            vehicle.sync_physics(Vec3::Y, Vec3::X * std::f32::consts::PI, 0.0, 0.0, false)
        });
        assert_eq!(gunner.asks(Tank::fixed_aim), None);
        gunner.attempts_to(|vehicle| vehicle.set_body_support(true));
        assert_eq!(gunner.asks(Tank::fixed_aim), Some(angles));
        assert!(!gunner.attempts_to(aim_at(Aim::WorldPoint(Vec3::Z * 20.0))));
        assert!(!gunner.attempts_to(traverse_for(1.0)));
        assert_eq!(gunner.asks(Tank::packed_gun_angles), packed);
        gunner.attempts_to(|vehicle| {
            vehicle.sync_physics(
                Vec3::Y,
                Vec3::X * std::f32::consts::FRAC_PI_2,
                0.0,
                0.0,
                false,
            )
        });
        assert!(gunner.asks(Tank::is_tipped));
        assert_eq!(gunner.asks(Tank::fixed_aim), None);
        gunner.attempts_to(traverse_for(1.0));
        assert_eq!(gunner.asks(Tank::packed_gun_angles), packed);
        assert!(gunner.attempts_to(aim_at(Aim::HullAngles {
            yaw: -1.0,
            pitch: 0.1
        })));
        gunner.attempts_to(traverse_for(1.0));
        assert_ne!(gunner.asks(Tank::packed_gun_angles), packed);
    }

    #[test]
    fn hydraulic_siege_changes_speed_limits_only_when_the_switch_finishes() {
        let mut driver = crew(tank(vec![]));
        let start = Instant::now();
        assert_eq!(
            driver.attempts_to(|vehicle| vehicle.switch_siege(true, start)),
            "siege_unavailable"
        );
        driver
            .ability_mut()
            .performance
            .as_mut()
            .unwrap()
            .mobility
            .hydraulic_siege = Some(wot_shared_kernel::HydraulicSiege {
            enter_seconds: 2.0,
            exit_seconds: 1.3,
            damaged_engine_factor: 2.0,
            speed_delta: [-2.0, -1.0],
        });
        let limits = |vehicle: &Tank| {
            let performance = vehicle.performance.as_ref().unwrap();
            [performance.forward_speed, performance.reverse_speed]
        };
        for (enable, at, duration, switching, before, after) in [
            (true, start, 2000, 1, [12.0, 4.0], [10.0, 3.0]),
            (
                false,
                start + Duration::from_secs(3),
                1300,
                3,
                [10.0, 3.0],
                [12.0, 4.0],
            ),
        ] {
            assert_eq!(
                driver.attempts_to(|vehicle| vehicle.switch_siege(enable, at)),
                "accepted"
            );
            assert_eq!(
                driver.attempts_to(|vehicle| vehicle.switch_siege(!enable, at)),
                "siege_switch_in_progress"
            );
            let end = at + Duration::from_millis(duration);
            assert!(!driver.attempts_to(|vehicle| {
                vehicle.finish_siege_switch(end - Duration::from_millis(1))
            }));
            assert_eq!(driver.asks(Tank::siege_state), switching);
            assert_eq!(driver.asks(limits), before);
            assert!(driver.attempts_to(|vehicle| vehicle.finish_siege_switch(end)));
            assert_eq!(driver.asks(limits), after);
        }
    }

    #[test]
    fn supported_side_applies_reload_targeting_and_vision_penalties_until_righted() {
        use std::f32::consts::FRAC_PI_2;
        let mut gunner = crew(tank(vec![(10, 5)]));
        let now = Instant::now();
        let tank = gunner.ability_mut();
        tank.side_factors = crate::domain::recovery::SideFactors {
            reload_time: 2.0,
            turret_rotation: 0.5,
            gun_rotation: 0.5,
            aiming_time: 2.0,
            dispersion: 2.0,
            vision: 0.5,
            firing_allowed: true,
        };
        tank.parameters.combat_rng = true;
        let performance = tank.performance.as_mut().unwrap();
        performance.gun.loading.reload_time = 8.0;
        performance.gun.base_dispersion_angle = Some(0.005);
        performance.spotting = Some(wot_shared_kernel::VehicleSpotting {
            modifiers: Default::default(),
            view_range: 400.0,
            radio_range: 500.0,
            still_concealment: 0.0,
            moving_concealment: 0.0,
            firing_multiplier: 1.0,
            hull_bounds: [-Vec3::ONE, Vec3::ONE],
            hull_offset: Vec3::ZERO,
            turret_offset: Vec3::ZERO,
            turret_top: 1.0,
            gun_mount: Vec3::ZERO,
        });
        let base = tank.targeting_modifiers();
        gunner.attempts_to(fire_at(now)).unwrap();
        let tank = gunner.ability_mut();
        let roll = Vec3::X * FRAC_PI_2;
        let tipped_at = now + Duration::from_secs(2);
        tank.sync_physics(Vec3::ZERO, roll, 0.0, 0.0, false);
        assert_eq!(tank.targeting_modifiers(), base);
        tank.sync_physics(Vec3::ZERO, roll, 0.0, 0.0, true);
        assert!(tank.advance_ammunition(tipped_at));
        assert_eq!(tank.reload_timers()[0].unwrap().remaining(tipped_at), 12.0);
        let modifiers = tank.targeting_modifiers();
        assert_eq!(
            modifiers,
            [base[0] * 2.0, base[1] * 2.0, base[2] * 0.5, base[3] * 0.5]
        );
        assert_eq!(
            tank.spotting_state(12, 1, false, false, tipped_at)
                .view_range,
            200.0
        );
        assert!(!tank.gun_lock_active());
        tank.sync_physics(Vec3::ZERO, Vec3::ZERO, 0.0, 0.0, true);
        let righted = tipped_at + Duration::from_secs(4);
        assert!(tank.advance_ammunition(righted));
        assert_eq!(tank.reload_timers()[0].unwrap().remaining(righted), 4.0);
        assert_eq!(tank.targeting_modifiers(), base);
        assert_eq!(
            tank.spotting_state(12, 1, false, false, righted).view_range,
            400.0
        );

        let filled = righted + Duration::from_secs(4);
        assert!(tank.advance_ammunition(filled));
    }

    #[test]
    fn tipped_hulls_lose_drive_and_only_a_ground_supported_roof_blocks_fire() {
        let mut driver = crew(tank(vec![(10, 2)]));
        driver.attempts_to(drive(FORWARD));
        let roof_down = Vec3::X * std::f32::consts::PI;
        driver.attempts_to(|vehicle| vehicle.sync_physics(Vec3::Y, roof_down, 0.0, 0.0, false));
        assert_eq!(
            driver.attempts_to(|vehicle| vehicle.scenery_push_load(0.1, false)),
            0.0
        );
        assert_eq!(
            driver
                .attempts_to(drive_on(HARD, 0.0))
                .longitudinal_acceleration,
            0.0
        );
        let now = Instant::now();
        driver.attempts_to(|vehicle| vehicle.set_body_support(true));
        assert_eq!(
            driver.attempts_to(fire_at(now)).err(),
            Some("vehicle_overturned")
        );
        driver.attempts_to(|vehicle| vehicle.set_body_support(false));
        assert!(driver.attempts_to(fire_at(now)).is_ok());
        driver.attempts_to(|vehicle| {
            vehicle.sync_physics(
                Vec3::Y,
                Vec3::X * std::f32::consts::FRAC_PI_2,
                0.0,
                0.0,
                true,
            )
        });
        let ready = driver.asks(Tank::reload_timers)[0].unwrap().deadline;
        driver.attempts_to(|vehicle| vehicle.advance_ammunition(ready));
        assert!(driver.attempts_to(fire_at(ready)).is_ok());
        driver.attempts_to(|vehicle| vehicle.sync_physics(Vec3::ZERO, Vec3::ZERO, 0.0, 0.0, true));
        assert!(!driver.asks(Tank::is_tipped));
        assert!(
            driver
                .attempts_to(drive_on(HARD, 0.0))
                .longitudinal_acceleration
                > 0.0
        );
    }

    #[test]
    fn public_gun_angles_match_the_native_packed_property() {
        let mut tank = tank(vec![]);
        tank.gun_yaw = 0.75;
        tank.gun_pitch = -0.07;
        let mut gunner = crew(tank);
        let packed = gunner.asks(Tank::packed_gun_angles);
        assert_eq!(packed >> 6, 634);
        assert_eq!(packed & 63, 35);
        gunner.ability_mut().gun_yaw += 0.0001;
        gunner.ability_mut().gun_pitch += 0.0001;
        assert_eq!(gunner.asks(Tank::packed_gun_angles), packed);
    }

    #[test]
    fn gun_traverses_at_its_configured_rate_and_stops_at_the_arc_limit() {
        let mut tank = tank(vec![]);
        tank.performance.as_mut().unwrap().gun.yaw_limits = Some([-0.1, 0.3]);
        let mut gunner = crew(tank);
        assert!(gunner.attempts_to(aim_at(Aim::HullAngles {
            yaw: 1.2,
            pitch: -0.9
        })));
        assert!(gunner.attempts_to(traverse_for(0.2)));
        assert!((gunner.asks(|vehicle| vehicle.gun_yaw) - 0.1).abs() < 0.001);
        assert!(!gunner.attempts_to(traverse_for(1.0)));
        assert_eq!(gunner.asks(|vehicle| vehicle.gun_yaw), 0.3);
        assert_eq!(gunner.asks(|vehicle| vehicle.gun_pitch), -0.4);
        assert_eq!(gunner.asks(Tank::packed_gun_angles) & 63, 0);
    }

    #[test]
    fn nearby_crosshair_target_stays_locked_with_an_offset_gun_on_a_slope() {
        let mut tank = tank(vec![]);
        let profile = tank.performance.as_mut().unwrap();
        profile.turret_pivot = Some(Vec3::new(0.0, 2.0, -0.6));
        profile.gun.shot_position = Some(Vec3::new(0.4, 0.5, 1.2));
        tank.position = Vec3::new(16.0, 0.63, -10.0);
        tank.yaw = 0.8;
        tank.set_hull_tilt(Vec3::new(0.12, -0.2, 0.8));
        tank.gun_yaw = 0.82;
        tank.gun_pitch = 0.15;
        let mut gunner = crew(tank);
        let expected = gunner.asks(Tank::gun_ray);
        let target = expected.origin + expected.direction * 3.0;
        gunner.ability_mut().gun_yaw = -0.5;
        assert!(gunner.attempts_to(aim_at(Aim::WorldPoint(target))));
        for _ in 0..40 {
            gunner.attempts_to(traverse_for(0.1));
        }
        let settled = gunner.asks(Tank::packed_gun_angles);
        assert!(gunner.asks(Tank::gun_ray).origin.distance(expected.origin) < 0.001);
        assert!(
            gunner
                .asks(Tank::gun_ray)
                .direction
                .distance(expected.direction)
                < 0.001
        );
        for _ in 0..20 {
            gunner.attempts_to(traverse_for(0.1));
            assert_eq!(gunner.asks(Tank::packed_gun_angles), settled);
        }
    }

    #[test]
    fn a_banked_gun_compensates_world_gravity_from_its_offset_muzzle() {
        let mut tank = tank(vec![(10, 1)]);
        tank.parameters.combat_rng = false;
        let profile = tank.performance.as_mut().unwrap();
        profile.turret_pivot = Some(Vec3::new(0.2, 2.0, -0.6));
        profile.gun.shot_position = Some(Vec3::new(0.6, 0.5, 1.2));
        let shell = profile.gun.shell_ballistics.get_mut(&10).unwrap();
        shell.speed = 200.0;
        shell.gravity = 12.0;
        tank.position = Vec3::new(16.0, 0.63, -10.0);
        tank.yaw = 0.8;
        tank.set_hull_tilt(Vec3::new(0.4, -0.25, 0.8));
        tank.gun_yaw = 0.82;
        tank.gun_pitch = -0.15;
        let mut gunner = crew(tank);
        let expected = gunner.asks(Tank::gun_ray);
        let seconds = 1.8;
        let drop = Vec3::Y * (0.5 * 12.0 * seconds * seconds);
        let target = expected.origin + expected.direction * (expected.speed * seconds) - drop;

        gunner.ability_mut().gun_yaw = -0.5;
        gunner.ability_mut().gun_pitch = 0.0;
        assert!(gunner.attempts_to(aim_at(Aim::WorldPoint(target))));
        assert!(!gunner.attempts_to(traverse_for(10.0)));
        let shot = gunner.attempts_to(fire_at(Instant::now())).unwrap();
        let endpoint = shot.origin + shot.direction * (shot.ballistics.speed * seconds) - drop;
        assert!(endpoint.distance(target) < 0.001, "{endpoint} vs {target}");
    }

    #[test]
    fn shot_uses_server_origin_and_aim_and_consumes_one_round_after_reload() {
        let now = Instant::now();
        let mut shooter = tank(vec![(10, 1), (20, 1)]);
        shooter.parameters.combat_rng = false;
        let mut target = tank(vec![]);
        target.position = Vec3::X * 25.0;
        let mut gunner = crew(shooter);
        assert!(!gunner.attempts_to(aim_at(Aim::WorldPoint(Vec3::splat(f32::NAN)))));
        assert!(gunner.attempts_to(aim_at(Aim::WorldPoint(target.position + Vec3::Y))));
        gunner.attempts_to(traverse_for(4.0));
        let shot = gunner.attempts_to(fire_at(now)).unwrap();
        assert!(
            (target.position + Vec3::Y - shot.origin)
                .cross(shot.direction)
                .length()
                < 0.001
        );
        assert_eq!(shot.damage, 36);
        assert_eq!(shot.max_distance, 720.0);
        assert_eq!((shot.effects.kind, shot.effects.legacy_index), (2, 17));
        let mut victim = crew(target);
        assert_eq!(victim.attempts_to(take_hit(shot.damage, now)), (100, 64));
        assert_eq!(gunner.asks(Tank::rounds).next(), Some((10, 0, 0)));
        assert_eq!(gunner.asks(Tank::shell_settings), [20, 20]);
        assert_eq!(
            gunner
                .attempts_to(fire_at(now + Duration::from_secs(1)))
                .err(),
            Some("reloading")
        );
        let ready = now + Duration::from_secs(3);
        assert!(gunner.attempts_to(|vehicle| vehicle.advance_ammunition(ready)));
        let shot = gunner.attempts_to(fire_at(ready)).unwrap();
        assert_eq!(shot.damage, 90);
        assert_eq!(shot.max_distance, 600.0);
        let mut distant = tank(vec![]);
        distant.position = shot.origin + shot.direction * 650.0 - Vec3::Y;
        assert!((distant.position - shot.origin).length() > shot.max_distance);
        assert_eq!((shot.effects.kind, shot.effects.legacy_index), (1, 19));
        assert_eq!(victim.attempts_to(take_hit(shot.damage, now)), (64, 0));
        assert_eq!(gunner.attempts_to(fire_at(ready)).err(), Some("empty"));
    }

    #[test]
    fn a_shell_without_damage_data_is_rejected_without_consuming_a_round() {
        let mut gunner = crew(tank(vec![(30, 1)]));
        assert_eq!(
            gunner.attempts_to(fire_at(Instant::now())).err(),
            Some("shell_damage_unavailable")
        );
        assert_eq!(gunner.asks(Tank::rounds).next(), Some((30, 1, 1)));
    }
}
