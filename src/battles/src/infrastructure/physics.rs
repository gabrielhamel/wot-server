use super::motion::SceneryMotion;
use super::obstacles::{Breakage, Scenery, SceneryColliders};
use super::terrain::Terrain;
use super::{BattleParameters, Participant, ParticipantId, Result, Tank, Vec2, Vec3};
use crate::domain::parameters::{
    MAX_ANGULAR_SPEED, MAX_LINEAR_SPEED, MIN_COLLIDER_HALF_EXTENT, PHYSICS_HZ,
    PHYSICS_STEP_SECONDS as STEP_SECONDS,
};
use glam::{EulerRot, Quat, Vec3Swizzles};
use rapier3d::parry::shape::{Cuboid, RoundCuboid, Shape};
use rapier3d::prelude::{
    ColliderBuilder, ColliderHandle, PhysicsWorld, Pose, QueryFilter, Ray, RigidBody,
    RigidBodyBuilder, RigidBodyHandle, Rotation, SharedShape, Vector,
};
use std::collections::{BTreeMap, HashMap, HashSet};

mod collision_response;
mod contacts;
mod impacts;
mod landing;
mod running_gear;
pub(super) use impacts::VehicleImpact;
pub(super) use landing::Landing;
mod tracks;
mod turret;
mod vehicle_traction;

const MAX_STEPS_PER_TICK: u32 = 12;

pub(super) struct ArenaPhysics {
    world: PhysicsWorld,
    ground_frame: RigidBodyHandle,
    scenery: SceneryColliders,
    chassis: BTreeMap<u64, Chassis>,
    touching_vehicles: HashMap<(u64, u64), impacts::SupportedLoad>,
    turret_shapes: turret::ShapeCache,
    collision_shapes: running_gear::ShapeCache,
    parameters: BattleParameters,
    remainder: f64,
    scenery_regions: Vec<(Vec3, Vec3)>,
}

pub(super) struct PhysicsFrame {
    states: Vec<StepState>,
    seconds: f32,
    arena_time: f64,
    substeps: u32,
    next: u32,
    rejected_track_impulse: bool,
}

impl PhysicsFrame {
    pub fn next_interval(&self) -> Option<(f64, f64)> {
        if self.next >= self.substeps {
            return None;
        }
        let left = f64::from(self.substeps - self.next);
        let hz = f64::from(PHYSICS_HZ);
        Some((
            (self.arena_time - left / hz).max(0.0),
            (self.arena_time - (left - 1.0) / hz).max(0.0),
        ))
    }
}

struct Chassis {
    body: RigidBodyHandle,
    collider: ColliderHandle,
    turret: Option<turret::Turret>,
    contact_hull: RoundCuboid,
    hull_center: Vector,
    uses_hull_mesh: bool,
    running_gear: running_gear::RunningGear,
    track_half_width: f32,
    track_half_length: f32,
    suspension_travel: f32,
    yaw_inertia_per_kg: f32,
    query_radius: f32,
    supported_by: [Option<ColliderHandle>; tracks::SUPPORT_POINTS],
    airborne_steps: u64,
    drove_on_vehicle: bool,
    environmental_pusher: Option<u32>,
    support_joint: rapier3d::prelude::ImpulseJointHandle,
}

pub(super) struct PhysicsMotion {
    pub client: ParticipantId,
    pub grounded: bool,
    pub recovered: bool,
    pub recovery_after_impacts: bool,
    pub recovery_eligible: Option<bool>,
    pub aiming: bool,
    pub body_contact: bool,
    pub uses_hull_mesh: bool,
    pub turret_contact: bool,
    pub supported_tracks: u8,
    pub running_gear_contacts: u8,
    pub surface_mask: u8,
    pub climbing: bool,
    pub brake_drift: bool,
    pub planted: bool,
    pub scenery_support: bool,
    pub peer_traction: bool,
    pub contact_peers: Vec<ParticipantId>,
    pub vehicle_contacts: u32,
    pub rebound_corrections: u32,
    pub impacts: Vec<VehicleImpact>,
    pub landing: Option<Landing>,
    pub airborne: bool,
    pub scenery_contact: bool,
    pub post_solve_fractures: usize,
    pub light_fragile_fractures: usize,
    pub broken: Vec<Breakage>,
    pub scenery_speed_scale: f32,
    pub scenery_push_impulse_ns: f32,
    pub lateral_speed_mps: Option<f32>,
    pub vertical_speed_mps: Option<f32>,
    pub substeps: u32,
}

