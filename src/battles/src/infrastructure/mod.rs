//! Live arena orchestration and replication through its delivery port.

use super::{
    application::{
        AvatarCommand, BattleEntityIds, BattleLaunch, BattleLaunchRejection, BattleMode,
        ParticipantId, VehicleLoadout,
    },
    domain::{
        drowning::DrownWarning,
        parameters::BattleParameters,
        recovery::OverturnStatus,
        round::{Round, RoundEvent, RoundOutcome, RoundPhase},
        vehicle::Tank,
    },
};
use anyhow::{Context, Result};
use glam::{Vec2, Vec3};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use tracing::error;
use wot_platform::{
    client_formats::pickle::Value,
    mercury::{
        app::{
            client::element::arena::{CreateArenaEntity, LeaveArenaEntity, VehiclePosition},
            dispatch::ScriptDispatch,
            entity::EntityId,
        },
        script::Value as ScriptValue,
    },
};
use wot_resources::ResourceBundle;

use auto_aim::AutoAimLock;
use avatar::AvatarUpdate;
use delivery::ArenaDelivery;
use maps::ArenaMap;
use projectiles::Projectiles;
use wire::{ArenaEntry, ArenaWire, DamageStickers, ShotImpact};

mod auto_aim;
mod avatar;
mod battle_chat;
mod bots;
mod connectors;
mod consumables;
mod controls;
mod delivery;
mod drowning;
mod explosions;
mod falling;
mod hazards;
mod maps;
pub(crate) mod mercury;
mod motion;
mod observer_camera;
mod obstacles;
mod physics;
mod prebattle_markers;
mod preparation;
#[cfg(test)]
mod projectile_tests;
mod projectiles;
mod ramming;
#[cfg(test)]
mod rapier_scenarios;
mod scenery;
mod siege;
#[cfg(test)]
mod skill4ltu_tests;
mod spotting;
mod tactical_pings;
mod terrain;
#[cfg(test)]
mod test_telemetry;
mod vehicle_damage;
mod wire;
mod worker;

pub use bots::{BotControl, BotControlError, BotSession};
pub use connectors::{BotAssignment, BotConnectorChoice, BotConnectors};
pub use delivery::BattleDelivery;
pub use preparation::{BattlePreparation, BattlePrepared};
pub use worker::{BattleOutput, BattleQueueError, BattleStart, BattleWorker};
pub use wot_resources::maps::MapGeometry as BotMap;

pub use crate::domain::parameters::TICK;

struct Entrant {
    season: wot_shared_kernel::ArenaSeason,
    parameters: BattleParameters,
    account_id: i64,
    name: String,
    team: u8,
    tactical_unit: Option<std::num::NonZeroU8>,
    is_host: bool,
    observer: bool,
    bot_behavior: Option<crate::contract::BotBehavior>,
    customization_display_type: u8,
    vehicle: VehicleLoadout,
    avatar_id: u32,
    vehicle_id: u32,
    info_id: u32,
    position: Vec3,
    direction: Vec3,
}

impl Entrant {
    fn avatar_session_id(&self) -> String {
        if self.bot_behavior.is_some() {
            String::new()
        } else {
            self.avatar_id.to_string()
        }
    }

    fn initial_health(&self) -> i16 {
        if self.observer {
            0
        } else {
            self.vehicle.health
        }
    }

    fn tank(&self) -> Tank {
        let mut tank = Tank::new(
            self.parameters,
            self.position,
            self.direction,
            self.vehicle.health,
            self.vehicle.ammunition.clone(),
            self.vehicle.performance.clone(),
        );
        tank.season = self.season;
        tank.health = self.initial_health();
        tank
    }

    fn configured_tank(&self, wire: &ArenaWire) -> Tank {
        let mut tank = self.tank();
        tank.side_factors = if self.parameters.auto_flip_enabled {
            wire.overturn_extras.lift_over
        } else {
            wire.overturn_extras.overturn
        };
        tank.consumables = wire.installed_consumables(&self.vehicle.fittings.consumables);
        tank
    }

    fn bot_loadout(&self) -> crate::application::bots::BotLoadout {
        crate::application::bots::BotLoadout {
            vehicle_type_id: self.vehicle.vehicle_type_id,
            fittings: self.vehicle.fittings.clone(),
            outfit: self.vehicle.outfits.for_season(self.season).to_vec(),
        }
    }

    fn initial_gun_angles(&self) -> u16 {
        self.tank().packed_gun_angles()
    }

    fn sample() -> Self {
        Self {
            season: Default::default(),
            parameters: BattleParameters::default(),
            account_id: 1,
            name: "Arena Player".into(),
            team: 1,
            tactical_unit: None,
            is_host: true,
            observer: false,
            bot_behavior: None,
            customization_display_type: 2,
            vehicle: VehicleLoadout {
                fittings: Default::default(),
                vehicle_type_id: None,
                descriptor: vec![1],
                outfits: Default::default(),
                health: 100,
                crew_size: 3,
                ammunition: vec![(10, 5)],
                performance: None,
            },
            avatar_id: 1,
            vehicle_id: 2,
            info_id: 3,
            position: Vec3::ZERO,
            direction: Vec3::ZERO,
        }
    }
}

struct Battle {
    parameters: BattleParameters,
    map: ArenaMap,
    ground: Arc<terrain::Terrain>,
    obstacles: obstacles::Scenery,
    scenery_shot_rules: Arc<wot_resources::catalog::DestructibleShotRules>,
    physics: physics::ArenaPhysics,
    areas: scenery::SceneryAreas,
    spotting: crate::domain::spotting::Spotting,
    pending_spotting_alerts: HashMap<u32, tracing::Span>,
    ramming_feedback: ramming::RammingFeedback,
    arena_type: i32,
    players: HashMap<ParticipantId, Participant>,
    started_at: Instant,
    last_snapshot_tick: Option<u32>,
    round: Round,
    launch: Option<tracing::Span>,
    pings: tactical_pings::TacticalPings,
    prebattle_markers: Vec<prebattle_markers::TeamMarker>,
    shot_sequence: i32,
    projectiles: Projectiles,
    finish_span: Option<tracing::Span>,
    roster_count: usize,
}

