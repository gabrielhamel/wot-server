use super::*;
use crate::{
    application::{
        bots::{
            BotCombatEvent, BotGunMarker, BotMinimapContact, BotOverturnStatus, BotOwnVehicle,
            BotPose, BotPoses, BotRosterEntry, BotRoundPhase, BotShells, BotVehicleContact,
        },
        feedback::{DamageFeedback, DamageSource},
    },
    domain::devices::{ENGINE_AND_FUEL, TRACKS},
};

impl From<DamageFeedback> for BotCombatEvent {
    fn from(feedback: DamageFeedback) -> Self {
        Self::Damage {
            vehicle: feedback.other_vehicle,
            damage: feedback.amount,
            received: feedback.received,
            reason: match feedback.source {
                DamageSource::Shot(_) => 0,
                DamageSource::Fire => 1,
                DamageSource::Ramming => 2,
            },
        }
    }
}

impl BotPeer {
    pub(in super::super) fn send_scenery(
        &mut self,
        tick: u32,
        fragments: Vec<crate::application::bots::BotDestroyedFragment>,
    ) {
        let span = tracing::info_span!(
            "battles.bot.scenery",
            ddd.bounded_context.name = "battles",
            input.battle.id = self.battle,
            input.entity_id = self.bot.0,
            input.arena.tick = tick,
            output.scenery.fragments.count = fragments.len(),
        );
        span.in_scope(|| self.send(BotEvent::SceneryChanged { tick, fragments }));
    }

    pub(in super::super) fn send_combat(&mut self, mut event: BotCombatEvent) {
        let identified = |vehicle| {
            vehicle == self.bot.0
                || self.state.as_ref().is_some_and(|state| {
                    state
                        .visible
                        .iter()
                        .any(|contact| contact.vehicle == vehicle)
                })
        };
        match &mut event {
            BotCombatEvent::HealthChanged { attacker, .. }
            | BotCombatEvent::DeviceChanged { attacker, .. }
            | BotCombatEvent::HitDirection { attacker, .. } => {
                *attacker = attacker.filter(|&vehicle| identified(vehicle));
            }
            BotCombatEvent::Damage {
                vehicle,
                received: true,
                ..
            } if !identified(*vehicle) => {
                *vehicle = 0;
            }
            _ => {}
        }
        self.send(BotEvent::Combat {
            tick: self.tick(Instant::now()),
            event,
        });
    }
}

impl Participant {
    fn bot_contact(&self) -> BotVehicleContact {
        BotVehicleContact {
            appearance: self.appearance,
            vehicle: self.vehicle.entity_id,
            health: self.visible_health(),
            broken_tracks: TRACKS.map(|track| self.tank.condition.disabled(track)),
            on_fire: self.active_fire.is_some(),
        }
    }

    fn bot_pose(&self) -> BotPose {
        let [roll, pitch, yaw] = self.vehicle.direction.to_array();
        let [gun_yaw, gun_pitch] = self.tank.public_gun_angles();
        BotPose {
            vehicle: self.vehicle.entity_id,
            position: self.vehicle.position.to_array(),
            roll,
            pitch,
            yaw,
            gun_yaw,
            gun_pitch,
        }
    }
}

impl Battle {
    pub(super) fn bot_state(&self, viewer: &Participant) -> BotState {
        let entity = viewer.vehicle.entity_id;
        let deadline_ms = |deadline: Instant| {
            u64::try_from(
                deadline
                    .saturating_duration_since(self.started_at)
                    .as_millis(),
            )
            .unwrap_or(u64::MAX)
        };
        let mut roster = self.players.values().collect::<Vec<_>>();
        roster.sort_unstable_by_key(|player| player.roster_row);
        let visible = roster
            .iter()
            .filter(|player| {
                player.vehicle.entity_id != entity
                    && viewer.visible_vehicles.contains(&player.vehicle.entity_id)
            })
            .map(|player| player.bot_contact())
            .collect();
        let mut minimap = viewer
            .minimap_positions
            .iter()
            .filter(|(id, _)| !viewer.visible_vehicles.contains(id))
            .map(|(&vehicle, contact)| BotMinimapContact {
                vehicle,
                x_metres: contact.position[0],
                z_metres: contact.position[1],
                health: contact.health,
            })
            .collect::<Vec<_>>();
        minimap.sort_unstable_by_key(|contact| contact.vehicle);
        let [selected_shell, queued_shell] = viewer.tank.shell_settings();
        let contact = viewer.bot_contact();
        BotState {
            phase: match self.round.phase {
                RoundPhase::Loading => BotRoundPhase::Loading,
                RoundPhase::Countdown => BotRoundPhase::Countdown,
                RoundPhase::Battle => BotRoundPhase::Active,
                RoundPhase::Finished => BotRoundPhase::Finished,
            },
            phase_ends_at_ms: deadline_ms(self.round.deadline),
            roster: roster
                .into_iter()
                .map(|player| BotRosterEntry {
                    vehicle: player.vehicle.entity_id,
                    vehicle_type_id: player.vehicle_type_id,
                    name: player.name.clone(),
                    team: player.team,
                    observer: player.observer,
                    ready: player.ready && !player.departed,
                })
                .collect(),
            own: BotOwnVehicle {
                health: viewer.tank.health,
                max_health: viewer.tank.max_health,
                shells: viewer
                    .tank
                    .rounds()
                    .map(|(shell, remaining, loaded)| BotShells {
                        shell,
                        remaining,
                        loaded,
                    })
                    .collect(),
                selected_shell,
                queued_shell,
                reload_ends_at_ms: viewer
                    .tank
                    .reload_timers()
                    .map(|timer| timer.map(|timer| deadline_ms(timer.deadline))),
                broken_tracks: contact.broken_tracks,
                device_repairs_end_at_ms: [
                    TRACKS[0],
                    TRACKS[1],
                    ENGINE_AND_FUEL[0],
                    ENGINE_AND_FUEL[1],
                ]
                .map(|device| {
                    viewer
                        .tank
                        .condition
                        .repair(device)
                        .map(|(_, end)| deadline_ms(end))
                }),
                on_fire: contact.on_fire,
                stunned: viewer.pending_stun.is_some(),
                overturn: match viewer.tank.recovery.status {
                    OverturnStatus::Safe => BotOverturnStatus::Safe,
                    OverturnStatus::Countdown { deadline, .. } => BotOverturnStatus::Countdown {
                        ends_at_ms: (deadline * 1000.0) as u64,
                    },
                    OverturnStatus::Blocked => BotOverturnStatus::Blocked,
                },
            },
            visible,
            minimap,
        }
    }