struct StepState {
    motion: PhysicsMotion,
    damage: SceneryMotion,
    velocity: Vector,
    angular_velocity: Vector,
    mass_center: Vector,
    descent_mps: f32,
    track_landing_point: Option<Vec3>,
    pose: Pose,
    press: Vec2,
    pivot_press: f32,
    track_contact: Option<contacts::SceneryContact>,
}

fn game_vec(value: Vector) -> Vec3 {
    Vec3::from_array(value.to_array())
}
fn physics_vec(value: Vec3) -> Vector {
    Vector::from_array(value.to_array())
}

fn physics_pose(position: Vec3, direction: Vec3) -> Pose {
    let rotation = Quat::from_euler(EulerRot::YXZ, direction.z, direction.y, direction.x);
    Pose::from_parts(
        physics_vec(position),
        Rotation::from_array(rotation.to_array()),
    )
}

fn game_direction(body: &RigidBody) -> Vec3 {
    let (yaw, pitch, roll) = Quat::from_array(body.rotation().to_array()).to_euler(EulerRot::YXZ);
    Vec3::new(roll, pitch, yaw)
}

impl ArenaPhysics {
    #[cfg(test)]
    pub(super) fn body_supported_by_world(&self, id: ParticipantId) -> bool {
        self.chassis
            .get(&id.0)
            .is_some_and(|chassis| chassis.body_supported_by_world(&self.world))
    }

    pub(super) fn environmental_pusher(&self, id: ParticipantId) -> Option<u32> {
        self.chassis.get(&id.0)?.environmental_pusher
    }

    pub(super) fn new(
        ground: &Terrain,
        scenery: &Scenery,
        bounds: [Vec2; 2],
        parameters: BattleParameters,
    ) -> Result<Self> {
        let mut world = PhysicsWorld {
            gravity: Vector::NEG_Y * parameters.gravity_mps2,
            ..Default::default()
        };
        world.integration_parameters.dt = STEP_SECONDS;
        ground.insert_physics_colliders(&mut world.colliders);
        let scenery = scenery.physics_colliders(parameters.scenery_light_fragile_max_health)?;
        let [min, max] = bounds;
        anyhow::ensure!(
            min.is_finite() && max.is_finite() && min.cmplt(max).all(),
            "Invalid physics arena bounds"
        );
        for (axis, distance) in [
            (Vector::X, min.x),
            (Vector::NEG_X, -max.x),
            (Vector::Z, min.y),
            (Vector::NEG_Z, -max.y),
        ] {
            let normal = rapier3d::prelude::nalgebra::Unit::new_unchecked(axis);
            world
                .colliders
                .insert(ColliderBuilder::halfspace(normal).translation(axis * distance));
        }
        world.detect_collisions(&(), &());
        let ground_frame = world.insert_body(RigidBodyBuilder::fixed());
        Ok(Self {
            ground_frame,
            world,
            scenery,
            chassis: BTreeMap::new(),
            touching_vehicles: HashMap::new(),
            turret_shapes: Default::default(),
            collision_shapes: Default::default(),
            parameters,
            remainder: 0.0,
            scenery_regions: Vec::new(),
        })
    }

