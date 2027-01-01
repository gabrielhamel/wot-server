use super::{
    avatar::{BattleEvent, ShotResult},
    projectiles::{device_damage_flags, hit_direction_criticals},
    vehicle_damage::ActiveFire,
    *,
};
use crate::application::feedback::{DamageFeedback, DamageSource};
use crate::domain::score;
use crate::domain::{
    armor::BlastDevices,
    devices::{Criticals, DeviceEvent},
    vehicle::Shot,
};
use wot_platform::mercury::script::Value as WireValue;

pub(super) struct Explosion<'a> {
    pub at: Instant,
    pub shot: &'a Shot,
    pub distance: f32,
    pub attacker: u32,
    pub shooter: ParticipantId,
    pub team: u8,
    pub direct_hit: Option<DirectBlastHit>,
}

pub(super) struct DirectBlastHit {
    pub entity: u32,
    pub damage: u16,
}

struct BlastHit {
    criticals: Criticals,
    support: scores::Support,
    victim: ParticipantId,
    entity: u32,
    previous: i16,
    health: i16,
    max_health: i16,
    stunned: Option<Instant>,
    fire_stopped: bool,
}

pub(super) struct ResolvedExplosion {
    hits: Vec<BlastHit>,
    pub(super) breakages: Vec<obstacles::Breakage>,
    span: tracing::Span,
}

impl BlastHit {
    fn result_flags(&self) -> u32 {
        device_damage_flags(&self.criticals)
            | (u32::from(self.previous > self.health) << 13)
            | (u32::from(self.stunned.is_some()) << 22)
            | (u32::from(self.criticals.fire_started.is_some() && self.health > 0) << 2)
            | u32::from(self.health == 0)
    }
}

