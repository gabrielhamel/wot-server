use super::{flight::Projectile, *};
use crate::domain::{ballistics::FlightStep, parameters::TICK};

pub(super) struct ArtilleryTracer {
    leg_start: Instant,
    sample: Shot,
    hidden_offset: f64,
    reflected_from: Option<u32>,
}

impl ArtilleryTracer {
    pub(super) fn new(shot: Shot, at: Instant, parameters: &BattleParameters) -> Self {
        let extra = if parameters.combat_rng {
            parameters.artillery_tracer_random_offset_metres * fastrand::f32()
        } else {
            0.0
        };
        Self {
            leg_start: at,
            sample: shot,
            hidden_offset: f64::from(parameters.artillery_tracer_min_offset_metres)
                + f64::from(extra),
            reflected_from: None,
        }
    }

    pub(super) fn continue_from(
        &mut self,
        shot: Shot,
        at: Instant,
        bounced: bool,
        target: Option<u32>,
    ) {
        self.sample = shot;
        self.leg_start = at;
        if bounced {
            self.reflected_from = target;
        }
    }

    fn tick_start(&self, time: Instant) -> Instant {
        let elapsed = time.saturating_duration_since(self.leg_start);
        let remainder = (elapsed.as_nanos() % TICK.as_nanos()) as u64;
        time - Duration::from_nanos(remainder)
    }

    fn sample_at(&self, time: Instant, start: Instant, step: &FlightStep) -> Shot {
        if time < start {
            self.sample
        } else {
            step.tracer_sample(time.duration_since(start).as_secs_f32())
        }
    }

    fn visible_sample(
        &self,
        path: &TracerPath<'_>,
        center: Vec3,
        radius: f32,
        concealed: bool,
    ) -> Option<Shot> {
        let entry = sphere_entry(path.step.shot.origin, path.end.origin, center, radius)?;
        let duration = path.until.duration_since(path.start);
        let entry_at = path.start + duration.mul_f64(entry);
        let mut sample = self.sample_at(self.tick_start(entry_at), path.start, path.step);
        if concealed && f64::from(sample.travelled) < self.hidden_offset {
            if f64::from(path.end.travelled) < self.hidden_offset || path.step.distance <= 0.0 {
                return None;
            }
            let distance =
                (self.hidden_offset - f64::from(path.step.shot.travelled)).max(0.0) as f32;
            let uncovered_at = path.start + Duration::from_secs_f32(path.step.seconds_at(distance));
            let earliest = uncovered_at.max(entry_at);
            let floor = self.tick_start(earliest);
            let tick = if floor < earliest {
                floor + TICK
            } else {
                floor
            };
            if tick > path.until {
                return None;
            }
            sample = self.sample_at(tick, path.start, path.step);
            if sample.origin.distance_squared(center) > radius.powi(2) {
                return None;
            }
        }
        Some(sample)
    }
}

struct TracerPath<'a> {
    step: &'a FlightStep,
    start: Instant,
    until: Instant,
    end: Shot,
}

// Fraction at which the committed flight segment first enters the recipient's draw sphere.
fn sphere_entry(start: Vec3, end: Vec3, center: Vec3, radius: f32) -> Option<f64> {
    let offset = start.as_dvec3() - center.as_dvec3();
    let delta = end.as_dvec3() - start.as_dvec3();
    let outside = offset.length_squared() - f64::from(radius).powi(2);
    if outside <= 0.0 {
        return Some(0.0);
    }
    let toward = -offset.dot(delta);
    let discriminant = toward * toward - delta.length_squared() * outside;
    if toward <= 0.0 || discriminant < 0.0 {
        return None;
    }
    let entry = outside / (toward + discriminant.sqrt());
    (entry <= 1.0).then_some(entry)
}

impl Battle {
    pub(super) fn artillery_view_position(&self, recipient: &Participant) -> Vec3 {
        let viewpoint = self.viewpoint(recipient);
        if recipient.observer
            && let Some(position) = recipient.detached_camera
        {
            return position;
        }
        if (recipient.spectating.is_none() || recipient.observer_fpv)
            && viewpoint.is_live_artillery_driver()
        {
            if let Some(position) = viewpoint.detached_camera {
                return position;
            }
            if let Some(camera) = viewpoint
                .remote_camera
                .filter(|sample| matches!(sample.mode, 1 | 2))
            {
                return camera.shot_point;
            }
        }
        viewpoint.tank.position
    }

    pub(super) fn publish_artillery_step(
        &self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        projectile: &mut Projectile,
        step: &FlightStep,
        until: Instant,
    ) {
        let Some(tracer) = &mut projectile.artillery_tracer else {
            return;
        };
        let start = projectile.at;
        let path = TracerPath {
            step,
            start,
            until,
            end: step.tracer_sample(until.saturating_duration_since(start).as_secs_f32()),
        };
        let context = &mut projectile.context;
        for (&peer, player) in &self.players {
            if !player.entered || context.tracer_peers.contains(&peer) {
                continue;
            }
            let visible = player.visible_vehicles.contains(&context.attacker);
            if player.entry.is_none() && !visible {
                continue;
            }
            let viewpoint = self.viewpoint(player);
            if viewpoint.vehicle.entity_id == context.attacker
                && tracer
                    .reflected_from
                    .is_some_and(|id| !player.visible_vehicles.contains(&id))
            {
                continue;
            }
            let concealed = !visible && viewpoint.team != context.team && !step.shot.ricocheted;
            let Some(sample) = tracer.visible_sample(
                &path,
                self.artillery_view_position(player),
                self.parameters.tracer_draw_distance_metres,
                concealed,
            ) else {
                continue;
            };
            let delivery_span = tracing::info_span!(parent: &context.span, "battles.artillery_tracer",
                ddd.bounded_context.name = "battles", input.participant.id = peer.0,
                input.entity_id = context.attacker, input.shot.id = context.shot_id,
                input.shell.travelled_metres = sample.travelled,
                input.shell.remaining_metres = sample.max_distance,
                input.shell.velocity_mps = sample.ballistics.speed,
                output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty
            );
            let _delivery = delivery_span.enter();
            if let Err(error) =
                wire.show_tracer(delivery, peer, context.attacker, context.shot_id, &sample)
            {
                delivery_span.record("output.outcome", "delivery_failed");
                delivery_span.record("otel.status_code", "ERROR");
                context.span.record("otel.status_code", "ERROR");
                error!(%error, "Artillery tracer delivery failed");
                delivery.disconnect(peer);
            } else {
                delivery_span.record("output.outcome", "delivered");
                context.tracer_peers.push(peer);
                context
                    .span
                    .record("output.tracer.recipients", context.tracer_peers.len());
            }
        }
        tracer.sample = tracer.sample_at(tracer.tick_start(until), start, step);
    }
}