    pub(super) fn warm_spawns(
        &mut self,
        scenery: &Scenery,
        players: &HashMap<ParticipantId, Participant>,
    ) {
        self.scenery_regions.clear();
        self.scenery_regions
            .extend(
                players
                    .values()
                    .filter(|player| !player.observer)
                    .map(|player| {
                        let (half, center) = Chassis::bounds(&player.tank);
                        let travel = self.parameters.suspension_travel_metres.min(half.y);
                        let query_radius = Chassis::query_radius(half, center, travel);
                        if let Some(armor) = player
                            .tank
                            .performance
                            .as_ref()
                            .and_then(|profile| profile.armor[0].as_ref())
                        {
                            self.collision_shapes.tracks(&armor.mesh);
                        }
                        if let Some(hull) = player
                            .tank
                            .performance
                            .as_ref()
                            .and_then(|p| p.armor[1].as_ref())
                        {
                            self.collision_shapes.hull(&hull.mesh);
                        }
                        let turret = self.turret_shapes.mounted(&player.tank);
                        let radius = Vec3::splat(turret.map_or(query_radius, |geometry| {
                            query_radius.max(geometry.reach(center + Vector::Y * (travel * 0.5)))
                        }));
                        let pose = physics_pose(player.tank.position, player.vehicle.direction);
                        let origin = game_vec(pose * (center + Vector::Y * (travel * 0.5)));
                        (origin - radius, origin + radius)
                    }),
            );
        self.scenery.update_near(
            &mut self.world,
            scenery,
            self.scenery_regions.iter().copied(),
        );
    }

    #[cfg(test)]
    pub(super) fn advance(
        &mut self,
        seconds: f32,
        arena_time: f64,
        ground: &Terrain,
        scenery: &mut Scenery,
        players: &mut HashMap<ParticipantId, Participant>,
        phase: super::RoundPhase,
    ) -> Vec<PhysicsMotion> {
        let mut frame = self.begin_frame(seconds, arena_time, players);
        while let Some((_, end)) = frame.next_interval() {
            self.advance_step(&mut frame, end, ground, scenery, players, phase);
        }
        self.finish_frame(frame)
    }

    pub(super) fn begin_frame(
        &mut self,
        seconds: f32,
        arena_time: f64,
        players: &HashMap<ParticipantId, Participant>,
    ) -> PhysicsFrame {
        self.sync_participants(players);
        let seconds = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        let dt = 1.0 / f64::from(PHYSICS_HZ);
        self.remainder += f64::from(seconds).clamp(0.0, f64::from(MAX_STEPS_PER_TICK) * dt);
        let substeps = ((self.remainder / dt + 1e-7).floor() as u32).min(MAX_STEPS_PER_TICK);
        self.remainder = (self.remainder - f64::from(substeps) * dt).max(0.0);
        let states = self
            .chassis
            .keys()
            .filter_map(|&id| {
                let client = ParticipantId(id);
                let tank = &players.get(&client)?.tank;
                Some(StepState::new(client, tank, substeps))
            })
            .collect();
        PhysicsFrame {
            states,
            seconds,
            arena_time,
            substeps,
            next: 0,
            rejected_track_impulse: false,
        }
    }

