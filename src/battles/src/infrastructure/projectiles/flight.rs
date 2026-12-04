use std::{cmp::Ordering, collections::BinaryHeap};

use super::{super::*, Contact, Impact, VehicleObstacle, WreckArmor};
use crate::domain::{
    armor::{ArmorMaterial, ArmorPath, ArmorPoses},
    ballistics::{Flight, FlightStep},
    vehicle::Shot,
};

const MAX_ACTIVE_PROJECTILES: usize = 256;
const ARMOR_LOOKAHEAD_METRES: f32 = 12.0;

#[derive(Default)]
pub(in crate::infrastructure) struct Projectiles {
    active: Vec<Projectile>,
    poses: Option<PoseSample>,
}

impl Projectiles {
    pub fn is_full(&self) -> bool {
        self.active.len() >= MAX_ACTIVE_PROJECTILES
    }
}

pub(super) struct Projectile {
    flight: Flight,
    pub(super) at: Instant,
    pub(super) artillery_tracer: Option<super::artillery_tracers::ArtilleryTracer>,
    pierced_screens: Option<(ParticipantId, Vec<ArmorMaterial>)>,
    launch_clearance: Option<f32>,
    has_impact: bool,
    pub(super) context: ShotContext,
}

pub(super) struct ShotContext {
    pub launched_at: Instant,
    pub shot_id: i32,
    pub shooter: ParticipantId,
    pub attacker: u32,
    pub team: u8,
    pub obstacles_pierced: u8,
    pub screens_pierced: u8,
    pub tracer_peers: Vec<ParticipantId>,
    pub span: tracing::Span,
}

impl Projectile {
    pub(super) fn continue_with(
        &mut self,
        shot: Shot,
        parameters: &BattleParameters,
        at: Instant,
        screen_target: Option<ParticipantId>,
        materials: Vec<ArmorMaterial>,
    ) {
        if let Some(target) = screen_target {
            let passed = self
                .pierced_screens
                .get_or_insert_with(|| (target, Vec::new()));
            if passed.0 != target {
                *passed = (target, Vec::new());
            }
            passed.1.extend(materials);
        }
        if shot.ricocheted != self.flight.ricocheted() {
            self.pierced_screens = None;
        }
        self.flight = Flight::new(shot, parameters);
        self.at = at;
    }

    fn complete(&self, at: Instant, outcome: &'static str) {
        self.context
            .span
            .record("output.projectile.termination", outcome);
        if !self.has_impact {
            self.context.span.record("output.outcome", outcome);
        }
        self.context.span.record(
            "output.projectile.flight_seconds",
            at.saturating_duration_since(self.context.launched_at)
                .as_secs_f32(),
        );
    }
}

struct PoseSample {
    at: Instant,
    poses: HashMap<ParticipantId, ArmorPoses>,
}

impl PoseSample {
    fn new(at: Instant, players: &HashMap<ParticipantId, Participant>) -> Self {
        Self {
            at,
            poses: players
                .iter()
                .filter(|(_, player)| player.has_combat_vehicle())
                .map(|(&id, player)| (id, ArmorPoses::of(&player.tank)))
                .collect(),
        }
    }
}

struct Motion<'a> {
    start: &'a PoseSample,
    end: &'a PoseSample,
}

impl Motion<'_> {
    fn fraction(&self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.start.at);
        let interval = self.end.at.saturating_duration_since(self.start.at);
        if interval.is_zero() {
            1.0
        } else {
            (elapsed.div_duration_f32(interval)).min(1.0)
        }
    }
}

struct ContactGeometry {
    distance: f32,
    geometry: Geometry,
}

enum Geometry {
    Scene(Option<obstacles::ObstacleHit>),
    VehicleObstacle(VehicleObstacle),
    Vehicle {
        participant: ParticipantId,
        entity: u32,
        path: ArmorPath,
    },
}

struct ScheduledProjectile {
    at: Instant,
    projectile: Projectile,
    step: FlightStep,
    contact: Option<ContactGeometry>,
}

impl ScheduledProjectile {
    fn has_earlier_armor_contact(&self, before: Instant) -> bool {
        if self.at <= before {
            return false;
        }
        let Some(ContactGeometry {
            geometry: Geometry::Vehicle { path, .. },
            ..
        }) = &self.contact
        else {
            return false;
        };
        advance_time(
            self.projectile.at,
            self.step.seconds_at(path.first_distance()),
        ) <= before
    }
}

