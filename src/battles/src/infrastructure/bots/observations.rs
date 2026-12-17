use super::*;
use crate::{
    application::{
        bots::{
            BotCombatEvent, BotDrownWarning, BotGunMarker, BotMinimapContact, BotOverturnStatus,
            BotOwnVehicle, BotPose, BotPoses, BotRosterEntry, BotRoundPhase, BotShells,
            BotVehicleContact,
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
            count: feedback.count,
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
            }
            | BotCombatEvent::CriticalHit {
                vehicle,
                received: true,
                ..
            } if !identified(*vehicle) => {
                *vehicle = 0;
            }
            BotCombatEvent::CriticalHit {
                vehicle,
                received: false,
                ..
            } if !identified(*vehicle) => return,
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
    pub(in super::super) fn bot_state(
        &self,
        viewer: &Participant,
        phase_ends_at_ms: Option<u64>,
    ) -> BotState {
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
            phase_ends_at_ms,
            roster: roster
                .into_iter()
                .map(|player| BotRosterEntry {
                    vehicle: player.vehicle.entity_id,
                    vehicle_type_id: player.vehicle_type_id,
                    name: player.name.clone(),
                    team: player.team,
                    ready: player.ready,
                    destroyed: player.death.is_some(),
                })
                .collect(),
            own: BotOwnVehicle {
                health: viewer.visible_health(),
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
                gun_locked: viewer.last_gun_locked,
                drown_warning: viewer.drown_warning().map(|warning| match warning {
                    DrownWarning::Caution => BotDrownWarning::Caution,
                    DrownWarning::Danger { deadline } => BotDrownWarning::Danger {
                        ends_at_ms: u64::try_from(deadline.as_millis()).unwrap_or(u64::MAX),
                    },
                }),
                overturn: match viewer.last_overturn_status {
                    OverturnStatus::Safe => BotOverturnStatus::Safe,
                    OverturnStatus::Countdown { deadline, .. } => BotOverturnStatus::Countdown {
                        ends_at_ms: (deadline * 1000.0) as u64,
                    },
                    OverturnStatus::OnSide { countdown } => BotOverturnStatus::OnSide {
                        ends_at_ms: countdown.map(|[_, deadline]| (deadline * 1000.0) as u64),
                    },
                    OverturnStatus::Blocked => BotOverturnStatus::Blocked,
                },
            },
            visible,
            minimap,
        }
    }

    pub(super) fn bot_poses(&self, viewer: &Participant, peer: &BotPeer, tick: u32) -> BotPoses {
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
        BotPoses {
            tick,
            own: viewer.bot_pose(),
            own_track_motion: peer.track_motion,
            own_engine_gear: peer.engine_gear,
            own_fixed_aim: viewer.last_fixed_aim,
            visible,
            gun_marker: viewer
                .last_gun_marker
                .filter(|_| viewer.entered && (viewer.server_marker || viewer.auto_aim.is_some()))
                .map(|(ray, _)| BotGunMarker {
                    origin: ray.origin.to_array(),
                    direction: ray.direction.to_array(),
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
            let state = self.bot_state(viewer, peer.phase_ends_at_ms);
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
                peer.send(BotEvent::Poses(self.bot_poses(viewer, peer, tick)));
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

#[cfg(test)]
mod ramming_tests;
#[cfg(test)]
mod spotting_tests;

#[cfg(test)]
mod state_tests {
    use super::*;
    use crate::infrastructure::projectile_tests::prepare_projectile_battle;
    use wot_screenplay::Actor;

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn ramming_feedback_waits_for_the_hud_and_preserves_contact_visibility_and_seat_lifetime() {
        let (id, mut battle, _) = prepare_projectile_battle(
            &[1, 2],
            Default::default(),
            Some(crate::contract::BotBehavior::Stationary),
        );
        let seat = ParticipantId::bot(22);
        let start = battle.started_at;
        let (outbox, _messages) = mpsc::channel(16);
        let mut delivery = delivery::QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
        let (mut peer, connection) = BotPeer::new(id, BotId(22), start);
        let mut driver = Actor::named("Bot driver").who_can(connection);
        let viewer = battle.players.get_mut(&seat).unwrap();
        viewer.visible_vehicles.insert(12);
        peer.state = Some(battle.bot_state(&battle.players[&seat], None));
        assert!(
            peer.state
                .as_ref()
                .unwrap()
                .visible
                .iter()
                .any(|e| e.vehicle == 12)
        );
        delivery.bots.insert(seat, peer);
        let at = |ms| start + Duration::from_millis(ms);
        let received = DamageFeedback {
            other_vehicle: 12,
            amount: 4,
            count: 1,
            received: true,
            source: DamageSource::Ramming,
        };
        for (t, identified) in [(0, false), (100, true)] {
            battle
                .ramming_feedback
                .record(&mut delivery, seat, received, at(t), identified)
                .unwrap();
        }
        battle.ramming_feedback.deliver_due(&mut delivery, at(1099));
        assert!(
            driver
                .attempts_to(|connection| connection.reliable.try_recv())
                .is_err()
        );
        battle.ramming_feedback.deliver_due(&mut delivery, at(1100));
        assert!(matches!(
            driver
                .attempts_to(|connection| connection.reliable.try_recv())
                .unwrap()
                .event,
            BotEvent::Combat {
                event: BotCombatEvent::Damage {
                    vehicle: 0,
                    count: 2,
                    damage: 8,
                    received: true,
                    reason: 2
                },
                ..
            }
        ));
        battle
            .ramming_feedback
            .record(&mut delivery, seat, received, at(2000), true)
            .unwrap();
        battle.reset_bot_controller(&mut delivery, None, seat, true);
        let (next, reattached) = BotPeer::new(id, BotId(22), start);
        delivery.bots.insert(seat, next);
        battle.ramming_feedback.deliver_due(&mut delivery, at(5000));
        let mut replacement = Actor::named("Replacement driver").who_can(reattached);
        assert!(
            replacement
                .attempts_to(|connection| connection.reliable.try_recv())
                .is_err()
        );
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn roster_readiness_and_period_timers_follow_the_native_announcements() {
        let (id, mut battle, _) = prepare_projectile_battle(
            &[1, 2],
            Default::default(),
            Some(crate::contract::BotBehavior::Stationary),
        );
        let seat = ParticipantId::bot(22);
        let other = battle
            .players
            .values_mut()
            .find(|p| p.vehicle.entity_id != 22)
            .unwrap();
        other.ready = true;
        other.departed = true;
        let other_id = other.vehicle.entity_id;
        let (outbox, _messages) = mpsc::channel(16);
        let mut delivery = delivery::QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
        let (peer, original_connection) = BotPeer::new(id, BotId(22), battle.started_at);
        delivery.bots.insert(seat, peer);
        battle.players.get_mut(&seat).unwrap().entered = true;
        battle.round.phase = RoundPhase::Loading;
        let state = battle.bot_state(
            &battle.players[&seat],
            delivery.bots[&seat].phase_ends_at_ms,
        );
        assert!(
            state
                .roster
                .iter()
                .any(|row| row.vehicle == other_id && row.ready)
        );
        assert_eq!(state.phase_ends_at_ms, None);
        for (phase, remaining) in [(RoundPhase::Countdown, 5), (RoundPhase::Battle, 200)] {
            let previous = battle.round.phase;
            battle.round.phase = phase;
            let now = battle.started_at + TICK * 5 + Duration::from_millis(7);
            battle.round.deadline = now + Duration::from_secs(remaining);
            battle.publish_period(&mut delivery, id, now, previous);
            let expected = 5 * TICK.as_millis() as u64 + remaining * 1000;
            assert_eq!(delivery.bots[&seat].phase_ends_at_ms, Some(expected));
            battle.round.deadline += Duration::from_secs(1);
            let state = battle.bot_state(
                &battle.players[&seat],
                delivery.bots[&seat].phase_ends_at_ms,
            );
            assert_eq!(state.phase_ends_at_ms, Some(expected));
        }
        let reattached_at = battle.started_at + TICK * 5 + Duration::from_millis(18);
        battle.round.deadline = reattached_at + Duration::from_secs(12);
        let mut simulation = BattleSimulation {
            active: [(id, battle)].into(),
            engagements: Default::default(),
            wire: None,
        };
        drop(original_connection);
        let connection = simulation
            .attach_bot(&mut delivery, id, BotId(22), reattached_at)
            .unwrap();
        let mut driver = Actor::named("Reattached driver").who_can(connection);
        let BotEvent::Snapshot(snapshot) = driver
            .attempts_to(|connection| connection.reliable.try_recv())
            .unwrap()
            .event
        else {
            panic!("expected a snapshot on attachment");
        };
        let reattached_end = 5 * TICK.as_millis() as u64 + 12_000;
        assert_eq!(snapshot.state.phase_ends_at_ms, Some(reattached_end));
        let battle = simulation.active.get_mut(&id).unwrap();
        battle.round.phase = RoundPhase::Finished;
        battle.publish_period(
            &mut delivery,
            id,
            battle.started_at + TICK * 6,
            RoundPhase::Battle,
        );
        assert!(
            battle
                .bot_state(
                    &battle.players[&seat],
                    delivery.bots[&seat].phase_ends_at_ms
                )
                .phase_ends_at_ms
                .is_none()
        );
    }
}
