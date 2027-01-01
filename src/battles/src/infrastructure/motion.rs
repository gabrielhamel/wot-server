use super::obstacles::Breakage;
use super::*;
use glam::Vec3Swizzles;
use tracing::Span;

mod scenery;
pub(super) use scenery::SceneryMotion;

pub(in crate::infrastructure) struct MotionUpdate {
    pub client: ParticipantId,
    pub previous_direction: Vec3,
    pub previous_tracks: [f32; 2],
    pub drive: Option<Span>,
    pub parent: Option<Span>,
    pub changed: bool,
    pub recovered: bool,
    pub recovery_after_impacts: bool,
    pub aiming: bool,
    pub broken: Vec<Breakage>,
    pub impacts: Vec<physics::VehicleImpact>,
    pub landing: Option<physics::Landing>,
    pub landing_parent: Option<Span>,
}

struct PreviousMotion {
    position: Vec3,
    direction: Vec3,
    tracks: [f32; 2],
    drive: Option<Span>,
}

pub(super) enum MovementStep {
    Start(f64),
    End(f64),
}

impl Battle {
    #[cfg(test)]
    pub(in crate::infrastructure) fn advance_world(
        &mut self,
        seconds: f32,
        arena_time: f64,
    ) -> Vec<MotionUpdate> {
        self.advance_world_through(seconds, arena_time, |_, _| {})
    }

