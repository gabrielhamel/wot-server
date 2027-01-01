use super::{
    avatar::{BattleEvent, SHOT_ATTACK_REASON, ShotResult},
    explosions::{DirectBlastHit, Explosion},
    vehicle_damage::ActiveFire,
    *,
};
use crate::application::feedback::{DamageFeedback, DamageSource};
use crate::domain::score;
use crate::domain::{
    armor::{ArmorHit, ArmorMaterial, ArmorOutcome, ImpactSegment},
    devices::{Criticals, DeviceDamage, DeviceEvent},
    tracer::{self, TracerView},
    vehicle::Shot,
};
use wot_platform::mercury::script::Value as WireValue;
use wot_shared_kernel::ShellKind;

const GUN_INSTALLATION_INDEX: u8 = 0;
const VEHICLE_KILLED: u32 = 1;
const VEHICLE_WAS_DEAD_BEFORE_ATTACK: u32 = 1 << 1;
const RICOCHET: u32 = 1 << 3;
const ARMOR_PIERCED_WITH_DAMAGE: u32 = 1 << 4;
const ARMOR_BLOCKED: u32 = 1 << 5;
const SCREEN_PIERCED: u32 = 1 << 6;
const SCREEN_BLOCKED: u32 = 1 << 7;
const DEVICE_PIERCED_BY_PROJECTILE: u32 = 1 << 8;
const DEVICE_NOT_PIERCED_BY_PROJECTILE: u32 = 1 << 9;
const FIRE_STARTED: u32 = 1 << 2;
const TRACK_DAMAGED_BY_PROJECTILE: u32 = 1 << 11;
const GUN_DAMAGED_BY_PROJECTILE: u32 = 1 << 12;
const DEVICE_PIERCED_BY_EXPLOSION: u32 = 1 << 15;
const DEVICE_DAMAGED_BY_EXPLOSION: u32 = 1 << 16;
const TRACK_DAMAGED_BY_EXPLOSION: u32 = 1 << 17;
const GUN_DAMAGED_BY_EXPLOSION: u32 = 1 << 18;
const DEVICE_DAMAGED_BY_PROJECTILE: u32 = 1 << 10;
const ARMOR_PIERCED_BY_EXPLOSION: u32 = 1 << 13;
const DIRECT_PROJECTILE: u32 = 1 << 20;
const RICOCHET_PROJECTILE: u32 = 1 << 23;
mod artillery_tracers;
mod flight;
pub(super) use flight::Projectiles;
use wot_shared_kernel::MAX_OBSTACLES_PIERCED;
const MAX_SCENE_SCREENS: u8 = 8;

struct Impact {
    distance: f32,
    shot: Shot,
    contact: Contact,
    pierced_screens: Vec<ArmorMaterial>,
}

enum Contact {
    Scene(Option<obstacles::ObstacleHit>),
    VehicleObstacle(VehicleObstacle),
    Vehicle {
        participant: ParticipantId,
        id: u32,
        hit: Box<ArmorHit>,
    },
}

#[derive(Clone, Copy)]
struct VehicleObstacle {
    entity: u32,
    segment: ImpactSegment,
    max_health: i16,
    wreck: bool,
    armor: Option<WreckArmor>,
}

#[derive(Clone, Copy)]
struct WreckArmor {
    outcome: ArmorOutcome,
    screen: Option<ImpactSegment>,
    flags: u32,
}

impl WreckArmor {
    fn from_hit(hit: &ArmorHit) -> Self {
        let flags = match hit.outcome {
            ArmorOutcome::Penetrated => ARMOR_PIERCED_WITH_DAMAGE,
            ArmorOutcome::ScreenPenetrated => SCREEN_PIERCED,
            ArmorOutcome::ScreenBlocked => 0,
            _ => ARMOR_BLOCKED,
        };
        Self {
            outcome: hit.outcome,
            screen: hit
                .first_pierced_screen
                .filter(|&screen| screen != hit.segment),
            flags: flags | material_contact_flags(hit),
        }
    }
}

struct VehicleHit {
    victim: ParticipantId,
    entity_id: u32,
    protected_flags: Option<u32>,
    material_and_device_flags: u32,
    previous_health: i16,
    health: i16,
    direction: f32,
    effect: ShotImpact,
    sticker_added: bool,
    outcome: ArmorOutcome,
    criticals: u8,
    injured_crew: Vec<u32>,
    critical_flags: u32,
    device_events: [Option<DeviceEvent>; 4],
    track_hits: u8,
    fire_started: bool,
    detonated: bool,
}