impl PartialEq for ScheduledProjectile {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for ScheduledProjectile {}

impl PartialOrd for ScheduledProjectile {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ScheduledProjectile {
    fn cmp(&self, other: &Self) -> Ordering {
        other.at.cmp(&self.at).then_with(|| {
            other
                .projectile
                .context
                .shot_id
                .cmp(&self.projectile.context.shot_id)
        })
    }
}

impl Battle {
    pub(in crate::infrastructure) fn start_projectile_interval(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        at: Instant,
    ) {
        if self
            .projectiles
            .poses
            .as_ref()
            .is_some_and(|sample| sample.at > at)
        {
            self.projectiles.poses = None;
        }
        self.advance_projectiles(delivery, wire, battle_id, at);
    }

    pub(super) fn launch_projectile(&mut self, shot: Shot, artillery: bool, context: ShotContext) {
        let at = context.launched_at;
        let launch_clearance = self
            .players
            .get(&context.shooter)
            .map_or(0.0, |player| shot.launch_clearance(&player.tank));
        self.projectiles
            .poses
            .get_or_insert_with(|| PoseSample::new(at, &self.players));
        self.projectiles.active.push(Projectile {
            flight: Flight::new(shot, &self.parameters),
            at,
            pierced_screens: None,
            artillery_tracer: artillery.then(|| {
                super::artillery_tracers::ArtilleryTracer::new(shot, at, &self.parameters)
            }),
            launch_clearance: Some(launch_clearance),
            has_impact: false,
            context,
        });
    }

    pub(in crate::infrastructure) fn advance_projectiles(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        now: Instant,
    ) {
        if self.projectiles.active.is_empty() {
            self.projectiles.poses = None;
            return;
        }
        if self.round.phase != RoundPhase::Battle {
            self.end_projectile_flight(now);
            return;
        }

        let deadline = self.round.deadline;
        let end = PoseSample::new(now.min(deadline), &self.players);
        let previous = self.projectiles.poses.take();
        let motion = Motion {
            start: previous.as_ref().unwrap_or(&end),
            end: &end,
        };
        let mut round_finished_at = None;
        let mut pending = BinaryHeap::new();
        for projectile in std::mem::take(&mut self.projectiles.active) {
            self.schedule_projectile(projectile, &motion, end.at, &mut pending);
        }
        while let Some(mut item) = pending.pop() {
            if let Some(at) =
                round_finished_at.or_else(|| (item.at >= deadline).then_some(deadline))
            {
                item.projectile.complete(at, "round_inactive");
                continue;
            }
            // A combined screen-and-hull result can be scheduled at the hull. Resolve any
            // earlier layers before another impact can replace the geometry under that shot.
            if item.contact.is_some()
                && pending
                    .iter()
                    .any(|other| other.has_earlier_armor_contact(item.at))
            {
                for other in std::mem::take(&mut pending) {
                    if other.has_earlier_armor_contact(item.at) {
                        self.schedule_projectile(other.projectile, &motion, item.at, &mut pending);
                    } else {
                        pending.push(other);
                    }
                }
                pending.push(item);
                continue;
            }
            self.publish_artillery_step(delivery, wire, &mut item.projectile, &item.step, item.at);
            if let Some(geometry) = item.contact {
                let span = item.projectile.context.span.clone();
                let (continues, collision_changed) = span.in_scope(|| {
                    let shot = item.step.impact_shot(geometry.distance);
                    let Some(impact) = geometry.resolve(shot, self, &motion, item.at) else {
                        item.projectile.complete(item.at, "armor_unavailable");
                        span.record("otel.status_code", "ERROR");
                        error!("Projectile armor contact has no resolvable surface");
                        return (false, false);
                    };
                    span.record(
                        "output.projectile.flight_seconds",
                        item.at
                            .saturating_duration_since(item.projectile.context.launched_at)
                            .as_secs_f32(),
                    );
                    item.projectile.has_impact = true;
                    self.resolve_impact(
                        delivery,
                        wire,
                        battle_id,
                        item.at,
                        impact,
                        &mut item.projectile,
                    )
                });
                if self.round.phase != RoundPhase::Battle {
                    round_finished_at = Some(item.at);
                } else if collision_changed {
                    self.reschedule_after_impact(delivery, wire, item.at, &motion, &mut pending);
                }
                if continues && round_finished_at.is_some() {
                    item.projectile.complete(item.at, "round_inactive");
                    continue;
                }
                if !continues {
                    continue;
                }
            } else {
                item.projectile
                    .flight
                    .advance(&item.step, item.step.seconds);
                item.projectile.at = item.at;
            }
            self.schedule_projectile(item.projectile, &motion, end.at, &mut pending);
        }
        if let Some(at) = round_finished_at.or_else(|| (now >= deadline).then_some(deadline)) {
            self.end_projectile_flight(at);
        } else if !self.projectiles.active.is_empty() {
            self.projectiles.poses = Some(end);
        }
    }