struct Participant {
    crew_size: usize,
    vehicle: CreateArenaEntity,
    visible_vehicles: HashSet<u32>,
    minimap_positions: HashMap<u32, spotting::MinimapContact>,
    last_spotting_pose: Option<(Vec3, Vec3)>,
    last_view_range: Option<u16>,
    avatar_id: u32,
    account_id: i64,
    name: String,
    tactical_unit: Option<std::num::NonZeroU8>,
    chat: crate::chat::domain::ParticipantChat,
    vehicle_type_id: Option<i64>,
    appearance: Option<wot_resources::catalog::VehicleAppearance>,
    roster_row: usize,
    team: u8,
    entry: Option<Arc<ArenaEntry>>,
    connector_seat: bool,
    bot_loadout: Option<crate::application::bots::BotLoadout>,
    entry_pending: bool,
    departed: bool,
    death: Option<vehicle_damage::VehicleDeath>,
    drowning: Option<drowning::Drowning>,
    tracked_by: [Option<(Instant, u32)>; 2],
    entered: bool,
    ready: bool,
    tank: Tank,
    observer: bool,
    spectating: Option<u32>,
    parked_hud: Option<wire::ParkedHud>,
    observer_fpv: bool,
    detached_camera: Option<Vec3>,
    remote_camera: Option<crate::application::RemoteCamera>,
    customization_display_type: u8,
    last_overturn_status: OverturnStatus,
    overturn_parent: Option<tracing::Span>,
    pending_recovery_completion: bool,
    last_engine_gear: u8,
    last_engine_mode: [u8; 2],
    last_wheels: [Vec<u8>; 2],
    last_gun_angles: u16,
    last_fixed_aim: Option<[f32; 2]>,
    last_gun_locked: bool,
    last_gun_marker: Option<(crate::domain::vehicle::GunRay, f32)>,
    last_targeting: [f32; 4],
    targeting_parent: Option<tracing::Span>,
    server_marker: bool,
    auto_aim: Option<AutoAimLock>,
    pending_marker: Option<tracing::Span>,
    pending_drive: Option<tracing::Span>,
    spotting_shot: Option<tracing::Span>,
    spotting_parent: Option<tracing::Span>,
    siege_parent: Option<tracing::Span>,
    held_drive: Option<tracing::Span>,
    pending_aim: Option<tracing::Span>,
    pending_reload: Option<tracing::Span>,
    pending_stun: Option<(Instant, tracing::Span)>,
    consumable_activations: HashMap<u16, tracing::Span>,
    active_fire: Option<vehicle_damage::ActiveFire>,
    regeneration_span: Option<tracing::Span>,
    device_repair_parent: Option<tracing::Span>,
    cancelled_repairs: [bool; 4],
    fire_roots: HashSet<usize>,
    device_hud_repair_parents: [Option<tracing::Span>; 4],
    impact_armor: crate::domain::armor::ImpactArmor,
    impact_death_reason: Option<u8>,
    fall_parent: Option<tracing::Span>,
    damage_stickers: DamageStickers,
}

impl Participant {
    fn feedback_vehicle(&self) -> u32 {
        if self.observer {
            self.spectating.unwrap_or(self.vehicle.entity_id)
        } else {
            self.vehicle.entity_id
        }
    }

    fn has_combat_vehicle(&self) -> bool {
        !self.observer && (self.ready || self.departed)
    }
}

impl Battle {
    #[tracing::instrument(name = "battles.roster_ready", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = battle_id, input.roster.row = row,
        input.ready = true, output.recipients.count = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ))]
    fn publish_roster_ready(
        &self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        row: usize,
    ) {
        let span = tracing::Span::current();
        let mut delivered = 0;
        for (&peer, player) in self.players.iter().filter(|(_, player)| player.entered) {
            match wire.roster_ready(delivery, peer, self.roster_count, row) {
                Ok(()) => delivered += 1,
                Err(error) => {
                    span.record("otel.status_code", "ERROR");
                    error!(%error, entity_id = player.avatar_id, "Arena readiness delivery failed");
                }
            }
        }
        span.record("output.recipients.count", delivered);
    }

    fn ticks(&self, now: Instant) -> u32 {
        bots::battle_tick(self.started_at, now)
    }

    fn check_round_result(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        battle_id: u32,
        now: Instant,
        event: RoundEvent,
    ) {
        let surviving_teams = self
            .players
            .values()
            .filter(|player| !player.observer && player.tank.health > 0)
            .map(|player| player.team);
        let previous = self.round.phase;
        if self.round.finish_if_decided(now, event, surviving_teams) {
            self.publish_period(delivery, battle_id, now, previous);
        }
    }

    #[tracing::instrument(name = "battles.period", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = battle_id,
        input.players.count = self.players.len(), output.phase = match self.round.phase {
            RoundPhase::Loading => "loading",
            RoundPhase::Countdown => "countdown",
            RoundPhase::Battle => "battle",
            RoundPhase::Finished => "finished",
        }, output.battle.winner_team = tracing::field::Empty,
        output.battle.finish_reason = tracing::field::Empty,
        output.delivered.count = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    ))]
    fn publish_period(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        battle_id: u32,
        now: Instant,
        previous: RoundPhase,
    ) {
        let span = tracing::Span::current();
        if let Some(outcome) = self.round.outcome() {
            let (winner, reason) = wire::round_outcome_fields(outcome);
            span.record("output.battle.winner_team", winner);
            span.record("output.battle.finish_reason", reason);
            self.finish_span = Some(span.clone());
        }
        let mut delivered = 0;
        for (&client, player) in &self.players {
            if !player.entered {
                continue;
            }
            let result =
                wire::send_round_period(delivery, client, &self.round, self.ticks(now), now)
                    .and_then(|()| match self.round.phase {
                        _ if player.entry.is_none() || player.departed => Ok(()),
                        RoundPhase::Countdown => self.send_prebattle_markers(
                            delivery,
                            battle_id,
                            client,
                            player.team,
                            false,
                        ),
                        _ if previous == RoundPhase::Countdown => self.send_prebattle_markers(
                            delivery,
                            battle_id,
                            client,
                            player.team,
                            true,
                        ),
                        _ => Ok(()),
                    });
            match result {
                Ok(()) => delivered += 1,
                Err(error) => {
                    span.record("otel.status_code", "ERROR");
                    error!(%error, "Could not send battle period");
                    delivery.disconnect(client);
                }
            }
        }
        if previous == RoundPhase::Countdown && self.round.phase != RoundPhase::Countdown {
            self.prebattle_markers.clear();
            self.pings.clear_prebattle_commitments();
        }
        span.record("output.delivered.count", delivered);
    }
}