    pub(super) fn advance_step(
        &mut self,
        frame: &mut PhysicsFrame,
        step_time: f64,
        ground: &Terrain,
        scenery: &mut Scenery,
        players: &mut HashMap<ParticipantId, Participant>,
        phase: super::RoundPhase,
    ) {
        let substep = frame.next;
        frame.next += 1;
        let battle_active = phase == super::RoundPhase::Battle;
        self.scenery_regions.clear();
        self.scenery_regions
            .extend(self.chassis.values().filter_map(|chassis| {
                let body = self.world.bodies.get(chassis.body)?;
                let start = game_vec(body.center_of_mass());
                let end = start
                    + game_vec(body.linvel() + self.world.gravity * STEP_SECONDS) * STEP_SECONDS;
                let radius = Vec3::splat(chassis.query_radius);
                Some((start.min(end) - radius, start.max(end) + radius))
            }));
        self.scenery.update_near(
            &mut self.world,
            scenery,
            self.scenery_regions.iter().copied(),
        );
        self.scenery.sync(scenery, &mut self.world.colliders);
        let mut earlier_turret_travel = 0.0;
        let mut peer_traction = vehicle_traction::VehicleTraction::default();
        for state in &mut frame.states {
            let id = state.motion.client;
            let (Some(player), Some(chassis)) = (players.get_mut(&id), self.chassis.get_mut(&id.0))
            else {
                continue;
            };
            if phase != super::RoundPhase::Finished && player.tank.health > 0 {
                state.motion.aiming = turret::advance_aim(
                    &mut self.world,
                    chassis,
                    &mut player.tank,
                    &mut earlier_turret_travel,
                );
            }
            state.press = player.tank.scenery_push_direction()
                * player.tank.scenery_push_load(frame.seconds, false);
            state.pivot_press = player.tank.scenery_push_load(frame.seconds, true);
            if battle_active {
                state.break_approaching_scenery(
                    &mut self.world,
                    &mut self.scenery,
                    chassis,
                    scenery,
                );
            }
            state.descent_mps = self
                .world
                .bodies
                .get(chassis.body)
                .map_or(0.0, |body| (-body.linvel().y).clamp(0.0, MAX_LINEAR_SPEED));
            let supported = tracks::drive(
                &mut self.world,
                &self.scenery,
                chassis,
                ground,
                &mut player.tank,
                &self.parameters,
            );
            if !supported.grounded {
                peer_traction.drive(&self.world, chassis, &mut player.tank);
            }
            state.motion.peer_traction |= peer_traction.configure_hook(&mut self.world, chassis);
            frame.rejected_track_impulse |= supported.rejected_impulse;
            state.motion.grounded = supported.grounded;
            state.track_landing_point = supported.landing_point;
            state.motion.supported_tracks = supported.tracks;
            state.motion.surface_mask |= supported.surface_mask;
            state.motion.running_gear_contacts = state
                .motion
                .running_gear_contacts
                .max(supported.running_gear_contacts);
            state.motion.climbing |= supported.climbing;
            state.motion.uses_hull_mesh = chassis.uses_hull_mesh;
            state.motion.brake_drift |= supported.brake_drift;
            state.motion.planted = supported.planted;
            state.motion.scenery_support = supported.scenery;
            if let Some(body) = self.world.bodies.get_mut(chassis.body) {
                bound_solver_velocity(body);
                state.capture_velocity(body);
            }
        }
        self.world.step_with_events(&peer_traction, &());
        let quarantine = self.world.quarantine();
        if !quarantine.is_empty() {
            tracing::Span::current().record("otel.status_code", "ERROR");
            tracing::error!(
                bodies = quarantine.bodies().len(),
                colliders = quarantine.colliders().len(),
                "Rapier disabled non-finite arena physics objects"
            );
        }
        self.record_vehicle_impacts(&mut frame.states, substep, battle_active);
        collision_response::damp_rebounds(&mut self.world, &self.scenery, &mut frame.states);
        let pending_impacts: HashSet<_> = frame
            .states
            .iter()
            .flat_map(|state| &state.motion.impacts)
            .flat_map(|impact| impact.participants)
            .collect();
        for state in &mut frame.states {
            let id = state.motion.client;
            let Some(chassis) = self.chassis.get_mut(&id.0) else {
                continue;
            };
            let Some(player) = players.get(&id) else {
                continue;
            };
            state.record_landing(
                &self.world,
                chassis,
                &self.parameters,
                battle_active && player.tank.health > 0,
            );
            state.contacts(
                &mut self.world,
                &mut self.scenery,
                chassis,
                scenery,
                (f64::from(self.parameters.scenery_push_force_scale) * f64::from(frame.seconds)
                    / f64::from(STEP_SECONDS))
                .min(f64::from(f32::MAX)) as f32,
                battle_active,
            );
            let pushed =
                battle_active && player.tank.health > 0 && !state.motion.contact_peers.is_empty();
            let direct_pusher = if pushed {
                chassis.powered_pusher(&self.world, players, None)
            } else {
                None
            };
            let being_righted = direct_pusher.is_some()
                && player.tank.parameters.auto_flip_enabled
                && player.tank.is_tipped()
                && chassis
                    .powered_pusher(&self.world, players, Some(player.team))
                    .is_some();
            let Some(player) = players.get_mut(&id) else {
                continue;
            };
            let Some(body) = self.world.bodies.get_mut(chassis.body) else {
                continue;
            };
            if !body.is_dynamic() || !body.is_enabled() {
                continue;
            }
            bound_solver_velocity(body);
            let position = game_vec(body.translation());
            let direction = game_direction(body);
            let grounded = state.motion.grounded;
            let rotation = *body.rotation();
            player.tank.sync_physics(
                position,
                direction,
                body.linvel().dot(rotation * Vector::Z),
                body.angvel().dot(rotation * Vector::Y),
                grounded,
            );
            let stopped =
                body.is_sleeping() || (grounded && body.activation().time_since_can_sleep > 0.0);
            let self_propelled = (grounded || chassis.drove_on_vehicle)
                && player.tank.powered_travel_direction() != 0.0;
            if direct_pusher.is_some()
                || stopped
                || self_propelled
                || !battle_active
                || player.tank.health <= 0
            {
                chassis.environmental_pusher = direct_pusher;
            }
            player.tank.set_body_support(
                player.tank.is_tipped() && chassis.body_supported_by_world(&self.world),
            );
            player.vehicle.position = position;
            player.vehicle.direction = direction;
            let parameters = &player.tank.parameters;
            let on_side = player.tank.is_resting_on_side();
            if !parameters.auto_flip_enabled {
                let active = battle_active && player.tank.health > 0;
                let on_roof = player.tank.gun_locked_by_overturn();
                player.tank.recovery.without_auto_flip(
                    active && on_side,
                    active && on_roof,
                    step_time,
                    parameters.overturn_destruction_time_seconds,
                    chassis.environmental_pusher,
                );
                continue;
            }
            let resting_on_one_track = grounded && state.motion.supported_tracks == 1;
            let recovery_eligible = (battle_active
                && player.tank.health > 0
                && player.tank.is_tipped())
            .then(|| {
                !being_righted
                    && can_settle_overturned(&self.world, chassis, parameters, resting_on_one_track)
            });
            state.motion.recovery_eligible = recovery_eligible;
            let due = player.tank.recovery.placement_due(
                recovery_eligible.unwrap_or(false),
                step_time,
                parameters,
            );
            player.tank.recovery.show_countdown_pose(on_side);
            state.motion.recovery_after_impacts = due && pending_impacts.contains(&id);
            if due && !state.motion.recovery_after_impacts {
                state.motion.recovered |= self.place_upright(id, player, step_time);
            }
        }
    }