impl Battle {
    #[tracing::instrument(name = "battles.explosion", skip_all, fields(
        ddd.bounded_context.name = "battles", input.entity_id = blast.attacker,
        input.projectile.distance_metres = blast.shot.travelled + blast.distance,
        input.explosion.vehicle_splash = vehicles,
        input.explosion.direct_target_entity_id = blast.direct_hit.as_ref().map(|hit| hit.entity),
        input.explosion.has_stun = blast.shot.ballistics.explosive.is_some_and(|shell| shell.stun.is_some()),
        input.battle.friendly_fire = self.parameters.friendly_fire,
        output.explosion.trees = tracing::field::Empty,
        output.explosion.fragments = tracing::field::Empty,
        output.explosion.targets = tracing::field::Empty,
        output.explosion.critical_hits = tracing::field::Empty,
        output.explosion.shooter_results = tracing::field::Empty,
        output.explosion.stunned = tracing::field::Empty,
        output.explosion.fires_ended = tracing::field::Empty,
        output.explosion.fires_started = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    ))]
    pub(super) fn resolve_explosion(
        &mut self,
        blast: &Explosion<'_>,
        vehicles: bool,
        shooter_results: &mut Vec<ShotResult>,
    ) -> ResolvedExplosion {
        let span = tracing::Span::current();
        let mut outcome = ResolvedExplosion {
            hits: Vec::new(),
            breakages: Vec::new(),
            span: span.clone(),
        };
        let Some(profile) = blast.shot.ballistics.explosive else {
            return outcome;
        };
        let center = blast.shot.origin + blast.shot.direction * blast.distance;
        let damage = blast.shot.damage_at(blast.distance);
        self.resolve_blast_hits(blast, vehicles, shooter_results, &mut outcome, profile);
        if vehicles {
            outcome.breakages =
                self.obstacles
                    .blast_scenery(center, profile.scenery_radius, damage);
        }
        span.record(
            "output.explosion.trees",
            outcome
                .breakages
                .iter()
                .filter(|part| part.part == obstacles::TREE_PART)
                .count(),
        );
        span.record("output.explosion.fragments", outcome.breakages.len());
        outcome
    }

    fn resolve_blast_hits(
        &mut self,
        blast: &Explosion<'_>,
        vehicles: bool,
        shooter_results: &mut Vec<ShotResult>,
        outcome: &mut ResolvedExplosion,
        profile: wot_shared_kernel::ExplosiveShell,
    ) {
        let radius = profile
            .artillery_radius
            .max(profile.stun.map_or(0.0, |stun| stun.radius));
        if radius <= 0.0 || (!vehicles && blast.direct_hit.is_none()) {
            return;
        }
        let span = &outcome.span;
        let now = blast.at;
        let center = blast.shot.origin + blast.shot.direction * blast.distance;
        let damage = blast.shot.damage_at(blast.distance);
        let origin = center + Vec3::Y * 0.03;
        let device_damage = wot_shared_kernel::shell_value_at_distance(
            blast.shot.ballistics.device_damage,
            blast.shot.travelled + blast.distance,
        ) * blast.shot.damage_roll;
        let internal_reach = blast.shot.ballistics.caliber_mm
            * (self.parameters.internal_projectile_range_calibers / 1000.0);
        let mut hits = Vec::new();
        for (&victim, participant) in &self.players {
            let tank = &participant.tank;
            let direct = blast
                .direct_hit
                .as_ref()
                .filter(|hit| hit.entity == participant.vehicle.entity_id);
            if !participant.has_combat_vehicle()
                || tank.health <= 0
                || (direct.is_none()
                    && (!vehicles
                        || tank.position.distance_squared(center) > (radius + 10.0).powi(2)))
            {
                continue;
            }
            let mut strongest = 0.0_f32;
            let mut closest = f32::INFINITY;
            let mut blast_devices = BlastDevices::default();
            let damage_allowed =
                participant.allows_shell_damage(blast.attacker, blast.team, &self.parameters);
            if direct.is_some() {
                closest = 0.0;
            }
            let hull_points = [0.35, 0.9, 1.5, 2.2].map(|height| tank.position + Vec3::Y * height);
            let module_points = participant
                .impact_armor
                .blast_sample_points(tank, crate::domain::armor::ArmorPoses::of(tank));
            for point in hull_points
                .into_iter()
                .chain(module_points)
                .filter(|_| direct.is_none())
            {
                let direction = (point - origin).normalize_or_zero();
                let probe = Shot {
                    origin,
                    direction,
                    ..*blast.shot
                };
                let ground_range = self
                    .ground
                    .shot_intersection(origin, direction, radius)
                    .unwrap_or(radius);
                let range = self
                    .obstacles
                    .intersect(origin, direction, ground_range)
                    .map_or(ground_range, |hit| hit.distance);
                let Some(path) = probe.armor_path(tank, range) else {
                    continue;
                };
                if damage_allowed && profile.artillery_radius > 0.0 && device_damage > 0.0 {
                    blast_devices.sample(
                        &path,
                        profile,
                        device_damage,
                        internal_reach,
                        blast.shot.ballistics.device_protection.indirect,
                    );
                }
                let Some((distance, armor)) = path.exposed_blast_armor() else {
                    continue;
                };
                closest = closest.min(distance);
                if distance <= profile.artillery_radius && damage_allowed {
                    let fraction = 1.0 - distance / profile.artillery_radius;
                    let falloff = profile.edge_factor + (1.0 - profile.edge_factor) * fraction;
                    strongest = strongest.max(
                        damage * profile.splash_factor * falloff - armor * profile.armor_absorption,
                    );
                }
            }
            let hp = strongest.round() as u16;
            let stun = profile
                .stun
                .filter(|stun| closest <= stun.radius)
                .and_then(|stun| {
                    let direct_damage = direct.map_or(0, |hit| hit.damage);
                    let damage_fraction =
                        (f32::from(hp.max(direct_damage)) / damage.max(1.0)).min(1.0);
                    let seconds = stun.duration
                        * (stun.guaranteed + stun.damage_coefficient * damage_fraction)
                        * (1.0 - closest / stun.radius);
                    let severity = (stun.guaranteed_effect
                        + stun.damage_effect_coefficient * damage_fraction)
                        .clamp(0.0, 1.0);
                    let vision = 1.0 - (1.0 - stun.view_range) * severity;
                    (seconds >= stun.minimum && seconds > 0.0).then_some((seconds, vision))
                });
            let strikes = blast_devices.strikes(blast.shot, &self.parameters);
            if hp != 0 || stun.is_some() || strikes.iter().any(Option::is_some) {
                hits.push((victim, hp, stun, strikes));
            }
        }
        let applied = &mut outcome.hits;
        for (victim, damage, stun, strikes) in hits {
            let Some(target) = self.players.get_mut(&victim) else {
                continue;
            };
            let support = target.support(now);
            let criticals =
                target.apply_projectile_criticals(&strikes, true, blast.attacker, now, span);
            let damage = if criticals.detonated {
                u16::MAX
            } else {
                damage
            };
            let (previous, health) = target.apply_damage(damage, now, span);
            if let Some(origin) = criticals.fire_started.filter(|_| health > 0) {
                target.active_fire = Some(ActiveFire {
                    attacker: blast.attacker,
                    origin,
                    started_at: now.saturating_duration_since(self.started_at).as_secs_f64(),
                    span: span.clone(),
                });
            }
            let fire_stopped = health == 0 && target.active_fire.is_some();
            let stun_end = stun.filter(|_| health > 0).map(|(seconds, vision)| {
                let end = now + Duration::from_secs_f32(seconds);
                let until = end
                    .saturating_duration_since(self.started_at)
                    .as_nanos()
                    .div_ceil(TICK.as_nanos());
                target
                    .tank
                    .apply_stun_vision(u32::try_from(until).unwrap_or(u32::MAX), vision);
                target.spotting_parent = Some(span.clone());
                end
            });
            let stunned = stun_end.filter(|end| {
                target
                    .pending_stun
                    .as_ref()
                    .is_none_or(|(current, _)| end > current)
            });
            if let Some(end) = stunned {
                target.pending_stun = Some((end, span.clone()));
                target.stunned_by = Some(blast.attacker);
                target.track_targeting_change(Some(span), |tank| {
                    tank.set_stun_traverse(profile.stun.map(|stun| stun.turret_traverse));
                });
            }
            if health != previous || stunned.is_some() || criticals.damaged > 0 {
                applied.push(BlastHit {
                    support,
                    criticals,
                    victim,
                    entity: target.vehicle.entity_id,
                    previous,
                    health,
                    max_health: target.tank.max_health,
                    stunned,
                    fire_stopped,
                });
            }
        }
        span.record("output.explosion.targets", applied.len());
        span.record(
            "output.explosion.critical_hits",
            applied
                .iter()
                .map(|hit| usize::from(hit.criticals.damaged))
                .sum::<usize>(),
        );
        span.record(
            "output.explosion.stunned",
            applied.iter().filter(|hit| hit.stunned.is_some()).count(),
        );
        span.record(
            "output.explosion.fires_started",
            applied
                .iter()
                .filter(|hit| hit.health > 0 && hit.criticals.fire_started.is_some())
                .count(),
        );
        span.record(
            "output.explosion.fires_ended",
            applied.iter().filter(|hit| hit.fire_stopped).count(),
        );
        if let Some(shooter) = self
            .players
            .get(&blast.shooter)
            .filter(|player| player.entered)
        {
            for hit in applied.iter() {
                if hit.victim == blast.shooter || !shooter.visible_vehicles.contains(&hit.entity) {
                    continue;
                }
                if let Some(direct) = shooter_results
                    .first_mut()
                    .filter(|result| result.vehicleID == hit.entity)
                {
                    direct.hitFlags |= hit.result_flags();
                } else {
                    const EXTERNAL_EXPLOSION: u32 = 1 << 21;
                    shooter_results.push(ShotResult {
                        vehicleID: hit.entity,
                        hitFlags: EXTERNAL_EXPLOSION | hit.result_flags(),
                        gunInstallationIndex: 0,
                    });
                }
            }
        }
        span.record("output.explosion.shooter_results", shooter_results.len());
    }

    pub(super) fn publish_explosion(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        blast: &Explosion<'_>,
        outcome: ResolvedExplosion,
    ) -> bool {
        let ResolvedExplosion {
            hits: applied,
            breakages,
            span,
        } = outcome;
        let _entered = span.enter();
        let now = blast.at;
        let center = blast.shot.origin + blast.shot.direction * blast.distance;
        if !breakages.is_empty() {
            self.publish_breakages(delivery, wire, &breakages);
        }
        for hit in &applied {
            let direct = blast
                .direct_hit
                .as_ref()
                .is_some_and(|direct| direct.entity == hit.entity);
            self.score_hit(
                blast.attacker,
                hit.victim,
                score::Hit {
                    contact: if direct {
                        score::Contact::Stun
                    } else {
                        score::Contact::Splash
                    },
                    hp: (hit.previous - hit.health) as u16,
                    crits: hit_direction_criticals(&hit.criticals, wire),
                    ignited: hit.health > 0 && hit.criticals.fire_started.is_some(),
                    stun_seconds: hit
                        .stunned
                        .map_or(0.0, |end| end.saturating_duration_since(now).as_secs_f32()),
                },
                hit.support,
            );
            self.publish_spotting_assist(
                delivery,
                blast.attacker,
                hit.entity,
                (hit.previous - hit.health) as u16,
                avatar::SHOT_ATTACK_REASON,
            );
        }
        for (&peer, player) in self.players.iter().filter(|(_, player)| player.entered) {
            for hit in &applied {
                if !player.visible_vehicles.contains(&hit.entity) && peer != hit.victim {
                    continue;
                }
                if let Err(error) = self.publish_blast_hit(delivery, wire, peer, center, blast, hit)
                {
                    span.record("otel.status_code", "ERROR");
                    error!(%error, "Explosion delivery failed");
                    delivery.disconnect(peer);
                    break;
                }
            }
        }
        for hit in applied
            .iter()
            .filter(|hit| hit.health > 0 && hit.criticals.fire_started.is_some())
        {
            self.publish_fire_ignition(delivery, wire, hit.victim, now);
        }
        let mut destroyed = false;
        for hit in applied
            .iter()
            .filter(|hit| hit.previous > 0 && hit.health == 0)
        {
            destroyed = true;
            self.publish_death(
                delivery,
                wire,
                hit.victim,
                blast.attacker,
                hit.previous,
                super::avatar::SHOT_ATTACK_REASON,
            );
        }
        destroyed
    }

    fn publish_blast_hit(
        &self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        center: Vec3,
        blast: &Explosion<'_>,
        hit: &BlastHit,
    ) -> Result<()> {
        let Some(viewer) = self.players.get(&peer) else {
            return Ok(());
        };
        let visible = viewer.visible_vehicles.contains(&hit.entity);
        if visible && let Some(end) = hit.stunned {
            let end = end.saturating_duration_since(self.started_at).as_secs_f64();
            wire.vehicle_properties(
                delivery,
                peer,
                hit.entity,
                [("stunInfo", WireValue::Float64(end))],
            )?;
        }
        let damage = hit.previous - hit.health;
        if damage == 0 && hit.criticals.damaged == 0 {
            return Ok(());
        }
        let source = viewer.feedback_vehicle();
        let received = source == hit.entity;
        let feedback = received || (source == blast.attacker && visible);
        if received {
            delivery.send_avatar(
                peer,
                AvatarUpdate::HitDirection {
                    yaw: blast.shot.direction.x.atan2(blast.shot.direction.z),
                    attacker: blast.attacker,
                    damage: damage as u16,
                    criticals: hit_direction_criticals(&hit.criticals, wire),
                    blocked: false,
                    explosive: true,
                    victim: hit.entity,
                },
            )?;
        }
        if hit.criticals.damaged > 0 {
            if feedback {
                delivery.send_avatar(
                    peer,
                    AvatarUpdate::BattleEvents(vec![BattleEvent::critical_hit(
                        if received { blast.attacker } else { hit.entity },
                        hit.criticals.damaged,
                        received,
                        DamageSource::Shot(blast.shot.effects),
                    )]),
                )?;
            }
            if let Some(target) = self.players.get(&hit.victim) {
                if visible && hit.criticals.tracks.contains(&Some(DeviceEvent::Broken)) {
                    wire.publish_broken_tracks(delivery, peer, hit.entity, &target.tank)?;
                }
                let events = hit.criticals.hud_events();
                if peer == hit.victim && events.iter().any(Option::is_some) {
                    let time = blast
                        .at
                        .saturating_duration_since(self.started_at)
                        .as_secs_f32();
                    wire.publish_device_damage(
                        delivery,
                        peer,
                        &target.tank,
                        events,
                        wire::DamageInfoSource::Shot(blast.attacker),
                        (blast.at, time),
                    )?;
                }
                if peer == hit.victim && !hit.criticals.injured_crew.is_empty() {
                    wire.publish_crew_damage(
                        delivery,
                        peer,
                        hit.criticals.injured_crew.iter().copied(),
                        wire::DamageInfoSource::Shot(blast.attacker),
                    )?;
                }
            }
        }
        if visible && hit.criticals.detonated {
            wire.show_ammo_bay_detonation(delivery, peer, hit.entity)?;
        }
        if visible {
            let factor =
                (i32::from(damage) * 255 / i32::from(hit.max_health.max(1))).clamp(0, 255) as u8;
            delivery.arena_vehicle_method(
                peer,
                hit.entity,
                "showDamageFromExplosion",
                vec![
                    WireValue::Int32(blast.attacker as i32),
                    WireValue::Vector3(center),
                    WireValue::UInt8(blast.shot.effects.legacy_index),
                    WireValue::Int32(i32::from(damage)),
                    WireValue::UInt8(factor),
                    WireValue::UInt8(0),
                ],
            )?;
        }
        if damage == 0 {
            return Ok(());
        }
        if visible && hit.health > 0 {
            wire.publish_vehicle_health(
                delivery,
                peer,
                hit.entity,
                (hit.previous, hit.health),
                blast.attacker,
                0,
            )?;
        }
        if hit.health > 0 && peer == hit.victim {
            wire.publish_own_health(
                delivery,
                peer,
                hit.entity,
                hit.health,
                super::avatar::SHOT_ATTACK_REASON as i8,
            )?;
        }
        if feedback {
            delivery.send_damage_feedback(
                peer,
                DamageFeedback {
                    count: 1,
                    other_vehicle: if received { blast.attacker } else { hit.entity },
                    amount: damage as u16,
                    received,
                    source: DamageSource::Shot(blast.shot.effects),
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn expire_stuns(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        now: Instant,
    ) {
        let tick = self.ticks(now);
        let mut expired = Vec::new();
        for participant in self.players.values_mut() {
            if participant.tank.expire_stun_vision(tick)
                && let Some((_, parent)) = &participant.pending_stun
            {
                participant.spotting_parent = Some(parent.clone());
            }
            if participant
                .pending_stun
                .as_ref()
                .is_some_and(|(end, _)| *end <= now || participant.tank.health <= 0)
                && let Some((_, span)) = participant.pending_stun.take()
            {
                participant.spotting_parent = Some(span.clone());
                participant
                    .track_targeting_change(Some(&span), |tank| tank.set_stun_traverse(None));
                expired.push((participant.vehicle.entity_id, span));
            }
        }
        for (entity, span) in expired {
            span.in_scope(|| {
                for (&peer, _) in self.players.iter().filter(|(_, player)| {
                    player.entered && player.visible_vehicles.contains(&entity)
                }) {
                    if let Err(error) = wire.vehicle_properties(
                        delivery,
                        peer,
                        entity,
                        [("stunInfo", WireValue::Float64(0.0))],
                    ) {
                        span.record("otel.status_code", "ERROR");
                        error!(%error, "Stun expiry delivery failed");
                        delivery.disconnect(peer);
                    }
                }
            });
        }
    }
}