    pub(super) fn bot_poses(&self, viewer: &Participant, tick: u32) -> BotPoses {
        let mut visible = self
            .players
            .values()
            .filter(|target| {
                target.vehicle.entity_id != viewer.vehicle.entity_id
                    && viewer.visible_vehicles.contains(&target.vehicle.entity_id)
            })
            .map(Participant::bot_pose)
            .collect::<Vec<_>>();
        visible.sort_unstable_by_key(|pose| pose.vehicle);
        let (own_engine_gear, rpm) = viewer.tank.engine_audio();
        let (own_track_speeds_mps, own_engine_relative_rpm) = wire::public_track_speeds_and_rpm(
            viewer.vehicle.direction,
            viewer.tank.track_speeds(),
            rpm,
        );
        BotPoses {
            tick,
            own: viewer.bot_pose(),
            own_track_speeds_mps,
            own_engine_gear,
            own_engine_relative_rpm,
            own_fixed_aim: viewer.tank.fixed_aim(),
            visible,
            gun_marker: viewer
                .last_gun_marker
                .filter(|_| viewer.entered && (viewer.server_marker || viewer.auto_aim.is_some()))
                .zip(viewer.tank.base_dispersion_angle())
                .map(|(ray, dispersion_radians)| BotGunMarker {
                    origin: ray.origin.to_array(),
                    direction: ray.direction.to_array(),
                    projectile_speed: ray.speed,
                    dispersion_radians,
                }),
        }
    }

    pub(in super::super) fn publish_bot_observations(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: Option<&ArenaWire>,
        now: Instant,
        movement: &[(u32, Span)],
    ) {
        let tick = self.ticks(now);
        if let Some(result) = self.round.outcome() {
            let parent = self.finish_span.clone().unwrap_or_else(Span::current);
            parent.in_scope(|| self.finish_bots(delivery, wire, now, result));
            return;
        }
        for (&id, viewer) in self
            .players
            .iter()
            .filter(|(_, player)| player.entry.is_none() && player.entered)
        {
            let Some(peer) = delivery.bot(id).filter(|peer| !peer.closed()) else {
                continue;
            };
            let state = self.bot_state(viewer);
            let span = movement
                .iter()
                .find(|(entity, _)| *entity == viewer.vehicle.entity_id)
                .map(|(_, parent)| parent)
                .or(viewer.pending_reload.as_ref())
                .unwrap_or(&Span::none())
                .clone();
            span.in_scope(|| {
                self.publish_visible_scenery(viewer, peer, tick, None);
                if peer.state.as_ref() != Some(&state) {
                    peer.state = Some(state.clone());
                    peer.send(BotEvent::State {
                        tick,
                        state: Box::new(state),
                    });
                }
                peer.send(BotEvent::Poses(self.bot_poses(viewer, tick)));
            });
        }
    }

    pub(in super::super) fn finish_bots(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: Option<&ArenaWire>,
        now: Instant,
        outcome: RoundOutcome,
    ) {
        let (winner_team, reason) = wire::round_outcome_fields(outcome);
        let tick = self.ticks(now);
        let bots: Vec<_> = self
            .players
            .iter()
            .filter(|(_, player)| player.entry.is_none() && player.entered)
            .map(|(&id, _)| id)
            .collect();
        for id in bots {
            if let Some(peer) = delivery.bot(id) {
                peer.send(BotEvent::BattleEnded {
                    tick,
                    winner_team,
                    reason,
                });
            }
            delivery.close_bot(id);
            self.reset_bot_controller(delivery, wire, id, false);
        }
    }
}

#[cfg(test)]
mod scenery_tests;
