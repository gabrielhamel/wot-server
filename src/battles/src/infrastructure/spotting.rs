mod feedback;

use super::*;
use crate::domain::parameters::SpottingSystem;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct MinimapContact {
    row: usize,
    pub(super) position: [i16; 2],
    pub(super) health: i16,
}

pub(super) fn minimap_position(point: Vec3) -> [i16; 2] {
    [point.x, point.z].map(|coordinate| coordinate.round().clamp(-32767.0, 32767.0) as i16)
}

impl Battle {
    #[tracing::instrument(name = "battles.spectator_focus", skip_all, fields(
        ddd.bounded_context.name = "battles", input.participant.id = peer.0,
        input.spectator.target_id = vehicle, input.spectator.reason = reason,
        output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
    ))]
    pub(super) fn spectate(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        vehicle: u32,
        reason: &'static str,
    ) -> &'static str {
        let span = tracing::Span::current();
        let Some(viewer) = self
            .players
            .get(&peer)
            .filter(|player| player.entered && (player.observer || player.tank.health <= 0))
        else {
            span.record("output.outcome", "spectator_unavailable");
            return "spectator_unavailable";
        };
        let own = viewer.vehicle.entity_id;
        let target = if vehicle == 0 { own } else { vehicle };
        let Some((&target_peer, player)) = self.players.iter().find(|(_, player)| {
            player.vehicle.entity_id == target
                && (target == own || self.can_spectate(viewer, player))
        }) else {
            span.record("output.outcome", "spectator_target_unavailable");
            return "spectator_target_unavailable";
        };
        let (visible, minimap) = self.project_viewpoint(
            viewer,
            player,
            if viewer.spectating == Some(target) {
                viewer.draw_origin(player)
            } else {
                player.tank.position
            },
        );
        let next = (target != own).then_some(target);
        let target_changed = next != viewer.spectating;
        let mut fire_roots = viewer.fire_roots.clone();
        let result = (|| -> Result<()> {
            self.publish_entering_vehicles(
                delivery,
                wire,
                peer,
                viewer,
                &visible,
                &mut fire_roots,
            )?;
            if target_changed {
                wire.reset_observer_camera(delivery, peer, viewer)?;
            }
            wire.bind_spectator(
                delivery,
                peer,
                viewer,
                (target_peer, player),
                self.started_at,
            )?;
            self.publish_leaving_vehicles(delivery, wire, peer, viewer, &visible, &mut fire_roots)?;
            self.publish_minimap(delivery, wire, peer, viewer, &visible, &minimap)
        })();
        if let Err(error) = result {
            span.record("otel.status_code", "ERROR");
            span.record("output.outcome", "delivery_failed");
            error!(%error, "Could not switch spectator viewpoint");
            delivery.disconnect(peer);
            return "delivery_failed";
        }
        let parked_hud = (target_changed && player.departed && next.is_some())
            .then(|| wire::ParkedHud::capture(player));
        if let Some(viewer) = self.players.get_mut(&peer) {
            viewer.visible_vehicles = visible;
            viewer.minimap_positions = minimap;
            viewer.fire_roots = fire_roots;
            viewer.spectating = next;
            viewer.detached_camera = None;
            if target_changed {
                if viewer.observer {
                    self.ramming_feedback.clear(peer);
                }
                viewer.parked_hud = parked_hud;
                viewer.observer_fpv = false;
            }
        }
        span.record("output.outcome", "spectating");
        "spectating"
    }

    pub(super) fn focus_living_ally(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        reason: &'static str,
    ) {
        let Some(viewer) = self.players.get(&peer) else {
            return;
        };
        let target = self
            .players
            .values()
            .filter(|player| player.team == viewer.team && self.can_spectate(viewer, player))
            .min_by_key(|player| {
                (
                    player.departed,
                    !player.entered && player.entry.is_some(),
                    !player.ready,
                    player.roster_row,
                )
            })
            .map(|player| player.vehicle.entity_id)
            .unwrap_or(viewer.vehicle.entity_id);
        self.spectate(delivery, wire, peer, target, reason);
    }

    pub(super) fn refocus_followers(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        vehicle: u32,
        reason: &'static str,
    ) {
        let followers: Vec<_> = self
            .players
            .iter()
            .filter(|(_, player)| player.entered && player.spectating == Some(vehicle))
            .map(|(&peer, _)| peer)
            .collect();
        for peer in followers {
            self.focus_living_ally(delivery, wire, peer, reason);
        }
    }

    fn can_spectate(&self, viewer: &Participant, target: &Participant) -> bool {
        !target.observer
            && target.tank.health > 0
            && (viewer.observer || viewer.team == target.team)
    }

    pub(super) fn viewpoint<'a>(&'a self, viewer: &'a Participant) -> &'a Participant {
        viewer
            .spectating
            .and_then(|id| {
                self.players.values().find(|target| {
                    target.vehicle.entity_id == id && self.can_spectate(viewer, target)
                })
            })
            .unwrap_or(viewer)
    }

    pub(super) fn project_visibility(
        &self,
        viewer: &Participant,
    ) -> (HashSet<u32>, HashMap<u32, MinimapContact>) {
        let viewpoint = self.viewpoint(viewer);
        self.project_viewpoint(viewer, viewpoint, viewer.draw_origin(viewpoint))
    }

    fn project_viewpoint(
        &self,
        viewer: &Participant,
        viewpoint: &Participant,
        draw_origin: Vec3,
    ) -> (HashSet<u32>, HashMap<u32, MinimapContact>) {
        let everyone_visible = self.parameters.spotting_system == SpottingSystem::EveryoneVisible;
        let own = viewer.vehicle.entity_id;
        let origin = viewpoint.vehicle.entity_id;
        let visible: HashSet<_> = self
            .players
            .values()
            .filter(|target| {
                let id = target.vehicle.entity_id;
                if id == own || id == origin || target.observer {
                    return id == own || id == origin;
                }
                if everyone_visible {
                    return target.entered || target.entry.is_none() || target.departed;
                }
                draw_origin.distance_squared(target.tank.position)
                    <= self.parameters.spotting_draw_metres.powi(2)
                    && (viewpoint.observer
                        || (target.team == viewpoint.team && self.spotting.linked(origin, id))
                        || self.spotting.knows_vehicle(origin, id)
                        || (target.tank.health <= 0 && target.has_combat_vehicle()))
            })
            .map(|target| target.vehicle.entity_id)
            .collect();
        let mut minimap = HashMap::new();
        for target in self
            .players
            .values()
            // Visible entities already provide minimap positions and health.
            .filter(|target| {
                !everyone_visible
                    && target.vehicle.entity_id != origin
                    && !target.observer
                    && target.tank.health > 0
            })
        {
            let id = target.vehicle.entity_id;
            let allied = target.team == viewpoint.team;
            let linked = self.spotting.linked(origin, id);
            let spotted = self.spotting.knows_vehicle(origin, id);
            if allied && !linked && !spotted && !viewpoint.observer {
                if let Some(&last_position) = viewpoint.minimap_positions.get(&id) {
                    minimap.insert(id, last_position);
                }
            } else if viewpoint.observer || linked || spotted {
                minimap.insert(
                    id,
                    MinimapContact {
                        row: target.roster_row,
                        position: minimap_position(target.vehicle.position),
                        health: target.tank.health,
                    },
                );
            }
        }
        (visible, minimap)
    }

    fn publish_minimap(
        &self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        viewer: &Participant,
        visible: &HashSet<u32>,
        minimap: &HashMap<u32, MinimapContact>,
    ) -> Result<()> {
        for (&id, contact) in minimap {
            if visible.contains(&id) {
                continue;
            }
            let previous = viewer.minimap_positions.get(&id);
            let just_left = viewer.visible_vehicles.contains(&id);
            if just_left || previous.is_none_or(|last| last.position != contact.position) {
                wire.roster_position(
                    delivery,
                    peer,
                    self.roster_count,
                    contact.row,
                    contact.position,
                )?;
            }
            if just_left || previous.is_none_or(|last| last.health != contact.health) {
                delivery.send_avatar(
                    peer,
                    AvatarUpdate::ContactHealth {
                        vehicle: id,
                        health: contact.health,
                    },
                )?;
            }
        }
        for (&id, contact) in &viewer.minimap_positions {
            if !minimap.contains_key(&id) {
                wire.roster_position(
                    delivery,
                    peer,
                    self.roster_count,
                    contact.row,
                    [i16::MIN; 2],
                )?;
            }
        }
        Ok(())
    }

    fn publish_leaving_vehicles(
        &self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        viewer: &Participant,
        visible: &HashSet<u32>,
        fire_roots: &mut HashSet<usize>,
    ) -> Result<()> {
        for &id in viewer.visible_vehicles.difference(visible) {
            if let Some(target) = self
                .players
                .values()
                .find(|player| player.vehicle.entity_id == id)
                && fire_roots.remove(&target.roster_row)
            {
                wire.unlink_remote_fire(delivery, peer, target.roster_row)?;
            }
            delivery.send_arena_element(peer, LeaveArenaEntity { entity_id: id })?;
        }
        Ok(())
    }

    fn publish_entering_vehicles(
        &self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        viewer: &Participant,
        visible: &HashSet<u32>,
        fire_roots: &mut HashSet<usize>,
    ) -> Result<()> {
        for target in self.players.values().filter(|player| {
            let id = player.vehicle.entity_id;
            visible.contains(&id) && !viewer.visible_vehicles.contains(&id)
        }) {
            wire.publish_visible_vehicle(delivery, peer, target, self.started_at)?;
            if let Some(fire) = &target.active_fire {
                wire.publish_fire_start(
                    delivery,
                    peer,
                    target.roster_row,
                    false,
                    fire,
                    Some(target.vehicle.entity_id),
                )?;
                fire_roots.insert(target.roster_row);
            }
        }
        Ok(())
    }

    pub(super) fn advance_spotting(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        now: Instant,
        movement: &[(u32, tracing::Span)],
    ) {
        let tick = self.ticks(now);
        let mut combatants = Vec::new();
        let mut causes: Vec<_> = movement.iter().map(|(_, span)| span.clone()).collect();
        for player in self.players.values_mut() {
            if let Some(parent) = player.camera_spotting_parent.take() {
                causes.push(parent);
            }
            if player.observer
                || player.tank.health <= 0
                || (!player.entered && player.entry.is_some() && !player.departed)
            {
                continue;
            }
            let pose = (player.vehicle.position, player.vehicle.direction);
            let moving = player
                .last_spotting_pose
                .replace(pose)
                .is_some_and(|previous| previous != pose);
            player
                .last_view_range
                .get_or_insert(player.tank.view_range() as u16);
            player.tank.advance_spotting_effects(moving, now);
            let fresh_shot = player.spotting_shot.is_some();
            if let Some(shot) = player.spotting_shot.take() {
                causes.push(shot);
            }
            combatants.push(player.tank.spotting_state(
                player.vehicle.entity_id,
                player.team,
                moving,
                fresh_shot,
                now,
            ));
        }
        let span = tracing::info_span!(parent: causes.first().unwrap_or(&tracing::Span::none()),
            "battles.spotting", ddd.bounded_context.name = "battles",
            input.battle.id = battle_id, input.arena.tick = tick, input.vehicles.count = combatants.len(),
            input.battle.spotting_system = self.parameters.spotting_system.name(),
            input.spotting.fresh_shooters = combatants.iter().filter(|vehicle| vehicle.fresh_shot).count(),
            output.pairs.count = tracing::field::Empty, output.rays.count = tracing::field::Empty,
            output.first_detections.count = tracing::field::Empty, output.detections.count = tracing::field::Empty,
            output.radio_links.count = tracing::field::Empty, output.vehicles.entered = tracing::field::Empty,
            output.vehicles.left = tracing::field::Empty, output.alerts.count = tracing::field::Empty, output.view_range_updates.count = tracing::field::Empty,
            otel.status_code = tracing::field::Empty);
        for cause in causes.iter().skip(1) {
            span.follows_from(cause.id());
        }
        span.in_scope(|| {
            let changes = self.spotting.update(
                &self.parameters,
                tick,
                &combatants,
                |observer, target, origin, end| {
                    let ray = end - origin;
                    let distance = ray.length();
                    if !distance.is_finite() {
                        return None;
                    }
                    if distance <= f32::EPSILON {
                        return Some(0.0);
                    }
                    let direction = ray / distance;
                    if self
                        .ground
                        .blocks_sight(origin, direction, distance)
                        || self.obstacles.blocks_sight(origin, direction, distance)
                    {
                        None
                    } else {
                        Some(self.obstacles.foliage_cover(
                            &self.parameters,
                            observer.position,
                            target.foliage_after_shot.map(|factor| (target.position, factor)),
                            origin,
                            direction,
                            distance,
                        ))
                    }
                },
            );
            span.record("output.first_detections.count", changes.first_detections.len());
            span.record("output.detections.count", changes.detections.len());
            span.record("output.pairs.count", changes.checked_pairs);
            span.record("output.rays.count", changes.vision_rays);
            span.record("output.radio_links.count", changes.radio_links);
            self.pending_spotting_alerts.retain(|entity, _| {
                combatants.iter().any(|combatant| combatant.entity == *entity)
                    && !changes.went_dark.contains(entity)
            });
            for entity in changes.newly_spotted {
                self.pending_spotting_alerts.insert(entity, span.clone());
            }
            for entity in changes.suppressed_alerts {
                self.pending_spotting_alerts.remove(&entity);
            }
            let mut range_updates = 0;
            for (&peer, player) in &mut self.players {
                if changes.alerts.contains(&player.vehicle.entity_id) {
                    player.tank.receive_sixth_sense(now);
                }
                if player.tank.health <= 0 || !player.entered || player.observer { continue }
                let range = player.tank.view_range() as u16;
                if player.last_view_range.replace(range) != Some(range) {
                    if let Err(error) = wire.publish_view_range(delivery, peer, &player.tank, true) {
                        span.record("otel.status_code","ERROR");
                        error!(%error, "Could not publish changed view range");
                        delivery.disconnect(peer);
                    } else { range_updates += 1; }
                }
            }
            span.record("output.view_range_updates.count", range_updates);
            let alerts_due: HashMap<_, _> = changes.alerts.into_iter().filter_map(|entity| {
                self.pending_spotting_alerts.remove(&entity).map(|parent| (entity, parent))
            }).collect();
            let mut entered = 0;
            let mut left = 0;
            let mut alerts = 0;
            let mut projections = Vec::new();
            for (&peer, viewer) in self.players.iter().filter(|(_, player)| player.entered) {
                let own = viewer.vehicle.entity_id;
                let viewpoint = self.viewpoint(viewer);
                let (visible, minimap) = self.project_viewpoint(viewer, viewpoint, viewer.draw_origin(viewpoint));
                let mut fire_roots = viewer.fire_roots.clone();
                let result = (|| -> Result<Option<wire::ParkedHud>> {
                    self.publish_minimap(delivery, wire, peer, viewer, &visible, &minimap)?;
                    self.publish_leaving_vehicles(delivery, wire, peer, viewer, &visible, &mut fire_roots)?;
                    self.publish_entering_vehicles(delivery, wire, peer, viewer, &visible, &mut fire_roots)?;
                    entered += visible.difference(&viewer.visible_vehicles).count();
                    left += viewer.visible_vehicles.difference(&visible).count();
                    let seat = viewer.feedback_vehicle();
                    let events: Vec<_> = changes.first_detections.iter()
                        .filter(|(source, _)| *source == seat)
                        .map(|&(_, target)| avatar::BattleEvent::detection(target, true))
                        .chain(changes.detections.iter()
                            .filter(|(source, _)| *source == seat)
                            .map(|&(_, target)| avatar::BattleEvent::detection(target, false)))
                        .collect();
                    if !events.is_empty() {
                        delivery.send_avatar(peer, AvatarUpdate::BattleEvents(events))?;
                    }
                    let subject = viewer.spectating.unwrap_or(own);
                    if let Some(parent) = alerts_due.get(&subject) {
                        let alert = tracing::info_span!(parent: parent, "battles.sixth_sense",
                            ddd.bounded_context.name = "battles", input.battle.id = battle_id,
                            input.entity_id = subject, input.arena.tick = tick,
                            output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty);
                        alert.in_scope(|| {
                            delivery.bot_combat(peer, crate::application::bots::BotCombatEvent::SixthSense);
                            let result = wire.publish_sixth_sense(delivery, peer, viewer.spectating.is_some());
                            if let Err(error) = &result {
                                alert.record("otel.status_code", "ERROR");
                                alert.record("output.outcome", "delivery_failed");
                                error!(%error, "Could not publish Sixth Sense");
                            } else {
                                alert.record("output.outcome", "enqueued");
                            }
                            result
                        })?;
                        alerts += 1;
                    }
                    if viewpoint.departed && let Some(previous) = &viewer.parked_hud {
                        let current = wire::ParkedHud::capture(viewpoint);
                        if &current != previous {
                            let time = now.saturating_duration_since(self.started_at).as_secs_f32();
                            current.publish_changes((previous, wire::DamageInfoSource::Shot(0)), wire, delivery, peer, viewpoint, (now, time))?;
                            return Ok(Some(current));
                        }
                    }
                    Ok(None)
                })();
                match result {
                    Ok(parked) => projections.push((peer, visible, minimap, fire_roots, parked)),
                    Err(error) => {
                        span.record("otel.status_code", "ERROR");
                        error!(%error, "Could not publish spotting state");
                        delivery.disconnect(peer);
                    }
                }
            }
            for (peer, visible, minimap, fire_roots, parked) in projections {
                if let Some(player) = self.players.get_mut(&peer) {
                    player.visible_vehicles = visible;
                    player.minimap_positions = minimap;
                    player.fire_roots = fire_roots;
                    if let Some(current) = parked {
                        player.parked_hud = Some(current);
                    }
                }
            }
            span.record("output.vehicles.entered", entered);
            span.record("output.vehicles.left", left);
            span.record("output.alerts.count", alerts);
            self.refresh_auto_aim(delivery, battle_id, now);
        });
    }
}