/// Prepared wire state that becomes active after the launch is acknowledged.
pub struct PreparedBattle {
    id: u32,
    battle: Battle,
}

impl PreparedBattle {
    /// Allocate native chunk controllers from the gateway's arena entity ID sequence.
    pub fn assign_scenery_entities(&mut self, allocate: impl FnMut() -> u32) {
        self.battle.areas.assign(&self.battle.obstacles, allocate);
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn participant_count(&self) -> usize {
        self.battle.players.len()
    }
}

pub enum AvatarAction {
    Stay,
    Leave,
}

pub enum ParticipantDeparture {
    Entered,
    Loading,
}

pub struct BattleRuntime {
    maps: HashMap<i32, Option<ArenaMap>>,
    resources: ResourceBundle,
    wire: Option<Arc<ArenaWire>>,
    terrain: HashMap<String, Weak<terrain::Terrain>>,
    obstacles: HashMap<i32, Weak<obstacles::Obstacles>>,
    scenery_shot_rules: Arc<wot_resources::catalog::DestructibleShotRules>,
    next_id: u32,
}

impl BattleRuntime {
    fn load(dispatch: Arc<ScriptDispatch>, resources: &ResourceBundle) -> Result<Self> {
        let maps = maps::load(resources).context("Load arena maps")?;
        let wire = if maps.values().any(Option::is_some) {
            Some(Arc::new(
                ArenaWire::bind(dispatch, resources).context("Validate arena layout")?,
            ))
        } else {
            None
        };
        Ok(Self {
            maps,
            scenery_shot_rules: Arc::new(if wire.is_some() {
                resources.destructible_shot_rules()?
            } else {
                Default::default()
            }),
            terrain: HashMap::new(),
            obstacles: HashMap::new(),
            resources: resources.clone(),
            wire,
            next_id: 0,
        })
    }