    pub(super) fn advance_world_through(
        &mut self,
        seconds: f32,
        arena_time: f64,
        mut on_step: impl FnMut(&mut Self, MovementStep),
    ) -> Vec<MotionUpdate> {
        let mut previous = HashMap::new();
        let mut parents = HashMap::new();
        for (&id, player) in self
            .players
            .iter_mut()
            .filter(|(_, p)| p.has_combat_vehicle())
        {
            if self.round.phase == RoundPhase::Finished {
                player.tank.drive(0);
            }
            let drive = player.pending_drive.take();
            if player.tank.drive_readback().0 == 0 || player.tank.health <= 0 {
                player.held_drive = None;
            } else if drive.is_some() {
                player.held_drive.clone_from(&drive);
            }
            if let Some(parent) = drive
                .as_ref()
                .or(player.held_drive.as_ref())
                .or(player.pending_aim.as_ref())
                .or_else(|| player.auto_aim.as_ref().map(|lock| &lock.span))
            {
                parents.insert(id, parent.clone());
            }
            previous.insert(
                id,
                PreviousMotion {
                    position: player.vehicle.position,
                    direction: player.vehicle.direction,
                    tracks: player.tank.track_speeds(),
                    drive,
                },
            );
        }
        let command = parents
            .iter()
            .min_by_key(|(id, _)| id.0)
            .map(|(_, span)| span);
        let step = tracing::info_span!(
            parent: command.or(self.finish_span.as_ref()).unwrap_or(&Span::none()),
            "battles.hull_physics",
            "ddd.bounded_context.name" = "battles",
            "input.arena_type_id" = self.arena_type,
            "input.players.count" = previous.len(),
            "input.physics.tick_seconds" = seconds,
            "output.physics.substeps" = tracing::field::Empty,
            "otel.status_code" = tracing::field::Empty,
        );
        let motions = step.in_scope(|| {
            let mut frame = self.physics.begin_frame(seconds, arena_time, &self.players);
            if let Some((start, _)) = frame.next_interval() {
                on_step(self, MovementStep::Start(start));
            }
            while let Some((_, end)) = frame.next_interval() {
                self.physics.advance_step(
                    &mut frame,
                    end,
                    &self.ground,
                    &mut self.obstacles,
                    &mut self.players,
                    self.round.phase,
                );
                on_step(self, MovementStep::End(end));
            }
            self.physics.finish_frame(frame)
        });
        step.record(
            "output.physics.substeps",
            motions.first().map_or(0, |motion| motion.substeps),
        );
        // Follow contact chains so that the pushed tank's delivery retains the initiating drive.
        for _ in 0..motions.len() {
            let before = parents.len();
            for motion in &motions {
                if !parents.contains_key(&motion.client)
                    && let Some(parent) = motion
                        .contact_peers
                        .iter()
                        .find_map(|id| parents.get(id))
                        .cloned()
                {
                    parents.insert(motion.client, parent);
                }
            }
            if parents.len() == before {
                break;
            }
        }
        let mut updates = Vec::with_capacity(motions.len());
        for motion in motions {
            let (Some(previous), Some(player)) = (
                previous.remove(&motion.client),
                self.players.get_mut(&motion.client),
            ) else {
                continue;
            };
            if self.round.phase == RoundPhase::Battle && player.tank.health > 0 {
                player.mileage_metres += f64::from(
                    previous
                        .position
                        .xz()
                        .distance(player.vehicle.position.xz()),
                );
            }
            let changed = previous.position != player.vehicle.position
                || previous.direction != player.vehicle.direction;
            let mut parent = self
                .finish_span
                .clone()
                .or_else(|| parents.remove(&motion.client));
            if motion.recovered && player.overturn_parent.is_some() {
                parent.clone_from(&player.overturn_parent);
            }
            let has_motion_parent = parent.as_ref().is_some_and(|span| !span.is_disabled());
            if changed
                || parent.is_some()
                || !motion.broken.is_empty()
                || !motion.impacts.is_empty()
                || motion.landing.is_some()
                || player.tank.recovery.status != player.last_overturn_status
            {
                let outcome = if motion.recovered {
                    "recovered"
                } else if !motion.broken.is_empty() {
                    "scenery_destroyed"
                } else if motion.vehicle_contacts > 0
                    || motion.scenery_contact
                    || motion.body_contact && !motion.grounded
                {
                    "contact"
                } else if motion.grounded {
                    "supported"
                } else {
                    "airborne"
                };
                let (flags, speed, yaw_rate) = player.tank.drive_readback();
                let span = tracing::info_span!(
                    parent: parent.as_ref().unwrap_or(&step), "battles.world_motion",
                    "ddd.bounded_context.name" = "battles",
                    "input.entity_id" = player.vehicle.entity_id,
                    "input.vehicle.wreck" = player.tank.health <= 0,
                    "input.drive.flags" = flags,
                    "output.drive.speed_mps" = speed,
                    "output.drive.yaw_rate_rad_per_second" = yaw_rate,
                    "output.world.scenery_contact" = motion.scenery_contact,
                    "output.world.uses_hull_mesh" = motion.uses_hull_mesh,
                    "output.world.turret_contact" = motion.turret_contact,
                    "output.world.vehicle_contacts" = motion.vehicle_contacts,
                    "output.world.displacement_metres" = previous.position.xz().distance(player.vehicle.position.xz()),
                    "output.world.roll_radians" = player.vehicle.direction.x,
                    "output.world.pitch_radians" = player.vehicle.direction.y,
                    "output.world.lateral_speed_mps" = motion.lateral_speed_mps,
                    "output.world.vertical_speed_mps" = motion.vertical_speed_mps,
                    "output.world.peer_traction" = motion.peer_traction,
                    "output.world.scenery_support" = motion.scenery_support,
                    "output.world.grounded" = motion.grounded,
                    "output.world.supported_tracks" = motion.supported_tracks,
                    "output.world.surface_mask" = i64::from(motion.surface_mask),
                    "output.world.running_gear_contacts" = i64::from(motion.running_gear_contacts),
                    "output.world.rebound_corrections" = i64::from(motion.rebound_corrections),
                    "output.world.brake_drift" = motion.brake_drift,
                    "output.world.climbing" = motion.climbing,
                    "output.world.planted" = motion.planted,
                    "output.world.recovery_eligible" = motion.recovery_eligible,
                    "output.world.fragments_destroyed" = motion.broken.len(),
                    "output.world.post_solve_fractures" = motion.post_solve_fractures,
                    "output.world.light_fragile_fractures" = motion.light_fragile_fractures,
                    "output.world.scenery_speed_scale" = motion.scenery_speed_scale,
                    "output.world.scenery_push_impulse_ns" = motion.scenery_push_impulse_ns,
                    "output.outcome" = outcome,
                );
                parent = Some(span);
            }
            let landing_parent = motion
                .landing
                .and_then(|_| player.fall_parent.take().or_else(|| parent.clone()));
            if motion.airborne {
                if player.fall_parent.is_none() && has_motion_parent {
                    player.fall_parent.clone_from(&parent);
                }
            } else {
                player.fall_parent = None;
            }
            updates.push(MotionUpdate {
                client: motion.client,
                previous_direction: previous.direction,
                previous_tracks: previous.tracks,
                drive: previous.drive,
                parent,
                changed,
                recovered: motion.recovered,
                recovery_after_impacts: motion.recovery_after_impacts,
                aiming: motion.aiming,
                broken: motion.broken,
                impacts: motion.impacts,
                landing: motion.landing,
                landing_parent,
            });
        }
        updates
    }
}