    pub(super) fn place_upright(
        &mut self,
        id: ParticipantId,
        player: &mut Participant,
        arena_time: f64,
    ) -> bool {
        let placed = self
            .chassis
            .get(&id.0)
            .is_some_and(|chassis| recover_upright(&mut self.world, chassis, player));
        player.tank.recovery.placement_result(placed, arena_time);
        placed
    }

    pub(super) fn finish_frame(&self, frame: PhysicsFrame) -> Vec<PhysicsMotion> {
        if frame.rejected_track_impulse {
            tracing::Span::current().record("otel.status_code", "ERROR");
            tracing::error!("Skipped non-finite arena track impulse");
        }
        frame
            .states
            .into_iter()
            .map(|mut state| {
                state.motion.broken = state.damage.broken;
                state.motion.light_fragile_fractures = state.damage.light_fragile_fractures;
                state.motion.scenery_speed_scale = state.damage.speed_scale;
                state.motion.vehicle_contacts = state.motion.contact_peers.len() as u32;
                if let Some(body) = self
                    .chassis
                    .get(&state.motion.client.0)
                    .and_then(|chassis| self.world.bodies.get(chassis.body))
                    .filter(|body| body.is_dynamic() && body.is_enabled())
                {
                    state.motion.lateral_speed_mps =
                        Some(body.linvel().dot(*body.rotation() * Vector::X));
                    state.motion.vertical_speed_mps = Some(body.linvel().y);
                }
                state.motion
            })
            .collect()
    }