    pub(in crate::infrastructure) fn end_projectile_flight(&mut self, at: Instant) {
        for projectile in self.projectiles.active.drain(..) {
            projectile.complete(at, "round_inactive");
        }
        self.projectiles.poses = None;
    }

    fn reschedule_after_impact(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        changed_at: Instant,
        motion: &Motion<'_>,
        pending: &mut BinaryHeap<ScheduledProjectile>,
    ) {
        for mut item in std::mem::take(pending) {
            // Simultaneous shots have already reached these contact surfaces.
            if item.at == changed_at && item.contact.is_some() {
                pending.push(item);
                continue;
            }
            if item.projectile.at < changed_at {
                self.publish_artillery_step(
                    delivery,
                    wire,
                    &mut item.projectile,
                    &item.step,
                    changed_at,
                );
                let elapsed = changed_at.duration_since(item.projectile.at).as_secs_f32();
                item.projectile.flight.advance(&item.step, elapsed);
                item.projectile.at = changed_at;
            }
            self.schedule_projectile(item.projectile, motion, motion.end.at, pending);
        }
    }

    fn schedule_projectile(
        &mut self,
        mut projectile: Projectile,
        motion: &Motion<'_>,
        until: Instant,
        pending: &mut BinaryHeap<ScheduledProjectile>,
    ) {
        if projectile.flight.finished() {
            projectile.complete(projectile.at, projectile.flight.end_reason());
            return;
        }
        if projectile.at >= motion.end.at {
            self.projectiles.active.push(projectile);
            return;
        }
        let seconds = until.duration_since(projectile.at).as_secs_f32();
        let Some(step) = projectile.flight.step(seconds, &self.parameters) else {
            projectile.complete(projectile.at, projectile.flight.end_reason());
            return;
        };
        let mut at = advance_time(projectile.at, step.seconds).min(until);
        let contact = (step.distance > 0.0)
            .then(|| self.projectile_geometry(&step, &mut projectile, at, motion))
            .flatten();
        if let Some(hit) = &contact {
            at = advance_time(projectile.at, step.seconds_at(hit.distance)).min(at);
        }
        pending.push(ScheduledProjectile {
            at,
            projectile,
            step,
            contact,
        });
    }