pub(super) fn hit_direction_criticals(critical: &Criticals, wire: &ArenaWire) -> u32 {
    use wot_shared_kernel::Device;
    let mut flags = 0;
    for hit in &critical.device_hits {
        let index = match hit.device {
            Device::Engine => 0,
            Device::AmmoRack => 1,
            Device::Fuel => 2,
            Device::Radio => 3,
            Device::TrackLeft | Device::TrackRight => 4,
            Device::Gun => 5,
            Device::Turret => 6,
            Device::Optics => 7,
            Device::Wheel => 9,
            Device::Crew(_) => continue,
        };
        match hit.damage {
            DeviceDamage::Critical => flags |= 1 << index,
            DeviceDamage::Destroyed => flags |= 1 << (index + 12),
            DeviceDamage::Hit if matches!(hit.device, Device::TrackLeft | Device::TrackRight) => {
                flags |= 1 << index
            }
            DeviceDamage::Hit => {}
        }
    }
    for id in &critical.injured_crew {
        if let Some(extra) = wire.crew_extras.get(id) {
            flags |= extra.injury_flag;
        }
    }
    flags
}

fn blocks_damage(kind: ShellKind, damage: i16, criticals: u8, outcome: ArmorOutcome) -> bool {
    matches!(
        kind,
        ShellKind::ArmorPiercing | ShellKind::HollowCharge { .. }
    ) && damage == 0
        && criticals == 0
        && matches!(
            outcome,
            ArmorOutcome::Blocked | ArmorOutcome::Ricochet | ArmorOutcome::ScreenBlocked
        )
}

fn material_contact_flags(hit: &ArmorHit) -> u32 {
    let mut flags = 0;
    if hit.first_pierced_screen.is_some() {
        flags |= SCREEN_PIERCED;
    }
    if hit.device_pierced {
        flags |= DEVICE_PIERCED_BY_PROJECTILE;
    }
    if hit.device_blocked {
        flags |= DEVICE_NOT_PIERCED_BY_PROJECTILE;
    } else if hit.outcome == ArmorOutcome::ScreenBlocked {
        flags |= SCREEN_BLOCKED;
    }
    flags
}

pub(super) fn device_damage_flags(critical: &Criticals) -> u32 {
    use wot_shared_kernel::Device;
    let mut flags = 0;
    for hit in &critical.device_hits {
        flags |= if hit.explosion {
            DEVICE_PIERCED_BY_EXPLOSION | DEVICE_DAMAGED_BY_EXPLOSION
        } else {
            DEVICE_PIERCED_BY_PROJECTILE | DEVICE_DAMAGED_BY_PROJECTILE
        };
        flags |= match (hit.device, hit.explosion) {
            (Device::TrackLeft | Device::TrackRight, false) => TRACK_DAMAGED_BY_PROJECTILE,
            (Device::TrackLeft | Device::TrackRight, true) => TRACK_DAMAGED_BY_EXPLOSION,
            (Device::Gun, false) => GUN_DAMAGED_BY_PROJECTILE,
            (Device::Gun, true) => GUN_DAMAGED_BY_EXPLOSION,
            _ => 0,
        };
    }
    flags
}

impl VehicleHit {
    fn shooter_result(&self, attack_flag: u32) -> ShotResult {
        let damage = self.previous_health - self.health;
        let mut flags = match self.outcome {
            ArmorOutcome::Penetrated => ARMOR_PIERCED_WITH_DAMAGE,
            ArmorOutcome::Blocked => ARMOR_BLOCKED,
            ArmorOutcome::Spall | ArmorOutcome::DirectBlast if damage == 0 => ARMOR_BLOCKED,
            ArmorOutcome::Ricochet if self.track_hits == 0 => RICOCHET | ARMOR_BLOCKED,
            ArmorOutcome::Ricochet => RICOCHET,
            ArmorOutcome::ScreenPenetrated => SCREEN_PIERCED,
            ArmorOutcome::ScreenBlocked => 0,
            ArmorOutcome::Spall | ArmorOutcome::DirectBlast => {
                ARMOR_BLOCKED | ARMOR_PIERCED_BY_EXPLOSION
            }
        };
        if self.health == 0 {
            flags |= VEHICLE_KILLED;
        }
        if self.fire_started {
            flags |= FIRE_STARTED;
        }
        ShotResult {
            vehicleID: self.entity_id,
            hitFlags: self.material_and_device_flags
                | attack_flag
                | self.protected_flags.unwrap_or(flags),
            gunInstallationIndex: GUN_INSTALLATION_INDEX,
        }
    }
}

impl VehicleObstacle {
    fn shooter_result(self, attack_flag: u32) -> ShotResult {
        ShotResult {
            vehicleID: self.entity,
            hitFlags: attack_flag
                | if self.wreck {
                    VEHICLE_WAS_DEAD_BEFORE_ATTACK | self.armor.map_or(0, |armor| armor.flags)
                } else {
                    0
                },
            gunInstallationIndex: GUN_INSTALLATION_INDEX,
        }
    }
}