    fn sync_participants(&mut self, players: &HashMap<ParticipantId, Participant>) {
        self.chassis.retain(|id, chassis| {
            if players
                .get(&ParticipantId(*id))
                .is_some_and(|p| p.has_combat_vehicle())
            {
                return true;
            }
            self.world.remove_body(chassis.body);
            false
        });
        let mut entrants: Vec<_> = players
            .iter()
            .filter(|(id, player)| player.has_combat_vehicle() && !self.chassis.contains_key(&id.0))
            .collect();
        entrants.sort_unstable_by_key(|(id, _)| id.0);
        for (&id, player) in entrants {
            let mut chassis = Chassis::insert(
                &mut self.world,
                &mut self.collision_shapes,
                self.ground_frame,
                id,
                &player.tank,
                player.vehicle.direction,
            );
            if let Some(geometry) = self.turret_shapes.mounted(&player.tank) {
                geometry.attach(&mut self.world, &mut chassis, &player.tank, id);
            }
            self.chassis.insert(id.0, chassis);
        }
    }
}

fn bound_solver_velocity(body: &mut RigidBody) {
    let linear = body.linvel();
    let angular = body.angvel();
    if linear.is_finite() && linear.length_squared() > MAX_LINEAR_SPEED * MAX_LINEAR_SPEED {
        let limit = Vector::splat(MAX_LINEAR_SPEED);
        body.set_linvel(
            linear
                .clamp(-limit, limit)
                .clamp_length_max(MAX_LINEAR_SPEED),
            false,
        );
    }
    if angular.is_finite() && angular.length_squared() > MAX_ANGULAR_SPEED * MAX_ANGULAR_SPEED {
        let limit = Vector::splat(MAX_ANGULAR_SPEED);
        body.set_angvel(
            angular
                .clamp(-limit, limit)
                .clamp_length_max(MAX_ANGULAR_SPEED),
            false,
        );
    }
}

impl Chassis {
    fn colliders(&self) -> impl Iterator<Item = ColliderHandle> {
        std::iter::once(self.collider).chain(self.turret.as_ref().map(|turret| turret.collider))
    }

    fn body_supported_by_world(&self, world: &PhysicsWorld) -> bool {
        self.active_contacts(world).any(|(own, pair)| {
            let first = pair.collider1 == own;
            let other = if first {
                pair.collider2
            } else {
                pair.collider1
            };
            let (Some(body), Some(surface)) =
                (world.colliders.get(own), world.colliders.get(other))
            else {
                return false;
            };
            let skin = body.contact_skin() + surface.contact_skin();
            surface.is_enabled()
                && pair.solver_manifolds().iter().any(|manifold| {
                    let normal = if first {
                        -manifold.data.normal
                    } else {
                        manifold.data.normal
                    };
                    normal.y > 0.0
                        && !manifold.data.solver_contacts.is_empty()
                        && manifold
                            .points
                            .iter()
                            .any(|point| point.data.impulse > 0.0 || point.dist <= skin)
                })
        })
    }