    fn projectile_geometry(
        &self,
        step: &FlightStep,
        projectile: &mut Projectile,
        at: Instant,
        motion: &Motion<'_>,
    ) -> Option<ContactGeometry> {
        let shot = &step.shot;
        let limit = step.distance;
        let lookahead = (limit + ARMOR_LOOKAHEAD_METRES).min(shot.max_distance);
        let ground = self
            .ground
            .shot_intersection(shot.origin, shot.direction, lookahead);
        let obstacle =
            self.obstacles
                .intersect(shot.origin, shot.direction, ground.unwrap_or(lookahead));
        let scene = obstacle
            .map(|hit| (hit.distance, Some(hit)))
            .or_else(|| ground.map(|distance| (distance, None)));
        let range = scene.map_or(lookahead, |(distance, _)| distance);
        let start = motion.fraction(projectile.at);
        let end = motion.fraction(at);
        let mut targets: Vec<_> = self
            .players
            .iter()
            .filter_map(|(&id, player)| {
                let &latest = motion.end.poses.get(&id)?;
                let previous = motion.start.poses.get(&id).copied().unwrap_or(latest);
                let start_pose = previous.at(latest, start);
                let end_pose = previous.at(latest, end);
                if id == projectile.context.shooter
                    && let Some(clearance) = projectile.launch_clearance
                {
                    if !shot.ricocheted
                        && (shot.travelled <= clearance
                            || start_pose.contains(&player.tank, shot.origin))
                    {
                        return None;
                    }
                    projectile.launch_clearance = None;
                }
                let mut path =
                    shot.swept_armor_path(&player.tank, start_pose, end_pose, limit, range);
                if let Some(path) = &mut path
                    && let Some((target, materials)) = &projectile.pierced_screens
                    && *target == id
                {
                    path.skip_pierced_screens(materials);
                }
                let entity = player.vehicle.entity_id;
                let wreck = player.tank.health <= 0;
                let protected = !player.allows_shell_damage(
                    projectile.context.attacker,
                    projectile.context.team,
                    &self.parameters,
                );
                if protected
                    && !wreck
                    && matches!(
                        shot.ballistics.kind,
                        wot_shared_kernel::ShellKind::HighExplosive { .. }
                    )
                    && let Some(path) = &mut path
                {
                    path.skip_gun();
                }
                let solid_contact = if wreck || protected {
                    let hull = shot.fallback_hull_contact(
                        &player.tank,
                        start_pose,
                        end_pose,
                        limit,
                        range,
                    );
                    hull.filter(|(distance, _)| {
                        path.as_ref()
                            .is_none_or(|mesh| *distance < mesh.first_distance())
                    })
                } else {
                    None
                };
                let hit = if let Some((distance, segment)) = solid_contact {
                    ContactGeometry {
                        distance,
                        geometry: Geometry::VehicleObstacle(VehicleObstacle {
                            entity,
                            wreck,
                            segment,
                            max_health: player.tank.max_health,
                            armor: None,
                        }),
                    }
                } else {
                    let mut path = path?;
                    path.limit_external_contacts(limit);
                    ContactGeometry {
                        distance: path.first_distance(),
                        geometry: Geometry::Vehicle {
                            participant: id,
                            entity,
                            path,
                        },
                    }
                };
                (hit.distance <= limit).then_some((entity, hit))
            })
            .collect();
        targets.sort_unstable_by(|(a, left), (b, right)| {
            left.distance.total_cmp(&right.distance).then(a.cmp(b))
        });
        let mut targets = targets.into_iter();
        if let Some((_, mut hit)) = targets.next() {
            if let Geometry::Vehicle { path, .. } = &mut hit.geometry {
                if let Some((_, next)) = targets.next() {
                    path.limit_external_contacts(next.distance);
                }
                hit.distance = shot.armor_contact_distance(path, &self.parameters)?;
            }
            return Some(hit);
        }
        scene
            .filter(|(distance, _)| *distance <= limit)
            .map(|(distance, obstacle)| ContactGeometry {
                distance,
                geometry: Geometry::Scene(obstacle),
            })
    }
}

impl ContactGeometry {
    fn resolve(
        self,
        shot: Shot,
        battle: &Battle,
        motion: &Motion<'_>,
        at: Instant,
    ) -> Option<Impact> {
        let mut pierced_screens = Vec::new();
        let (distance, contact) = match self.geometry {
            Geometry::VehicleObstacle(hit) => (self.distance, Contact::VehicleObstacle(hit)),
            Geometry::Scene(obstacle) => {
                let span = tracing::Span::current();
                span.record(
                    "output.scene_impact.distance_metres",
                    shot.travelled + self.distance,
                );
                if let Some(hit) = obstacle {
                    span.record("output.obstacle.material_kind", hit.material);
                    span.record("output.obstacle.impact_material_kind", hit.impact_material);
                }
                (self.distance, Contact::Scene(obstacle))
            }
            Geometry::Vehicle {
                participant,
                entity,
                path,
            } => {
                let vehicle = battle.players.get(&participant)?;
                let wreck = vehicle.tank.health <= 0;
                let blast_target = if !wreck && shot.ballistics.explosive.is_some() {
                    let end = *motion.end.poses.get(&participant)?;
                    let start = motion.start.poses.get(&participant).copied().unwrap_or(end);
                    Some(crate::domain::armor::BlastTarget {
                        tank: &vehicle.tank,
                        armor: &vehicle.impact_armor,
                        poses: start.at(end, motion.fraction(at)),
                    })
                } else {
                    None
                };
                let hit =
                    shot.resolve_armor(entity, &path, &battle.parameters, !wreck, blast_target)?;
                let contact = if wreck {
                    Contact::VehicleObstacle(VehicleObstacle {
                        entity,
                        segment: hit.segment,
                        max_health: vehicle.tank.max_health,
                        wreck: true,
                        armor: Some(WreckArmor::from_hit(&hit)),
                    })
                } else {
                    if hit.outcome == super::ArmorOutcome::ScreenPenetrated {
                        pierced_screens.extend(path.pierced_screens(hit.distance));
                    }
                    Contact::Vehicle {
                        participant,
                        id: entity,
                        hit: Box::new(hit),
                    }
                };
                (hit.distance, contact)
            }
        };
        Some(Impact {
            distance,
            contact,
            shot,
            pierced_screens,
        })
    }
}

fn advance_time(at: Instant, seconds: f32) -> Instant {
    let elapsed = Duration::from_secs_f32(seconds).max(Duration::from_nanos(1));
    at + elapsed
}