    #[tracing::instrument(name = "battles.prepare", skip_all, fields(
        ddd.bounded_context.name = "battles", input.arena_type_id = launch.arena_type,
        input.round_length.seconds = launch.duration.as_secs(), input.players.count = launch.participants.len(),
        input.bots.connector_count = launch.participants.iter().filter(|player|
            player.bot_behavior == Some(crate::contract::BotBehavior::Connector)
        ).count(),
        input.battle.spotting_system = launch.parameters.spotting_system.name(),
        input.battle.horsepower_multiplier = launch.parameters.horsepower_multiplier,
        input.battle.hull_rotation_speed_multiplier = launch.parameters.hull_rotation_speed_multiplier,
        input.battle.turret_rotation_speed_multiplier = launch.parameters.turret_rotation_speed_multiplier,
        input.battle.reload_time_multiplier = launch.parameters.reload_time_multiplier,
        input.battle.shell_velocity_multiplier = launch.parameters.shell_velocity_multiplier,
        input.battle.speed_limit_enabled = launch.parameters.speed_limit_enabled,
        input.battle.unlimited_ammo = launch.parameters.unlimited_ammo,
        input.battle.max_hp = launch.parameters.max_hp,
        input.battle.regeneration = launch.parameters.regeneration,
        input.battle.regeneration_delay_seconds = launch.parameters.regeneration_delay_seconds,
        input.battle.weight_multiplier = launch.parameters.weight_multiplier,
        input.battle.global_chat_enabled = launch.parameters.global_chat_enabled,
        input.battle.friendly_fire = launch.parameters.friendly_fire,
        input.battle.auto_flip_enabled = launch.parameters.auto_flip_enabled,
        input.battle.overturn_destruction_time_seconds = launch.parameters.overturn_destruction_time_seconds,
        input.battle.combat_rng = launch.parameters.combat_rng,
        input.battle.shot_radial_standard_deviation = launch.parameters.shot_radial_standard_deviation,
        input.battle.shot_bullseye_radius_fraction = launch.parameters.shot_bullseye_radius_fraction,
        input.battle.shot_bullseye_retention = launch.parameters.shot_bullseye_retention,
        input.battle.injured_gunner_efficiency = launch.parameters.injured_gunner_efficiency,
        input.battle.disable_module_damage = launch.parameters.disable_module_damage,
        input.battle.load_timeout.seconds = launch.parameters.load_timeout_seconds,
        input.battle.countdown.seconds = launch.parameters.countdown_seconds,
        input.battle.results.seconds = launch.parameters.results_seconds,
        input.battle.gravity.mps2 = launch.parameters.gravity_mps2,
        input.battle.fall.minimum_airtime_seconds = launch.parameters.fall_minimum_airtime_seconds,
        input.battle.fall.safe_speed_mps = launch.parameters.fall_safe_speed_mps,
        input.battle.fall.damage_scale = launch.parameters.fall_damage_scale,
        input.battle.fall.module_damage_multiplier = launch.parameters.fall_module_damage_multiplier,
        input.battle.fall.crew_injury_threshold_percent = launch.parameters.fall_crew_injury_threshold_percent,
        input.battle.fall.injured_crew_traverse_multiplier = launch.parameters.fall_injured_crew_traverse_multiplier,
        input.battle.ramming.module_damage_multiplier = launch.parameters.ramming_module_damage_multiplier,
        input.battle.ramming.crew_injury_threshold_percent = launch.parameters.ramming_crew_injury_threshold_percent,
        input.battle.ramming.injured_crew_traverse_multiplier = launch.parameters.ramming_injured_crew_traverse_multiplier,
        input.battle.pressure.interval_steps = launch.parameters.pressure_interval_steps,
        input.battle.pressure.damage_per_kns = launch.parameters.pressure_damage_per_kns,
        input.battle.pressure.minimum_vertical_normal = launch.parameters.pressure_minimum_vertical_normal,
        input.battle.ramming.damage_per_kilojoule = launch.parameters.ramming_damage_per_kilojoule,
        input.battle.ramming.armor_absorption_per_mm = launch.parameters.ramming_armor_absorption_per_mm,
        input.battle.brake_drift_grip_scale = launch.parameters.brake_drift_grip_scale,
        input.battle.track_step_height_scale = launch.parameters.track_step_height_scale,
        input.battle.scenery.light_fragile_max_health = launch.parameters.scenery_light_fragile_max_health,
        input.battle.fallback_track_height_metres = launch.parameters.fallback_track_height_metres,
        input.battle.suspension.frequency.hz = launch.parameters.suspension_frequency_hz,
        input.battle.suspension.damping_ratio = launch.parameters.suspension_damping_ratio,
        input.outfits.count = tracing::field::Empty,
        input.dog_tag.background_id = tracing::field::Empty, input.dog_tag.engraving_id = tracing::field::Empty,
        output.battle.id = tracing::field::Empty, output.players.count = tracing::field::Empty,
        output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ), err)]
    fn prepare(
        &mut self,
        launch: BattleLaunch,
        entity_ids: Vec<BattleEntityIds>,
    ) -> Result<BattlePreparation> {
        let span = tracing::Span::current();
        let arena_type = launch.arena_type;
        if let Err(reason) = launch.validate(entity_ids.len()) {
            span.record("output.outcome", reason.outcome());
            return Ok(BattlePreparation::Rejected(reason));
        }
        let (Some(Some(map)), Some(wire)) = (self.maps.get(&arena_type), &self.wire) else {
            let reason = BattleLaunchRejection::ArenaUnavailable;
            span.record("output.outcome", reason.outcome());
            return Ok(BattlePreparation::Rejected(reason));
        };
        let [background, engraving] = wire.starting_dog_tag;
        span.record("input.dog_tag.background_id", background);
        span.record("input.dog_tag.engraving_id", engraving);
        // A messenger sender equal to arenaUniqueID denotes a map-authored waypoint.
        let battle_id = (self.next_id..u32::MAX)
            .map(|previous| previous + 1)
            .find(|id| entity_ids.iter().all(|entities| entities.vehicle != *id))
            .context("Battle IDs exhausted")?;
        self.next_id = battle_id;
        span.record("output.battle.id", battle_id);
        self.terrain.retain(|_, ground| ground.strong_count() > 0);
        self.obstacles
            .retain(|_, obstacles| obstacles.strong_count() > 0);
        let ground = match self.terrain.get(&map.geometry).and_then(Weak::upgrade) {
            Some(ground) => ground,
            None => {
                let ground = Arc::new(terrain::Terrain::load(&self.resources, &map.geometry)?);
                self.terrain
                    .insert(map.geometry.clone(), Arc::downgrade(&ground));
                ground
            }
        };
        let obstacles = match self.obstacles.get(&arena_type).and_then(Weak::upgrade) {
            Some(obstacles) => obstacles,
            None => {
                let obstacles = Arc::new(obstacles::Obstacles::load(
                    &self.resources,
                    &map.geometry,
                    arena_type,
                )?);
                self.obstacles
                    .insert(arena_type, Arc::downgrade(&obstacles));
                obstacles
            }
        };
        span.record(
            "input.outfits.count",
            launch
                .participants
                .iter()
                .filter(|participant| {
                    !participant
                        .vehicle
                        .outfits
                        .for_season(map.season)
                        .is_empty()
                })
                .count(),
        );
        let mut entrants = Vec::with_capacity(launch.participants.len());
        let mut counts = [0usize; 2];
        for (mut player, ids) in launch.participants.into_iter().zip(entity_ids) {
            if launch.parameters.max_hp && !player.observer {
                player.vehicle.health = i16::MAX;
            }
            let (side, [from, to]) = if player.team == 1 {
                (0, map.spawns)
            } else {
                let [first, second] = map.spawns;
                (1, [second, first])
            };
            let forward = (to - from).normalize_or_zero();
            let across = Vec2::new(forward.y, -forward.x);
            let position =
                (from + across * (counts[side] as f32 * 5.0)).clamp(map.bounds[0], map.bounds[1]);
            let (position, direction) = ground
                .vehicle_pose(position, forward.x.atan2(forward.y))
                .context("Arena spawn has no terrain height")?;
            anyhow::ensure!(
                position.is_finite() && direction.is_finite(),
                "Arena spawn pose must be finite"
            );
            counts[side] += 1;
            entrants.push((
                player.id,
                Entrant {
                    season: map.season,
                    parameters: launch.parameters,
                    account_id: player.account_id,
                    name: player.name,
                    team: player.team,
                    tactical_unit: player.tactical_unit,
                    is_host: player.is_host,
                    observer: player.observer,
                    bot_behavior: player.bot_behavior,
                    customization_display_type: player.customization_display_type,
                    vehicle: player.vehicle,
                    avatar_id: ids.avatar,
                    vehicle_id: ids.vehicle,
                    info_id: ids.info,
                    position,
                    direction,
                },
            ));
        }
        let roster = entrants
            .iter()
            .map(|(_, entrant)| entrant)
            .collect::<Vec<_>>();
        let players = entrants
            .iter()
            .enumerate()
            .map(|(roster_row, (client, player))| {
                let tank = player.configured_tank(wire);
                let last_targeting = tank.targeting_modifiers();
                Ok((
                    *client,
                    Participant {
                        crew_size: player.vehicle.crew_size,
                        vehicle: wire.vehicle(player)?,
                        visible_vehicles: HashSet::new(),
                        minimap_positions: HashMap::new(),
                        last_spotting_pose: None,
                        last_view_range: None,
                        avatar_id: player.avatar_id,
                        account_id: player.account_id,
                        tactical_unit: player.tactical_unit,
                        chat: Default::default(),
                        name: player.name.clone(),
                        vehicle_type_id: player.vehicle.vehicle_type_id,
                        appearance: wot_resources::catalog::VehicleAppearance::from_descriptor(
                            &player.vehicle.descriptor,
                        ),
                        roster_row,
                        team: player.team,
                        entry: player
                            .bot_behavior
                            .is_none()
                            .then(|| {
                                wire.entry(battle_id, arena_type, launch.mode, player, &roster)
                                    .map(Arc::new)
                            })
                            .transpose()?,
                        connector_seat: player.bot_behavior
                            == Some(crate::contract::BotBehavior::Connector),
                        bot_loadout: player.bot_behavior.map(|_| player.bot_loadout()),
                        entry_pending: false,
                        departed: false,
                        death: None,
                        drowning: None,
                        tracked_by: [None; 2],
                        entered: false,
                        ready: player.bot_behavior.is_some(),
                        tank,
                        last_targeting,
                        targeting_parent: None,
                        observer: player.observer,
                        spectating: None,
                        parked_hud: None,
                        observer_fpv: false,
                        detached_camera: None,
                        remote_camera: None,
                        customization_display_type: player.customization_display_type,
                        last_overturn_status: OverturnStatus::Safe,
                        overturn_parent: None,
                        pending_recovery_completion: false,
                        last_engine_gear: 0,
                        last_engine_mode: [0; 2],
                        last_wheels: Default::default(),
                        last_gun_angles: player.initial_gun_angles(),
                        last_fixed_aim: None,
                        last_gun_locked: false,
                        last_gun_marker: None,
                        server_marker: false,
                        auto_aim: None,
                        pending_marker: None,
                        pending_drive: None,
                        spotting_shot: None,
                        spotting_parent: None,
                        siege_parent: None,
                        held_drive: None,
                        pending_aim: None,
                        pending_reload: None,
                        pending_stun: None,
                        consumable_activations: HashMap::new(),
                        active_fire: None,
                        regeneration_span: None,
                        device_repair_parent: None,
                        cancelled_repairs: [false; 4],
                        fire_roots: HashSet::new(),
                        device_hud_repair_parents: Default::default(),
                        impact_armor: crate::domain::armor::ImpactArmor::prepare(
                            player.vehicle.performance.as_ref(),
                        ),
                        impact_death_reason: None,
                        fall_parent: None,
                        damage_stickers: DamageStickers::default(),
                    },
                ))
            })
            .collect::<Result<HashMap<_, _>>>()?;
        let obstacles = obstacles::Scenery::new(obstacles);
        let mut physics =
            physics::ArenaPhysics::new(&ground, &obstacles, map.bounds, launch.parameters)
                .inspect_err(|error| {
                    span.record("output.outcome", "physics_unavailable");
                    span.record("otel.status_code", "ERROR");
                    error!(%error, arena_type, "Could not prepare arena hull physics");
                })?;
        physics.warm_spawns(&obstacles, &players);
        let mut pings = tactical_pings::TacticalPings::default();
        let prebattle_markers = prebattle_markers::TeamMarker::load(
            &self.resources,
            &map.geometry,
            arena_type,
            &mut pings,
        )
        .inspect_err(|error| {
            span.record("output.outcome", "prebattle_markers_unavailable");
            span.record("otel.status_code", "ERROR");
            error!(%error, arena_type, "Could not prepare countdown waypoints");
        })?;
        span.record("output.players.count", players.len());
        span.record("output.outcome", "prepared");
        let now = Instant::now();
        Ok(BattlePreparation::Ready(Box::new(PreparedBattle {
            id: battle_id,
            battle: Battle {
                scenery_shot_rules: self.scenery_shot_rules.clone(),
                parameters: launch.parameters,
                map: map.clone(),
                ground,
                obstacles,
                physics,
                areas: scenery::SceneryAreas::default(),
                spotting: Default::default(),
                pending_spotting_alerts: HashMap::new(),
                ramming_feedback: Default::default(),
                arena_type,
                players,
                started_at: now,
                last_snapshot_tick: None,
                round: Round::new(now, launch.duration, &launch.parameters),
                launch: Some(tracing::Span::current()),
                pings,
                prebattle_markers,
                shot_sequence: 0,
                projectiles: Default::default(),
                finish_span: None,
                roster_count: roster.len(),
            },
        })))
    }
}