    fn active_contacts<'a>(
        &'a self,
        world: &'a PhysicsWorld,
    ) -> impl Iterator<Item = (ColliderHandle, &'a rapier3d::prelude::ContactPair)> {
        self.colliders().flat_map(move |own| {
            world
                .narrow_phase
                .contact_pairs_with(own)
                .filter(|pair| pair.has_any_active_contact())
                .map(move |pair| (own, pair))
        })
    }

    fn query_radius(half: Vec3, center: Vector, travel: f32) -> f32 {
        (center.length() + half.z * 2.0).max(half.length() + travel * 2.0)
    }

    fn bounds(tank: &Tank) -> (Vec3, Vector) {
        let (half, center) = tank.collision_extents();
        (half, physics_vec(center))
    }

    fn insert(
        world: &mut PhysicsWorld,
        collision_shapes: &mut running_gear::ShapeCache,
        ground_frame: RigidBodyHandle,
        id: ParticipantId,
        tank: &Tank,
        direction: Vec3,
    ) -> Self {
        let (half, center) = Self::bounds(tank);
        let mobility = tank.performance.as_ref().map(|profile| &profile.mobility);
        let travel = tank.parameters.suspension_travel_metres.min(half.y);
        let hull_half = physics_vec(half) - Vector::Y * (travel * 0.5);
        let mut hull_mass = Cuboid::new(hull_half).mass_properties(1.0);
        hull_mass.set_mass(tank.effective_mass_kg(), true);
        let track_width = mobility.map(|profile| profile.track_half_width);
        let track_length = mobility.map(|profile| profile.track_half_length);
        let track_extent = |value: Option<f32>, extent: f32| {
            value
                .filter(|v| v.is_finite() && *v >= MIN_COLLIDER_HALF_EXTENT)
                .unwrap_or(extent)
                .min(extent)
        };
        let track_half_width = track_extent(track_width, half.x);
        let track_half_length = track_extent(track_length, half.z);
        let origin = center + Vector::Y * (travel * 0.5);
        let running_gear = running_gear::RunningGear::mounted(
            tank,
            half,
            center,
            Vec2::new(track_half_width, track_half_length),
            collision_shapes,
        );
        let solid_hull = tank
            .performance
            .as_ref()
            .and_then(|p| p.armor[1].as_ref())
            .and_then(|hull| {
                Some((
                    Pose::from_translation(physics_vec(hull.offset) - origin),
                    collision_shapes.hull(&hull.mesh)?,
                ))
            });
        let uses_hull_mesh = solid_hull.is_some();
        let shape = if let Some(hull) = solid_hull {
            let mut parts = running_gear.collision_parts(origin, travel);
            parts.push(hull);
            SharedShape::compound(parts)
        } else {
            SharedShape::cuboid(hull_half.x, hull_half.y, hull_half.z)
        };
        let shape_bounds = shape.compute_local_aabb();
        let shape_radius = shape_bounds
            .mins
            .abs()
            .max(shape_bounds.maxs.abs())
            .length();
        let (body, collider) = world.insert(
            RigidBodyBuilder::dynamic()
                .pose(physics_pose(tank.position, direction))
                .ccd_enabled(true),
            ColliderBuilder::new(shape)
                .translation(origin)
                .mass_properties(hull_mass)
                .contact_skin(tank.parameters.contact_skin_metres)
                .user_data(u128::from(id.0) + 1),
        );
        let support_joint = tracks::add_support_joint(
            world,
            ground_frame,
            body,
            travel,
            track_half_width,
            track_half_length,
        );
        Self {
            support_joint,
            airborne_steps: 0,
            drove_on_vehicle: false,
            environmental_pusher: None,
            body,
            collider,
            turret: None,
            contact_hull: RoundCuboid {
                inner_shape: Cuboid::new(physics_vec(half)),
                border_radius: tank.parameters.contact_skin_metres,
            },
            hull_center: center,
            uses_hull_mesh,
            running_gear,
            track_half_width,
            track_half_length,
            suspension_travel: travel,
            supported_by: [None; tracks::SUPPORT_POINTS],
            query_radius: Self::query_radius(half, center, travel).max(shape_radius),
            yaw_inertia_per_kg: (half.x * half.x + half.z * half.z) / 3.0,
        }
    }
}

impl StepState {
    fn capture_velocity(&mut self, body: &RigidBody) {
        self.pose = *body.position();
        self.velocity = body.linvel();
        self.angular_velocity = body.angvel();
        self.mass_center = body.center_of_mass();
    }