impl Battle {
    #[tracing::instrument(name = "battles.shot", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = battle_id,
        input.participant.id = client.0, input.entity_id = tracing::field::Empty,
        input.battle.unlimited_ammo = self.parameters.unlimited_ammo,
        input.battle.combat_rng = self.parameters.combat_rng,
        input.battle.friendly_fire = self.parameters.friendly_fire,
        input.vehicle.roof_ground_contact = tracing::field::Empty,
        input.ammunition.shell = tracing::field::Empty, input.shell.damage = tracing::field::Empty,
        input.shell.kind = tracing::field::Empty, input.shell.caliber_mm = tracing::field::Empty,
        input.shell.max_distance_metres = tracing::field::Empty,
        input.shell.velocity_mps = tracing::field::Empty,
        input.shell.gravity_mps2 = tracing::field::Empty,
        input.gun.dispersion_radians = tracing::field::Empty,
        output.shot.deviation_radians = tracing::field::Empty,
        output.tracer.recipients = tracing::field::Empty,
        output.artillery_marker.recipients = tracing::field::Empty,
        output.projectile.flight_seconds = tracing::field::Empty,
        output.projectile.termination = tracing::field::Empty,
        output.damage_stickers.count = tracing::field::Empty,
        output.scene_impact.distance_metres = tracing::field::Empty,
        output.obstacle.material_kind = tracing::field::Empty,
        output.obstacle.impact_material_kind = tracing::field::Empty,
        output.obstacle.fragment_destroyed = tracing::field::Empty,
        output.obstacle.penetration_loss_mm = tracing::field::Empty,
        output.shot.id = tracing::field::Empty,
        output.obstacles_pierced.count = tracing::field::Empty,
        output.projectile.ricocheted = tracing::field::Empty,
        output.projectile.ricochet_range_metres = tracing::field::Empty,
        output.projectile.screens_pierced = tracing::field::Empty,
        output.devices.damaged = tracing::field::Empty,
        output.devices.destroyed = tracing::field::Empty,
        output.tracks.hit_count = tracing::field::Empty,
        output.tracks.left = tracing::field::Empty,
        output.tracks.right = tracing::field::Empty,
        output.engine.state = tracing::field::Empty,
        output.fuel.state = tracing::field::Empty,
        output.crew.injured = tracing::field::Empty,
        output.fire.started = tracing::field::Empty,
        output.fire.origin = tracing::field::Empty,
        output.fire.ended = tracing::field::Empty,
        output.fire.recipients = tracing::field::Empty,
        output.ammo_rack.detonated = tracing::field::Empty,
        output.shot.direct_hit_flags = tracing::field::Empty,
        output.target.entity_id = tracing::field::Empty, output.damage = tracing::field::Empty,
        output.hit_direction.radians = tracing::field::Empty,
        output.hit_direction.blocked = tracing::field::Empty,
        output.hit_direction.critical_flags = tracing::field::Empty,
        output.hit_direction.damage = tracing::field::Empty,
        output.damage_log.shell_type = tracing::field::Empty,
        output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty
    ), err)]
    pub(super) fn fire(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        client: ParticipantId,
        now: Instant,
    ) -> Result<&'static str> {
        let span = tracing::Span::current();
        if self.projectiles.is_full() {
            span.record("output.outcome", "projectile_queue_full");
            return Ok("projectile_queue_full");
        }
        let Some(shooter) = self.players.get_mut(&client) else {
            return Ok("vehicle_unavailable");
        };
        let time = now.saturating_duration_since(self.started_at).as_secs_f32();
        shooter.advance_ammunition(delivery, wire, client, now, time);
        span.record("input.entity_id", shooter.vehicle.entity_id);
        let shell = shooter.tank.shell_settings()[0];
        span.record("input.ammunition.shell", shell);
        span.record(
            "input.vehicle.roof_ground_contact",
            shooter.tank.gun_locked_by_overturn(),
        );
        if self.ground.submerged(shooter.tank.barrel_tip()) {
            span.record("output.outcome", "barrel_under_water");
            return Ok("barrel_under_water");
        }
        let shot = match shooter.tank.fire(now) {
            Ok(shot) => shot,
            Err(reason) => {
                span.record("output.outcome", reason);
                if matches!(
                    reason,
                    "shell_damage_unavailable"
                        | "shell_range_unavailable"
                        | "shell_ballistics_unavailable"
                ) {
                    span.record("otel.status_code", "ERROR");
                    error!(shell, reason, "Loaded shell has an invalid shot definition");
                }
                return Ok(reason);
            }
        };
        shooter.score.fire(shell, self.parameters.unlimited_ammo);
        span.record("input.shell.damage", shot.damage);
        span.record("input.shell.kind", shot.effects.kind);
        span.record("input.shell.caliber_mm", shot.effects.caliber_mm);
        span.record("input.shell.max_distance_metres", shot.max_distance);
        span.record("input.shell.velocity_mps", shot.ballistics.speed);
        span.record("input.shell.gravity_mps2", shot.ballistics.gravity);
        if (shooter.server_marker || shooter.auto_aim.is_some())
            && shooter.tank.dispersion_is_settling()
        {
            shooter.pending_marker = Some(span.clone());
        }
        shooter.pending_reload = shooter
            .tank
            .reload_timers()
            .iter()
            .any(Option::is_some)
            .then(|| span.clone());
        shooter.spotting_shot = shooter
            .tank
            .performance
            .as_ref()
            .and_then(|profile| profile.spotting)
            .map(|_| span.clone());
        let entity_id = shooter.vehicle.entity_id;
        let artillery = shooter
            .tank
            .performance
            .as_ref()
            .is_some_and(|p| p.artillery);
        let team = shooter.team;
        self.shot_sequence = self.shot_sequence.wrapping_add(1);
        let shot_id = self.shot_sequence;
        span.record("output.shot.id", shot_id);
        span.record("output.outcome", "launched");
        let mut tracer_peers = Vec::new();
        for (&peer, participant) in &self.players {
            if !participant.entered {
                continue;
            }
            let result = (|| -> Result<()> {
                if self.shows_launch_to(participant, &shot, entity_id, team, artillery) {
                    wire.show_tracer(delivery, peer, entity_id, shot_id, &shot)?;
                    tracer_peers.push(peer);
                }
                if participant.visible_vehicles.contains(&entity_id) {
                    delivery.arena_vehicle_method(
                        peer,
                        entity_id,
                        "showShooting",
                        vec![
                            WireValue::UInt8(1),
                            WireValue::Int8(0),
                            WireValue::UInt8(shot.effects.kind),
                        ],
                    )?;
                }
                if peer == client {
                    wire.publish_own_state(delivery, peer, participant, true, now, time)?;
                }
                Ok(())
            })();
            if let Err(error) = result {
                span.record("otel.status_code", "ERROR");
                error!(%error, "Shot delivery failed");
                delivery.disconnect(peer);
            }
        }
        span.record("output.tracer.recipients", tracer_peers.len());
        self.launch_projectile(
            shot,
            artillery,
            flight::ShotContext {
                launched_at: now,
                shot_id,
                shooter: client,
                attacker: entity_id,
                team,
                obstacles_pierced: 0,
                screens_pierced: 0,
                tracer_peers,
                span,
            },
        );
        Ok("launched")
    }

    fn resolve_impact(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        now: Instant,
        impact: Impact,
        projectile: &mut flight::Projectile,
    ) -> (bool, bool) {
        let Impact {
            ref shot, distance, ..
        } = impact;
        let flight::ShotContext {
            shot_id,
            shooter,
            attacker,
            team,
            ..
        } = projectile.context;
        let span = projectile.context.span.clone();
        let mut collision_changed = false;
        let mut vehicle_hit = None;
        let mut destructibles = Vec::new();
        let mut continuation = None;
        let mut obstacles_pierced = projectile.context.obstacles_pierced;
        let mut screens_pierced = projectile.context.screens_pierced;
        let outcome = match impact.contact {
            Contact::VehicleObstacle(hit) => {
                span.record("output.target.entity_id", hit.entity);
                span.record("output.damage", 0);
                if hit.wreck {
                    "wreck_impact"
                } else {
                    if let Some(shooter) = self.players.get_mut(&shooter) {
                        shooter.score.friendly_contact();
                    }
                    "friendly_fire_disabled"
                }
            }
            Contact::Scene(Some(hit)) => {
                if let Some(fragment) = hit.fragment {
                    let amount = shot.ballistics.obstacle_damage_hp(shot.damage);
                    let yaw = shot.direction.x.atan2(shot.direction.z);
                    let broken =
                        self.obstacles
                            .damage_by_shell(fragment, amount, hit.material, yaw);
                    let penetration = shot.penetration_at(distance);
                    let loss = shot
                        .ballistics
                        .obstacle_penetration_loss
                        .unwrap_or_else(|| {
                            self.scenery_shot_rules
                                .loss_mm(Some(hit.impact_material), penetration)
                        });
                    if fragment.health as f32 <= self.scenery_shot_rules.max_health
                        && self.obstacles.remaining_health(fragment) == 0
                        && shot.ballistics.penetrates_obstacles()
                        && penetration > loss
                        && obstacles_pierced < MAX_OBSTACLES_PIERCED
                        && let Some(mut onward) =
                            shot.continue_from(distance, shot.direction, &self.parameters)
                    {
                        onward.penetration_loss += loss;
                        span.record("output.obstacle.penetration_loss_mm", loss);
                        continuation = Some((onward, None));
                        obstacles_pierced += 1;
                        span.record("output.obstacles_pierced.count", obstacles_pierced);
                    }
                    span.record("output.obstacle.fragment_destroyed", !broken.is_empty());
                    if !broken.is_empty() {
                        collision_changed = true;
                        destructibles = self.publish_breakages(delivery, wire, &broken);
                    }
                }
                if continuation.is_some() {
                    "obstacle_penetrated"
                } else {
                    "obstacle_impact"
                }
            }
            Contact::Scene(None) => "ground_impact",
            Contact::Vehicle {
                participant,
                id,
                ref hit,
            } => {
                if let Some(victim) = self
                    .players
                    .get_mut(&participant)
                    .filter(|p| p.tank.health > 0)
                {
                    let protected = !victim.allows_shell_damage(attacker, team, &self.parameters);
                    if !protected && let Some(onward) = shot.ricochet_from(**hit, &self.parameters)
                    {
                        continuation = Some((onward, None));
                        span.record("output.projectile.ricocheted", true);
                        span.record(
                            "output.projectile.ricochet_range_metres",
                            onward.max_distance,
                        );
                    } else if !protected
                        && screens_pierced < MAX_SCENE_SCREENS
                        && let Some(onward) = shot.through_screen(**hit, &self.parameters)
                    {
                        continuation = Some((onward, Some(participant)));
                        screens_pierced += 1;
                        span.record("output.projectile.screens_pierced", screens_pierced);
                    }
                    let support = victim.support(now);
                    let critical = if protected {
                        Default::default()
                    } else {
                        victim.apply_projectile_criticals(
                            &hit.devices,
                            hit.outcome != ArmorOutcome::Penetrated,
                            attacker,
                            now,
                            &span,
                        )
                    };
                    span.record("output.devices.damaged", critical.damaged);
                    span.record("output.devices.destroyed", critical.destroyed);
                    span.record("output.tracks.hit_count", critical.track_hits);
                    let device_events = [
                        critical.tracks[0],
                        critical.tracks[1],
                        critical.engine.and_then(DeviceDamage::change),
                        critical.fuel.and_then(DeviceDamage::change),
                    ];
                    for (field, event) in [
                        "output.tracks.left",
                        "output.tracks.right",
                        "output.engine.state",
                        "output.fuel.state",
                    ]
                    .into_iter()
                    .zip(device_events)
                    {
                        if let Some(event) = event {
                            span.record(field, event.name());
                        }
                    }
                    span.record("output.crew.injured", critical.crew);
                    span.record("output.ammo_rack.detonated", critical.detonated);
                    let damage = if protected {
                        0
                    } else if critical.detonated {
                        u16::MAX
                    } else {
                        hit.damage
                    };
                    let (previous, health) = victim.apply_damage(damage, now, &span);
                    let fire_stopped = health == 0 && victim.active_fire.is_some();
                    let ignition = critical.fire_started.filter(|_| health > 0);
                    if let Some(origin) = ignition {
                        victim.active_fire = Some(ActiveFire {
                            attacker,
                            origin,
                            started_at: now
                                .saturating_duration_since(self.started_at)
                                .as_secs_f64(),
                            span: span.clone(),
                        });
                        span.record("output.fire.origin", origin.name());
                    }
                    span.record("output.fire.started", ignition.is_some());
                    span.record("output.fire.ended", fire_stopped);
                    let damage = previous - health;
                    let critical_flags = hit_direction_criticals(&critical, wire);
                    let effect = ShotImpact::new(
                        attacker,
                        damage,
                        victim.tank.max_health,
                        hit.segment,
                        hit.outcome,
                        shot.effects,
                        shot.ballistics.speed,
                    )
                    .with_contact_feedback(
                        critical.track_impact,
                        hit.first_pierced_screen
                            .filter(|&screen| screen != hit.segment),
                        hit.outcome == ArmorOutcome::Ricochet && continuation.is_some(),
                    )
                    .with_device_effect(critical_flags);
                    let sticker_added = !protected && victim.damage_stickers.add(effect);
                    if sticker_added {
                        span.record("output.damage_stickers.count", victim.damage_stickers.len());
                    }
                    let direction = shot.direction.x.atan2(shot.direction.z);
                    span.record("output.target.entity_id", id);
                    span.record("output.damage", damage);
                    if let Some(shell_type) = shot.effects.damage_log_type {
                        span.record("output.damage_log.shell_type", shell_type);
                    }
                    vehicle_hit = Some(VehicleHit {
                        victim: participant,
                        entity_id: id,
                        protected_flags: protected.then_some(match hit.outcome {
                            ArmorOutcome::ScreenBlocked => 0,
                            ArmorOutcome::ScreenPenetrated => SCREEN_PIERCED,
                            _ => ARMOR_BLOCKED,
                        }),
                        material_and_device_flags: material_contact_flags(hit)
                            | if !protected && hit.internal_detonation {
                                ARMOR_PIERCED_BY_EXPLOSION
                            } else {
                                0
                            }
                            | if !protected && hit.explosion_reached_device {
                                DEVICE_PIERCED_BY_EXPLOSION
                            } else {
                                0
                            }
                            | device_damage_flags(&critical),
                        previous_health: previous,
                        health,
                        direction,
                        effect,
                        sticker_added,
                        outcome: hit.outcome,
                        criticals: critical.damaged,
                        injured_crew: critical.injured_crew,
                        critical_flags,
                        device_events,
                        track_hits: critical.track_hits,
                        fire_started: ignition.is_some(),
                        detonated: critical.detonated,
                    });
                    let blocked = !protected
                        && blocks_damage(
                            shot.ballistics.kind,
                            damage,
                            critical.damaged,
                            hit.outcome,
                        );
                    self.score_hit(
                        attacker,
                        participant,
                        score::Hit {
                            contact: score::Contact::Direct {
                                pierced: !protected && hit.outcome == ArmorOutcome::Penetrated,
                                nominal_damage: shot.damage,
                                blocked,
                                ricochet: hit.outcome == ArmorOutcome::Ricochet,
                            },
                            hp: damage as u16,
                            crits: critical_flags,
                            ignited: ignition.is_some(),
                            stun_seconds: 0.0,
                        },
                        support,
                    );
                    if protected {
                        "friendly_fire_disabled"
                    } else {
                        hit.outcome.name()
                    }
                } else {
                    "target_unavailable"
                }
            }
        };
        span.record("output.outcome", outcome);
        let attack_flag = if shot.ricocheted {
            RICOCHET_PROJECTILE
        } else {
            DIRECT_PROJECTILE
        };
        let direct_result = match (&vehicle_hit, &impact.contact) {
            (Some(hit), _) if hit.victim != shooter => Some(hit.shooter_result(attack_flag)),
            (_, Contact::VehicleObstacle(hit)) if hit.entity != attacker => {
                Some(hit.shooter_result(attack_flag))
            }
            _ => None,
        }
        .filter(|result| {
            self.players.get(&shooter).is_some_and(|viewer| {
                viewer.entered && viewer.visible_vehicles.contains(&result.vehicleID)
            })
        });
        let has_direct_result = direct_result.is_some();
        let mut shot_results: Vec<_> = direct_result.into_iter().collect();
        let exploded = continuation.is_none() && shot.ballistics.explosive.is_some();
        let explosion = exploded.then(|| {
            let (splash, direct_hit) = match impact.contact {
                Contact::Scene(_) => (true, None),
                Contact::VehicleObstacle(hit) => (
                    true,
                    (!hit.wreck).then_some(DirectBlastHit {
                        entity: hit.entity,
                        damage: 0,
                    }),
                ),
                Contact::Vehicle { id, .. }
                    if vehicle_hit
                        .as_ref()
                        .is_some_and(|hit| hit.protected_flags.is_some()) =>
                {
                    (
                        true,
                        Some(DirectBlastHit {
                            entity: id,
                            damage: 0,
                        }),
                    )
                }
                Contact::Vehicle { id, ref hit, .. } => (
                    hit.outcome != ArmorOutcome::Penetrated,
                    matches!(
                        hit.outcome,
                        ArmorOutcome::Blocked
                            | ArmorOutcome::Spall
                            | ArmorOutcome::DirectBlast
                            | ArmorOutcome::Penetrated
                    )
                    .then_some(DirectBlastHit {
                        entity: id,
                        damage: hit.damage,
                    }),
                ),
            };
            let blast = Explosion {
                at: now,
                shot,
                distance,
                shooter,
                attacker,
                team,
                direct_hit,
            };
            let outcome = self.resolve_explosion(&blast, splash, &mut shot_results);
            collision_changed |= !outcome.breakages.is_empty();
            destructibles.extend(
                outcome
                    .breakages
                    .iter()
                    .filter_map(|part| part.explosion_reference()),
            );
            (blast, outcome)
        });
        if let Some(result) = shot_results.first().filter(|_| has_direct_result) {
            span.record("output.shot.direct_hit_flags", result.hitFlags);
        }
        let artillery_impact = projectile.artillery_tracer.is_some() && continuation.is_none();
        let mut marker_recipients = 0_u32;
        for (&peer, participant) in self.players.iter().filter(|(_, player)| player.entered) {
            let result = (|| -> Result<()> {
                if !matches!(impact.contact, Contact::Scene(_))
                    && projectile.context.tracer_peers.contains(&peer)
                    && continuation.is_none_or(|(onward, _)| onward.ricocheted != shot.ricocheted)
                {
                    delivery.send_avatar(
                        peer,
                        AvatarUpdate::StopTracer {
                            id: shot_id,
                            endpoint: shot.origin + shot.direction * distance,
                        },
                    )?;
                }
                if peer == shooter && !shot_results.is_empty() {
                    delivery.send_avatar(
                        peer,
                        AvatarUpdate::ShotResults(std::mem::take(&mut shot_results)),
                    )?;
                }
                let enemy_artillery = artillery_impact && self.viewpoint(participant).team != team;
                if let Contact::Scene(obstacle) = impact.contact
                    && continuation.is_none()
                    && (projectile.context.tracer_peers.contains(&peer)
                        || (projectile.artillery_tracer.is_none()
                            && (!shot.ricocheted
                                || self.viewpoint(participant).vehicle.entity_id != attacker)))
                {
                    wire.show_scene_impact(
                        delivery,
                        peer,
                        shot_id,
                        shot,
                        distance,
                        (obstacle.map(|hit| hit.impact_material), &destructibles),
                    )?;
                }
                if enemy_artillery {
                    delivery.send_avatar(
                        peer,
                        AvatarUpdate::EnemyArtilleryImpact(shot.origin + shot.direction * distance),
                    )?;
                    marker_recipients += 1;
                }
                if matches!(impact.contact, Contact::Scene(_)) {
                    return Ok(());
                }
                let Some(VehicleHit {
                    victim,
                    entity_id: id,
                    protected_flags,
                    previous_health: previous,
                    health,
                    direction,
                    effect,
                    sticker_added,
                    outcome,
                    criticals,
                    ref injured_crew,
                    critical_flags,
                    device_events,
                    detonated,
                    ..
                }) = vehicle_hit
                else {
                    if let Contact::VehicleObstacle(hit) = impact.contact
                        && participant.visible_vehicles.contains(&hit.entity)
                    {
                        let effect = ShotImpact::new(
                            attacker,
                            0,
                            hit.max_health,
                            hit.segment,
                            hit.armor
                                .map_or(ArmorOutcome::Blocked, |armor| armor.outcome),
                            shot.effects,
                            shot.ballistics.speed,
                        )
                        .with_contact_feedback(
                            None,
                            hit.armor.and_then(|armor| armor.screen),
                            false,
                        );
                        let effect = if hit.wreck { effect.on_wreck() } else { effect };

                        wire.show_shot_impact(delivery, peer, hit.entity, effect)?;
                    }
                    return Ok(());
                };
                let damage = previous - health;
                let visible = participant.visible_vehicles.contains(&id);
                let source = participant.feedback_vehicle();
                let received = source == id;
                let feedback = received || (source == attacker && visible);
                if visible {
                    wire.show_shot_impact(delivery, peer, id, effect)?;
                }
                if let Some(target) = self.players.get(&victim) {
                    if visible && device_events[..2].contains(&Some(DeviceEvent::Broken)) {
                        wire.publish_broken_tracks(delivery, peer, id, &target.tank)?;
                    }
                    if peer == victim && device_events.iter().any(Option::is_some) {
                        let time = now.saturating_duration_since(self.started_at).as_secs_f32();
                        wire.publish_device_damage(
                            delivery,
                            peer,
                            &target.tank,
                            device_events,
                            wire::DamageInfoSource::Shot(attacker),
                            (now, time),
                        )?;
                    }
                }
                if peer == victim && !injured_crew.is_empty() {
                    wire.publish_crew_damage(
                        delivery,
                        peer,
                        injured_crew.iter().copied(),
                        wire::DamageInfoSource::Shot(attacker),
                    )?;
                }
                if visible
                    && sticker_added
                    && let Some(target) = self.players.get(&victim)
                {
                    wire.publish_damage_stickers(delivery, peer, id, &target.damage_stickers)?;
                }
                let blocked = blocks_damage(shot.ballistics.kind, damage, criticals, outcome);
                if received && (damage != 0 || criticals != 0 || blocked) {
                    let indicator_damage = if blocked { shot.damage } else { damage as u16 };
                    delivery.send_avatar(
                        peer,
                        AvatarUpdate::HitDirection {
                            yaw: direction,
                            attacker,
                            damage: indicator_damage,
                            criticals: critical_flags,
                            blocked,
                            explosive: matches!(
                                shot.ballistics.kind,
                                ShellKind::HighExplosive { .. }
                            ),
                            victim: id,
                        },
                    )?;
                    span.record("output.hit_direction.radians", direction);
                    span.record("output.hit_direction.blocked", blocked);
                    span.record("output.hit_direction.critical_flags", critical_flags);
                    span.record("output.hit_direction.damage", indicator_damage);
                }
                if visible && detonated {
                    wire.show_ammo_bay_detonation(delivery, peer, id)?;
                }
                if visible && damage > 0 && health > 0 {
                    wire.publish_vehicle_health(
                        delivery,
                        peer,
                        id,
                        (previous, health),
                        attacker,
                        0,
                    )?;
                }
                if feedback && criticals > 0 {
                    delivery.send_avatar(
                        peer,
                        AvatarUpdate::BattleEvents(vec![BattleEvent::critical_hit(
                            if received { attacker } else { id },
                            criticals,
                            received,
                            DamageSource::Shot(shot.effects),
                        )]),
                    )?;
                }
                if received && blocked && protected_flags.is_none() {
                    delivery.send_avatar(
                        peer,
                        AvatarUpdate::BattleEvents(vec![BattleEvent::blocked_shot(
                            attacker,
                            shot.damage,
                            shot.effects,
                        )]),
                    )?;
                }
                if damage > 0 && feedback {
                    delivery.send_damage_feedback(
                        peer,
                        DamageFeedback {
                            count: 1,
                            other_vehicle: if received { attacker } else { id },
                            amount: damage as u16,
                            received,
                            source: DamageSource::Shot(shot.effects),
                        },
                    )?;
                }
                if peer == victim && damage > 0 && health > 0 {
                    let time = now.saturating_duration_since(self.started_at).as_secs_f32();
                    wire.publish_own_state(
                        delivery,
                        peer,
                        participant,
                        participant.entered,
                        now,
                        time,
                    )?;
                }
                Ok(())
            })();
            if let Err(error) = result {
                span.record("otel.status_code", "ERROR");
                error!(%error, "Projectile impact delivery failed");
                delivery.disconnect(peer);
            }
        }
        if let Some(hit) = &vehicle_hit {
            self.publish_spotting_assist(
                delivery,
                attacker,
                hit.entity_id,
                (hit.previous_health - hit.health) as u16,
                SHOT_ATTACK_REASON,
            );
        }
        if artillery_impact {
            span.record("output.artillery_marker.recipients", marker_recipients);
        }
        if let Some(hit) = vehicle_hit
            .as_ref()
            .filter(|hit| hit.previous_health > 0 && hit.health == 0)
        {
            self.publish_death(
                delivery,
                wire,
                hit.victim,
                attacker,
                hit.previous_health,
                SHOT_ATTACK_REASON,
            );
        }
        if let Some(hit) = vehicle_hit.as_ref().filter(|hit| hit.fire_started) {
            self.publish_fire_ignition(delivery, wire, hit.victim, now);
        }
        if let Some((onward, excluded)) = continuation {
            let bounced = onward.ricocheted != shot.ricocheted;
            let shot = onward;
            let mut tracer_peers = projectile.context.tracer_peers.clone();
            if bounced {
                tracer_peers.clear();
                for (&peer, _) in self.players.iter().filter(|(_, player)| {
                    let viewpoint = self.viewpoint(player);
                    player.entered
                        && self.shows_launch_to(
                            player,
                            &shot,
                            attacker,
                            team,
                            projectile.artillery_tracer.is_some(),
                        )
                        && (viewpoint.vehicle.entity_id != attacker
                            || vehicle_hit
                                .as_ref()
                                .is_none_or(|hit| player.visible_vehicles.contains(&hit.entity_id)))
                }) {
                    if let Err(error) = wire.show_tracer(delivery, peer, attacker, shot_id, &shot) {
                        span.record("otel.status_code", "ERROR");
                        error!(%error, "Ricochet tracer delivery failed");
                        delivery.disconnect(peer);
                    } else {
                        tracer_peers.push(peer);
                    }
                }
            }
            projectile.continue_with(
                shot,
                &self.parameters,
                now,
                excluded,
                impact.pierced_screens,
            );
            if let Some(tracer) = &mut projectile.artillery_tracer {
                tracer.continue_from(
                    shot,
                    now,
                    bounced,
                    vehicle_hit.as_ref().map(|hit| hit.entity_id),
                );
            }
            projectile.context.obstacles_pierced = obstacles_pierced;
            projectile.context.screens_pierced = screens_pierced;
            if bounced {
                span.record("output.tracer.recipients", tracer_peers.len());
            }
            projectile.context.tracer_peers = tracer_peers;
        }
        let blast_kill = explosion.is_some_and(|(blast, outcome)| {
            self.publish_explosion(delivery, wire, &blast, outcome)
        });
        if continuation.is_none() {
            span.record(
                "output.projectile.termination",
                if !matches!(impact.contact, Contact::Scene(_)) {
                    "vehicle_contact"
                } else {
                    "scene_contact"
                },
            );
        }
        let destroyed = blast_kill || vehicle_hit.as_ref().is_some_and(|hit| hit.health == 0);
        collision_changed |= exploded || destroyed;
        if destroyed {
            self.check_round_result(delivery, battle_id, now, RoundEvent::VehicleDestroyed);
        }
        (continuation.is_some(), collision_changed)
    }
}

impl Battle {
    fn shows_launch_to(
        &self,
        recipient: &Participant,
        shot: &Shot,
        shooter: u32,
        team: u8,
        artillery: bool,
    ) -> bool {
        let visible = recipient.visible_vehicles.contains(&shooter);
        if artillery {
            return (visible || self.viewpoint(recipient).team == team || shot.ricocheted)
                && recipient
                    .draw_origin(self.viewpoint(recipient))
                    .distance_squared(shot.origin)
                    <= self.parameters.tracer_draw_distance_metres.powi(2);
        }
        self.viewpoint(recipient).sees_tracer(shot, visible)
    }
}

impl Participant {
    pub(super) fn allows_shell_damage(
        &self,
        attacker: u32,
        team: u8,
        parameters: &BattleParameters,
    ) -> bool {
        self.vehicle.entity_id == attacker || self.team != team || parameters.friendly_fire
    }

    fn sees_tracer(&self, shot: &Shot, source_visible: bool) -> bool {
        let view = TracerView::Direct {
            direction: self.tank.gun_ray().direction,
        };
        tracer::visible(
            shot.origin,
            self.tank.position,
            source_visible,
            view,
            &self.tank.parameters,
        )
    }
}