struct BattleSimulation {
    active: BTreeMap<u32, Battle>,
    engagements: HashMap<ParticipantId, u32>,
    wire: Option<Arc<ArenaWire>>,
}

impl BattleSimulation {
    #[tracing::instrument(name = "battles.activate", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = prepared.id,
        input.players.count = prepared.participant_count(), output.outcome = tracing::field::Empty,
    ))]
    fn start(&mut self, prepared: PreparedBattle) {
        let PreparedBattle { id, mut battle } = prepared;
        let now = Instant::now();
        battle.started_at = now;
        battle.round.deadline = now + battle.round.load_timeout;
        for (&client, player) in &battle.players {
            if player.entry.is_some() {
                self.engagements.insert(client, id);
            }
        }
        self.active.insert(id, battle);
        tracing::Span::current().record("output.outcome", "activated");
    }

    fn queue_entry(
        &mut self,
        delivery: &mut delivery::QueuedDelivery,
        jobs: &worker::EntryJobs,
        runtime: &tokio::runtime::Handle,
        client: ParticipantId,
    ) {
        let Some(&battle_id) = self.engagements.get(&client) else {
            return;
        };
        let (Some(battle), Some(wire)) = (self.active.get_mut(&battle_id), &self.wire) else {
            return;
        };
        let player_count = battle.players.len();
        let Some(player) = battle
            .players
            .get_mut(&client)
            .filter(|player| !player.entered && !player.entry_pending)
        else {
            return;
        };
        let Some(entry) = player.entry.clone() else {
            return;
        };
        let span = tracing::info_span!(
            parent: battle.launch.as_ref().unwrap_or(&tracing::Span::none()),
            "battles.enter",
            "ddd.bounded_context.name" = "battles",
            "input.battle.id" = battle_id,
            "input.arena_type_id" = battle.arena_type,
            "input.team" = player.team,
            "input.customization.display_type" = player.customization_display_type,
            "input.participant.id" = client.0,
            "input.entity_id" = player.avatar_id,
            "output.players.count" = player_count,
            "output.avatar_control" = tracing::field::Empty,
            "output.scenery.snapshot_chunks.count" = tracing::field::Empty,
            "output.fire.snapshot_count" = tracing::field::Empty,
            "output.outcome" = tracing::field::Empty,
            "otel.status_code" = tracing::field::Empty,
        );
        let dispatch = wire.dispatch.clone();
        let geometry = battle.map.geometry.clone();
        let address = delivery.address;
        span.in_scope(|| {
            player.entry_pending = jobs.submit(runtime, (client, battle_id), move || {
                let span = tracing::info_span!(
                    "battles.encode_entry",
                    "ddd.bounded_context.name" = "battles",
                    "input.battle.id" = battle_id,
                    "input.participant.id" = client.0,
                    "output.outcome" = tracing::field::Empty,
                    "otel.status_code" = tracing::field::Empty,
                );
                span.in_scope(|| {
                    let result = entry.encode(&dispatch, geometry, address);
                    match &result {
                        Ok(_) => {
                            span.record("output.outcome", "encoded");
                        }
                        Err(error) => {
                            span.record("output.outcome", "encoding_failed");
                            span.record("otel.status_code", "ERROR");
                            error!(%error, "Could not encode arena entry");
                        }
                    }
                    result
                })
            });
            if !player.entry_pending {
                span.record("output.outcome", "entry_queue_full");
                span.record("otel.status_code", "ERROR");
                error!(participant = client.0, "Arena bootstrap queue full");
                delivery.disconnect(client);
            }
        });
    }

    fn complete_entry(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        battle_id: u32,
        bootstrap: Result<wire::EntryBootstrap>,
    ) -> Result<()> {
        let span = tracing::Span::current();
        let Some(battle) = self
            .active
            .get_mut(&battle_id)
            .filter(|_| self.engagements.get(&client) == Some(&battle_id))
        else {
            span.record("output.outcome", "stale");
            return Ok(());
        };
        let Some(player) = battle
            .players
            .get(&client)
            .filter(|player| player.entry_pending && !player.entered)
        else {
            span.record("output.outcome", "stale");
            return Ok(());
        };
        if Instant::now() >= battle.started_at + battle.round.load_timeout {
            span.record("output.outcome", "loading_expired");
            delivery.disconnect(client);
            return Ok(());
        }
        let bootstrap = match bootstrap {
            Ok(bootstrap) => bootstrap,
            Err(error) => {
                span.record("output.outcome", "encoding_failed");
                span.record("otel.status_code", "ERROR");
                delivery.disconnect(client);
                return Err(error);
            }
        };
        let mut fire_roots = HashSet::new();
        let mut fires = 0;
        let result = (|| -> Result<_> {
            delivery.bootstrap(
                client,
                bootstrap,
                player.vehicle.clone(),
                battle.ticks(Instant::now()),
            )?;
            player.initialize_chat(delivery, client)?;
            span.record("output.avatar_control", "server");
            if let Some(wire) = &self.wire {
                if player.tank.siege_state() != 0 {
                    let now = Instant::now();
                    let time = now
                        .saturating_duration_since(battle.started_at)
                        .as_secs_f32();
                    if let Some(status) = player.tank.siege_status(now, time) {
                        wire.siege_status(delivery, client, true, status)?;
                        wire.siege_state(delivery, client, player.vehicle.entity_id, status.0)?;
                    }
                }
                let tipped =
                    player.tank.is_resting_on_side() || player.tank.gun_locked_by_overturn();
                if !player.observer && tipped {
                    wire.publish_targeting_info(delivery, client, &player.tank, true)?;
                }
                if !player.observer
                    && (tipped || player.tank.reload_timers().iter().any(Option::is_some))
                {
                    let now = Instant::now();
                    wire.publish_own_state(
                        delivery,
                        client,
                        player,
                        true,
                        now,
                        now.saturating_duration_since(battle.started_at)
                            .as_secs_f32(),
                    )?;
                }
                if !player.observer && player.tank.gun_lock_active() {
                    wire.publish_gun_lock(delivery, client, true)?;
                }
                if let Some(angles) = player.tank.fixed_aim().filter(|_| !player.observer) {
                    wire.publish_fixed_aim(
                        delivery,
                        client,
                        (player.vehicle.entity_id, true),
                        Some(angles),
                    )?;
                }
                if player.tank.recovery.status != OverturnStatus::Safe && !player.observer {
                    wire.publish_overturn(
                        delivery,
                        client,
                        (player.vehicle.entity_id, true),
                        player.tank.recovery.status,
                        battle.started_at.elapsed().as_secs_f64(),
                        "synchronized",
                    )?;
                }
                if let Some(warning) = player.drown_warning() {
                    wire.publish_drowning(
                        delivery,
                        client,
                        Some(warning),
                        battle.started_at.elapsed().as_secs_f64(),
                        true,
                    )?;
                }
                let scenery_chunks = battle.areas.snapshot(delivery, wire, client)?;
                span.record("output.scenery.snapshot_chunks.count", scenery_chunks);
                for (&other_peer, other) in battle.players.iter().filter(|(id, _)| **id == client) {
                    if other.tank.health != other.tank.max_health {
                        wire.vehicle_properties(
                            delivery,
                            client,
                            other.vehicle.entity_id,
                            [("health", ScriptValue::Int16(other.visible_health()))],
                        )?;
                        if let Some(reason) = other
                            .impact_death_reason
                            .or_else(|| other.death.map(|death| death.reason))
                        {
                            if other.visible_health() > 0 {
                                wire.vehicle_properties(
                                    delivery,
                                    client,
                                    other.vehicle.entity_id,
                                    [("isCrewActive", ScriptValue::UInt8(0))],
                                )?;
                            }
                            wire.publish_vehicle_hud_health(
                                delivery,
                                client,
                                other.vehicle.entity_id,
                                other.visible_health(),
                                Some(reason as i8),
                                true,
                            )?;
                        }
                    }
                    if other.death.is_some() {
                        wire.publish_destroyed_vehicle_hud(
                            delivery, client, other, [false; 4], true,
                        )?;
                    }
                    if let Some(fire) = &other.active_fire {
                        let own = other_peer == client;
                        wire.publish_fire_start(
                            delivery,
                            client,
                            other.roster_row,
                            own,
                            fire,
                            (!own).then_some(other.vehicle.entity_id),
                        )?;
                        fires += 1;
                        if !own {
                            fire_roots.insert(other.roster_row);
                        }
                    }
                    if !other.damage_stickers.is_empty() {
                        wire.publish_damage_stickers(
                            delivery,
                            client,
                            other.vehicle.entity_id,
                            &other.damage_stickers,
                        )?;
                    }
                }
                for other in battle.players.values() {
                    if other.ready && other.entry.is_some() {
                        wire.roster_ready(delivery, client, battle.roster_count, other.roster_row)?;
                    }
                    if let Some(death) = other.death {
                        wire.roster_death(
                            delivery,
                            client,
                            battle.roster_count,
                            other.roster_row,
                            death,
                        )?;
                    }
                }
            }
            let now = Instant::now();
            wire::send_round_period(delivery, client, &battle.round, battle.ticks(now), now)?;
            if battle.round.phase == RoundPhase::Countdown {
                battle.send_prebattle_markers(delivery, battle_id, client, player.team, false)?;
            }
            delivery.enable_arena_cell(client, player.vehicle.entity_id)?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                if let Some(player) = battle.players.get_mut(&client) {
                    player.entry_pending = false;
                    player.entered = true;
                    player.last_view_range = None;
                    player.last_overturn_status = player.tank.recovery.status;
                    player.last_gun_locked = !player.observer && player.tank.gun_lock_active();
                    player.last_fixed_aim = player.tank.fixed_aim().filter(|_| !player.observer);
                    player.visible_vehicles.insert(player.vehicle.entity_id);
                    player.fire_roots = fire_roots;
                    span.record("output.fire.snapshot_count", fires);
                }
                if battle
                    .players
                    .values()
                    .all(|player| player.entered || player.entry.is_none() || player.departed)
                {
                    battle.launch = None;
                }
                span.record("output.outcome", "entered");
                Ok(())
            }
            Err(error) => {
                span.record("output.outcome", "delivery_failed");
                span.record("otel.status_code", "ERROR");
                delivery.disconnect(client);
                Err(error)
            }
        }
    }

    fn avatar_command_with_delivery(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        participant: ParticipantId,
        entity_id: u32,
        command: AvatarCommand,
    ) -> AvatarAction {
        let span = tracing::Span::current();
        let Some(&battle_id) = self.engagements.get(&participant) else {
            span.record("output.outcome", "arena_unavailable");
            return AvatarAction::Stay;
        };
        let Some(battle) = self.active.get_mut(&battle_id) else {
            span.record("output.outcome", "arena_unavailable");
            return AvatarAction::Stay;
        };
        let Some(player) = battle
            .players
            .get_mut(&participant)
            .filter(|player| player.entered && player.avatar_id == entity_id)
        else {
            span.record("output.outcome", "entity_unavailable");
            return AvatarAction::Stay;
        };
        match command {
            AvatarCommand::Ready => {
                let was_ready = player.ready;
                player.ready = true;
                let row = player.roster_row;
                let observer = player.observer;
                let team = player.team;
                let spectating = player.spectating;
                if !was_ready && let Some(wire) = &self.wire {
                    battle.publish_roster_ready(delivery, wire, battle_id, row);
                    if observer
                        && !battle.players.values().any(|target| {
                            spectating == Some(target.vehicle.entity_id) && target.team == team
                        })
                    {
                        battle.focus_living_ally(delivery, wire, participant, "observer_ready");
                    }
                }
                span.record(
                    "output.outcome",
                    if was_ready { "already_ready" } else { "ready" },
                );
                if battle
                    .players
                    .values()
                    .all(|participant| participant.ready || participant.departed)
                {
                    let now = Instant::now();
                    let previous = battle.round.phase;
                    if battle.round.advance(now, true) {
                        battle.publish_period(delivery, battle_id, now, previous);
                    }
                }
                AvatarAction::Stay
            }
            AvatarCommand::Messenger(message) => {
                if let Err(error) = battle.messenger(delivery, battle_id, participant, message) {
                    span.record("output.outcome", "delivery_failed");
                    span.record("otel.status_code", "ERROR");
                    error!(%error, "Battle messenger request failed");
                } else {
                    span.record("output.outcome", "dispatched");
                }
                AvatarAction::Stay
            }
            AvatarCommand::Leave => {
                player.leave_unit_chat(delivery, participant);
                span.record("output.outcome", "left_arena");
                AvatarAction::Leave
            }
        }
    }

    fn tick_with_delivery(&mut self, delivery: &mut impl ArenaDelivery, now: Instant) -> Vec<u32> {
        let mut ending = Vec::new();
        for (&battle_id, battle) in &mut self.active {
            battle.ramming_feedback.deliver_due(delivery, now);
            if battle.round.ended(now) {
                battle.end_projectile_flight(now);
                ending.push(battle_id);
                continue;
            }
            let tick = battle.ticks(now);
            let snapshot_due = battle.last_snapshot_tick != Some(tick);
            let mut movement = None;
            if let Some(wire) = &self.wire {
                if snapshot_due && battle.round.phase == RoundPhase::Battle {
                    movement = Some(battle.advance_vehicles(delivery, wire, battle_id, now));
                }
                battle.expire_stuns(delivery, wire, now);
                if battle.round.phase == RoundPhase::Battle && now < battle.round.deadline {
                    battle.advance_consumables(delivery, wire, now);
                    battle.advance_damage(delivery, wire, battle_id, now);
                    if battle.round.phase == RoundPhase::Battle {
                        battle.advance_regeneration(delivery, wire, now);
                    }
                }
            }
            let previous = battle.round.phase;
            if battle.round.advance(now, false) {
                battle.publish_period(delivery, battle_id, now, previous);
            }
            if battle.round.phase == RoundPhase::Finished
                && let Some(wire) = &self.wire
            {
                battle.end_round_damage(delivery, wire, battle_id, now);
            }
            if !snapshot_due {
                continue;
            }
            battle.last_snapshot_tick = Some(tick);
            let movement = movement.unwrap_or_else(|| {
                if matches!(
                    battle.round.phase,
                    RoundPhase::Battle | RoundPhase::Finished
                ) && let Some(wire) = &self.wire
                {
                    return battle.advance_vehicles(delivery, wire, battle_id, now);
                }
                Vec::new()
            });
            if let Some(wire) = &self.wire {
                battle.advance_spotting(delivery, wire, battle_id, now, &movement);
            }
            battle.publish_bot_observations(delivery, self.wire.as_deref(), now, &movement);
            let movement: Vec<_> = movement
                .into_iter()
                .map(|(entity_id, command)| {
                    tracing::info_span!(parent: &command, "battles.replication",
                        "ddd.bounded_context.name" = "battles", "input.entity_id" = entity_id,
                        "input.replication.kind" = "position", "input.arena.tick" = i64::from(tick),
                        "output.recipients.count" = tracing::field::Empty,
                        "output.delivered.count" = tracing::field::Empty,
                        "otel.status_code" = tracing::field::Empty)
                })
                .collect();
            let mut recipients = Vec::new();
            let mut vehicles = Vec::new();
            for (&id, player) in &battle.players {
                vehicles.push(VehiclePosition {
                    reference: 0,
                    entity_id: player.vehicle.entity_id,
                    position: player.vehicle.position,
                    direction: player.vehicle.direction,
                });
                if player.entered && player.entry.is_some() {
                    recipients.push((id, player.visible_vehicles.clone(), player.detached_camera));
                } else if player.entry.is_some()
                    && !player.departed
                    && now >= battle.started_at + battle.round.load_timeout
                {
                    delivery.disconnect(id);
                }
            }
            if !recipients.is_empty() {
                delivery.publish_positions(delivery::BattlePositions {
                    battle_id,
                    tick: tick as u8,
                    recipients,
                    vehicles,
                    spans: movement,
                });
            }
        }
        ending
    }

    #[tracing::instrument(name = "battles.remove_participant", skip_all, fields(ddd.bounded_context.name = "battles", input.participant.id = client.0, output.battle.id = tracing::field::Empty, output.players.count = tracing::field::Empty, output.roster.ready = tracing::field::Empty, output.camera_resets.count = tracing::field::Empty, otel.status_code = tracing::field::Empty))]
    fn remove_participant_with_delivery(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
    ) -> Option<ParticipantDeparture> {
        let id = self.engagements.remove(&client)?;
        delivery.observer_huds().remove(client);
        let battle = self.active.get_mut(&id)?;
        let player = battle.players.get_mut(&client)?;
        let entered = player.entered;
        tracing::Span::current().record("output.roster.ready", player.ready);
        let team = player.team;
        let observer = player.observer;
        let vehicle = player.vehicle.entity_id;
        player.remote_camera = None;
        player.detached_camera = None;
        player.observer_fpv = false;
        battle.ramming_feedback.clear(client);
        battle.pings.leave(client);
        player.departed = true;
        player.chat = Default::default();
        player.entered = false;
        player.entry_pending = false;
        drop(player.clear_auto_aim("participant_departed"));
        player.tank.stop_control();
        player.pending_drive = None;
        player.held_drive = None;
        player.pending_aim = None;
        player.pending_marker = None;
        player.targeting_parent = None;
        player.pending_reload = None;
        player.consumable_activations.clear();
        player.server_marker = false;
        player.visible_vehicles.clear();
        player.minimap_positions.clear();
        player.fire_roots.clear();
        player.parked_hud = None;
        if !observer {
            let parked = wire::ParkedHud::capture(player);
            for viewer in battle
                .players
                .values_mut()
                .filter(|viewer| viewer.entered && viewer.spectating == Some(vehicle))
            {
                viewer.parked_hud = Some(parked.clone());
            }
        }
        let span = tracing::Span::current();
        if !observer && let Some(wire) = &self.wire {
            battle.end_driver_camera(delivery, wire, vehicle);
        }
        let connected = battle
            .players
            .values()
            .filter(|p| p.entry.is_some() && !p.departed)
            .count();
        span.record("output.battle.id", id);
        span.record("output.players.count", connected);
        let now = Instant::now();
        if let Some(wire) = &self.wire
            && !observer
            && battle.round.phase != RoundPhase::Finished
            && !battle
                .players
                .values()
                .any(|p| p.team == team && !p.observer && p.entry.is_some() && !p.departed)
        {
            battle.abandon_team(delivery, wire, id, team, now);
        }
        if connected == 0 {
            let outcome = battle.round.outcome_on_last_departure();
            battle.finish_bots(delivery, self.wire.as_deref(), now, outcome);
            self.active.remove(&id);
        } else if battle
            .players
            .values()
            .all(|p| p.entered || p.entry.is_none() || p.departed)
        {
            battle.launch = None;
        }
        Some(if entered {
            ParticipantDeparture::Entered
        } else {
            ParticipantDeparture::Loading
        })
    }

    fn remove_battle_participant(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        id: u32,
        client: ParticipantId,
    ) -> Option<ParticipantDeparture> {
        let battle = self.active.get_mut(&id)?;
        let removed = battle.players.remove(&client)?;
        delivery.observer_huds().remove(client);
        let span = tracing::Span::current();
        span.record("output.battle.id", id);
        span.record("output.players.count", battle.players.len());
        if battle
            .players
            .values()
            .all(|player| player.entry.is_none() || player.departed)
        {
            let outcome = battle.round.outcome_on_last_departure();
            battle.finish_bots(delivery, self.wire.as_deref(), Instant::now(), outcome);
            self.active.remove(&id);
        } else {
            if let Some(wire) = &self.wire {
                battle.refocus_followers(
                    delivery,
                    wire,
                    removed.vehicle.entity_id,
                    "target_removed",
                );
            }
            for (&peer, player) in &mut battle.players {
                if player.entered
                    && player.visible_vehicles.remove(&removed.vehicle.entity_id)
                    && let Err(error) = delivery.send_arena_element(
                        peer,
                        LeaveArenaEntity {
                            entity_id: removed.vehicle.entity_id,
                        },
                    )
                {
                    span.record("otel.status_code", "ERROR");
                    error!(%error, "Could not remove departed battle vehicle");
                }
            }
            if battle
                .players
                .values()
                .all(|p| p.entered || p.entry.is_none() || p.departed)
            {
                battle.launch = None;
            }
            let now = Instant::now();
            battle.check_round_result(delivery, id, now, RoundEvent::ParticipantDeparted);
        }
        Some(if removed.entered {
            ParticipantDeparture::Entered
        } else {
            ParticipantDeparture::Loading
        })
    }
}