    fn new(client: ParticipantId, tank: &Tank, substeps: u32) -> Self {
        let damage = SceneryMotion::new(tank.effective_mass_kg());
        Self {
            motion: PhysicsMotion {
                client,
                grounded: false,
                recovered: false,
                recovery_after_impacts: false,
                recovery_eligible: None,
                aiming: false,
                body_contact: false,
                uses_hull_mesh: false,
                turret_contact: false,
                supported_tracks: 0,
                running_gear_contacts: 0,
                surface_mask: 0,
                climbing: false,
                brake_drift: false,
                planted: false,
                scenery_support: false,
                peer_traction: false,
                contact_peers: Vec::new(),
                vehicle_contacts: 0,
                rebound_corrections: 0,
                impacts: Vec::new(),
                landing: None,
                airborne: false,
                scenery_contact: false,
                broken: Vec::new(),
                post_solve_fractures: 0,
                light_fragile_fractures: 0,
                scenery_speed_scale: 1.0,
                scenery_push_impulse_ns: 0.0,
                lateral_speed_mps: None,
                vertical_speed_mps: None,
                substeps,
            },
            damage,
            velocity: Vector::ZERO,
            angular_velocity: Vector::ZERO,
            mass_center: Vector::ZERO,
            descent_mps: 0.0,
            track_landing_point: None,
            pose: Pose::IDENTITY,
            press: Vec2::ZERO,
            pivot_press: 0.0,
            track_contact: None,
        }
    }
}

fn can_settle_overturned(
    world: &PhysicsWorld,
    chassis: &Chassis,
    parameters: &BattleParameters,
    resting_on_one_track: bool,
) -> bool {
    let Some(body) = world.bodies.get(chassis.body) else {
        return false;
    };
    if body.linvel().length() > parameters.recovery_max_linear_speed_mps
        || body.angvel().length() > parameters.recovery_max_angular_speed_rad_per_second
    {
        return false;
    }
    resting_on_one_track || chassis.body_supported_by_world(world)
}

fn recover_upright(world: &mut PhysicsWorld, chassis: &Chassis, player: &mut Participant) -> bool {
    let Some(pose) = upright_pose(
        world,
        chassis,
        player.tank.parameters.tip_terrain_roll_radians,
    ) else {
        return false;
    };
    if let Some(body) = world.bodies.get_mut(chassis.body) {
        body.set_position(pose, true);
        body.set_linvel(Vector::ZERO, true);
        body.set_angvel(Vector::ZERO, true);
        let position = game_vec(body.translation());
        let direction = game_direction(body);
        player
            .tank
            .sync_physics(position, direction, 0.0, 0.0, true);
        player.vehicle.position = position;
        player.vehicle.direction = direction;
        return true;
    }
    false
}

fn upright_pose(world: &PhysicsWorld, chassis: &Chassis, tip_threshold: f32) -> Option<Pose> {
    let body = world.bodies.get(chassis.body)?;
    let center = body.center_of_mass();
    let filter = QueryFilter::default().exclude_rigid_body(chassis.body);
    let geometry_only = |_: ColliderHandle, collider: &rapier3d::prelude::Collider| {
        collider.is_enabled() && collider.parent().is_none()
    };
    let ray = Ray::new(center, Vector::NEG_Y);
    let (_, hit) = world.cast_ray_and_get_normal(
        &ray,
        chassis.query_radius,
        false,
        filter.predicate(&geometry_only),
    )?;
    let normal = game_vec(hit.normal);
    if normal.y < (tip_threshold * 0.5).cos() {
        return None;
    }
    let (x, z) = game_direction(body).z.sin_cos();
    let forward = Vec3::new(x, -(normal.x * x + normal.z * z) / normal.y, z).normalize();
    let rotation = Quat::from_mat3(&glam::Mat3::from_cols(
        normal.cross(forward),
        normal,
        forward,
    ));
    let rotation = Rotation::from_array(rotation.to_array());
    let mut origin = center - rotation * body.local_center_of_mass();
    origin.y -= (origin - ray.point_at(hit.time_of_impact)).dot(hit.normal) / hit.normal.y;
    let pose = Pose::from_parts(origin, rotation);
    let enabled = |_: ColliderHandle, collider: &rapier3d::prelude::Collider| collider.is_enabled();
    let filter = filter.predicate(&enabled);
    let clear = chassis.colliders().all(|handle| {
        world.colliders.get(handle).is_some_and(|collider| {
            collider.position_wrt_parent().is_some_and(|relative| {
                world
                    .intersect_shape(pose * *relative, collider.shape(), filter)
                    .next()
                    .is_none()
            })
        })
    });
    clear.then_some(pose)
}

#[cfg(test)]
mod tests;
