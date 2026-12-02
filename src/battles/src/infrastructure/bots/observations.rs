use super::*;
use crate::{
    application::{
        bots::{
            BotCombatEvent, BotGunMarker, BotMinimapContact, BotOverturnStatus, BotOwnVehicle,
            BotPose, BotPoses, BotRosterEntry, BotRoundPhase, BotShells, BotShotOption,
            BotVehicleContact,
        },
        feedback::{DamageFeedback, DamageSource},
    },
    domain::{
        armor::InspectionPose,
        devices::{ENGINE_AND_FUEL, TRACKS},
    },
};
use opentelemetry::{Context as TraceContext, trace::TraceContextExt};
use tracing_opentelemetry::OpenTelemetrySpanExt;

#[derive(Default)]
pub(super) struct Inspection {
    target: Option<u32>,
    request: Option<Span>,
    cached: Option<(InspectionPose, Vec<BotShotOption>)>,
}

impl Inspection {
    pub(super) fn select(
        &mut self,
        entity: u32,
        visible_enemy: bool,
        request: &Span,
    ) -> &'static str {
        let target = (entity != 0 && visible_enemy).then_some(entity);
        if self.target != target {
            self.cached = None;
        }
        self.target = target;
        self.request = target.map(|_| request.clone());
        if entity == 0 || visible_enemy {
            "accepted"
        } else {
            "target_unavailable"
        }
    }

    fn observe(&mut self, viewer: &Participant, target: &Participant, pose: &mut BotPose) {
        let geometry = InspectionPose::new(&viewer.tank, &target.tank);
        if self
            .cached
            .as_ref()
            .is_none_or(|(previous, _)| *previous != geometry)
        {
            let span = tracing::info_span!(
                "battles.bot.inspect_armor",
                ddd.bounded_context.name = "battles",
                input.entity_id = viewer.vehicle.entity_id,
                input.target.entity_id = pose.vehicle,
                output.shot_options.count = tracing::field::Empty
            );
            let options = span.in_scope(|| {
                target
                    .impact_armor
                    .inspect(&viewer.tank, &target.tank, geometry)
                    .into_iter()
                    .map(|option| BotShotOption {
                        point: option.point.to_array(),
                        shell: option.shell,
                        track: option.track,
                        hull: option.hull,
                        penetration_chance: option.penetration_chance,
                        covered_penetration_chance: option.covered_penetration_chance,
                    })
                    .collect::<Vec<_>>()
            });
            span.record("output.shot_options.count", options.len());
            self.cached = Some((geometry, options));
        }
        if let Some((_, options)) = &self.cached {
            pose.shot_options_evaluated = true;
            pose.shot_options.clone_from(options);
        }
    }
}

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
    fn send_changed_scenery(&mut self, scenery: &obstacles::Scenery, tick: u32) {
        // A newly attached seat catches up over multiple reliable, bounded messages.
        const MAX_FRAGMENTS_PER_UPDATE: usize = 128;
        let mut changes = scenery
            .changed_fragments(self.scenery_revision)
            .take(MAX_FRAGMENTS_PER_UPDATE)
            .peekable();
        let Some((_, _, first_cause)) = changes.peek() else {
            return;
        };
        let parent = first_cause.cloned();
        let span = tracing::info_span!(
            "battles.bot.scenery",
            ddd.bounded_context.name = "battles",
            input.battle.id = self.battle,
            input.entity_id = self.bot.0,
            input.arena.tick = tick,
            output.scenery.fragments.count = tracing::field::Empty
        );
        if let Some(parent) = &parent {
            let _ = span.set_parent(TraceContext::new().with_remote_span_context(parent.clone()));
        }
        let mut fragments = Vec::new();
        for (revision, part, cause) in changes {
            if let Some(cause) = cause
                && Some(cause) != parent.as_ref()
            {
                span.add_link(cause.clone());
            }
            fragments.push(part);
            self.scenery_revision = revision;
        }
        span.record("output.scenery.fragments.count", fragments.len());
        span.in_scope(|| self.send(BotEvent::SceneryChanged { tick, fragments }));
    }

    pub(in super::super) fn send_combat(&mut self, event: BotCombatEvent) {
        self.send(BotEvent::Combat {
            tick: self.tick(Instant::now()),
            event,
        });
    }
}

impl Participant {
    fn bot_contact(&self) -> BotVehicleContact {
        BotVehicleContact {
            vehicle: self.vehicle.entity_id,
            health: self.tank.health,
            broken_tracks: TRACKS.map(|track| self.tank.condition.disabled(track)),
            on_fire: self.active_fire.is_some(),
        }
    }

    fn bot_pose(&self) -> BotPose {
        let [roll, pitch, yaw] = self.vehicle.direction.to_array();
        let [gun_yaw, gun_pitch] = self.tank.gun_angles();
        BotPose {
            track_half_width: self
                .tank
                .performance
                .as_ref()
                .map_or(0.0, |p| p.mobility.track_half_width),
            vehicle: self.vehicle.entity_id,
            position: self.vehicle.position.to_array(),
            roll,
            pitch,
            yaw,
            gun_yaw,
            gun_pitch,
            shot_options: Vec::new(),
            shot_options_evaluated: false,
            aim_points: [1, 2].map(|part| {
                let mounted = self.tank.performance.as_ref()?.armor.get(part)?.as_ref()?;
                let [min, max] = mounted.mesh.bounds;
                let (position, rotation) = self.tank.armor_pose(part, mounted.offset);
                Some((position + rotation * ((min + max) * 0.5)).to_array())
            }),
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
                health: contact.health,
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

    pub(super) fn bot_poses(
        &self,
        viewer: &Participant,
        tick: u32,
        inspection: &mut Inspection,
    ) -> BotPoses {
        let mut visible = self
            .players
            .values()
            .filter(|target| {
                target.vehicle.entity_id != viewer.vehicle.entity_id
                    && viewer.visible_vehicles.contains(&target.vehicle.entity_id)
            })
            .map(|target| {
                let mut pose = target.bot_pose();
                if inspection.target == Some(pose.vehicle)
                    && target.team != viewer.team
                    && viewer.tank.health > 0
                    && target.tank.health > 0
                    && !target.observer
                    && !target.departed
                {
                    inspection.observe(viewer, target, &mut pose);
                }
                pose
            })
            .collect::<Vec<_>>();
        visible.sort_unstable_by_key(|pose| pose.vehicle);
        let (own_engine_gear, own_engine_relative_rpm) = viewer.tank.engine_audio();
        let (own_speed_mps, own_turn_radians_per_second) = self
            .physics
            .bot_motion(ParticipantId::bot(viewer.vehicle.entity_id))
            .unwrap_or_default();
        BotPoses {
            own_speed_mps,
            own_turn_radians_per_second,
            own_tipped: viewer.tank.is_tipped(),
            own_shot_origin: viewer.tank.gun_ray().origin.to_array(),
            tick,
            own: viewer.bot_pose(),
            own_track_speeds_mps: viewer.tank.track_speeds(),
            own_engine_gear,
            own_engine_relative_rpm,
            own_fixed_aim: viewer.tank.fixed_aim(),
            visible,
            gun_marker: viewer
                .last_gun_marker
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
            self.obstacles.finish_observations();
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
                peer.send_changed_scenery(&self.obstacles, tick);
                if peer.state.as_ref() != Some(&state) {
                    peer.state = Some(state.clone());
                    peer.send(BotEvent::State {
                        tick,
                        state: Box::new(state),
                    });
                }
                let parent = peer.inspection.request.take().unwrap_or_else(Span::current);
                parent.in_scope(|| {
                    let poses = self.bot_poses(viewer, tick, &mut peer.inspection);
                    peer.send(BotEvent::Poses(poses));
                });
            });
        }
        self.obstacles.finish_observations();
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
mod tests {
    use super::*;
    use crate::application::bots::{BotFragmentHealth, BotSceneryObject};
    use opentelemetry::trace::TracerProvider;
    use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
    use tracing_subscriber::prelude::*;
    use wot_resources::maps::collision::{Fragment, Object};

    #[test]
    fn late_seat_receives_bounded_batches_without_replaying_superseded_health() {
        let mut scenery = obstacles::Scenery::default();
        for id in 0..257 {
            let fragment = Fragment {
                object: Object::Placement(id),
                part: 1,
                health: 20,
                cascade: 0,
            };
            scenery.damage(fragment, 10);
            scenery.damage(fragment, 10);
        }
        let (mut viewer, mut reader) = BotPeer::new(1, BotId(8), Instant::now());
        let mut ids = Vec::new();
        for (tick, count) in [(1, 128), (2, 128), (3, 1)] {
            viewer.send_changed_scenery(&scenery, tick);
            let BotEvent::SceneryChanged { fragments, .. } =
                reader.reliable.try_recv().unwrap().event
            else {
                panic!("expected scenery batch");
            };
            assert_eq!(fragments.len(), count);
            for part in fragments {
                assert_eq!(part.health, 0);
                assert_eq!(part.part, 1);
                ids.push(part.object);
            }
        }
        assert_eq!(
            ids,
            (0..257)
                .map(BotSceneryObject::Placement)
                .collect::<Vec<_>>()
        );
        viewer.send_changed_scenery(&scenery, 4);
        assert!(reader.reliable.try_recv().is_err());
    }

    #[tokio::test]
    async fn damaged_parts_reach_live_and_late_seats_with_current_health() {
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("scenery-test")));
        let _untraced = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
        let _scope = tracing::subscriber::set_default(subscriber);
        let mut scenery = obstacles::Scenery::default();
        let part = Fragment {
            object: Object::Native(42),
            part: 73,
            health: 60,
            cascade: 2,
        };
        let (mut viewer, mut reader) = BotPeer::new(1, BotId(7), Instant::now());
        let (mut late_viewer, mut late_reader) = BotPeer::new(1, BotId(8), Instant::now());
        let cause = tracing::info_span!("test.shell");
        assert!(cause.in_scope(|| scenery.damage(part, 20)).is_empty());
        viewer.send_changed_scenery(&scenery, 1);
        let BotEvent::SceneryChanged { fragments, .. } =
            reader.reliable.recv().await.unwrap().event
        else {
            panic!("missing partial damage")
        };
        assert_eq!(
            fragments,
            [BotFragmentHealth {
                object: BotSceneryObject::Native(42),
                part: 73,
                health: 40
            }]
        );
        scenery.finish_observations();
        cause.in_scope(|| scenery.damage(part, 40));
        let other = Fragment {
            object: Object::Placement(42),
            cascade: 0,
            ..part
        };
        cause.in_scope(|| scenery.damage(other, 10));
        drop(cause);
        assert!(
            exporter
                .get_finished_spans()
                .unwrap()
                .iter()
                .any(|span| span.name == "test.shell")
        );

        viewer.send_changed_scenery(&scenery, 2);
        let expected = vec![
            BotFragmentHealth {
                object: BotSceneryObject::Native(42),
                part: 73,
                health: 0,
            },
            BotFragmentHealth {
                object: BotSceneryObject::Native(42),
                part: 74,
                health: 0,
            },
            BotFragmentHealth {
                object: BotSceneryObject::Placement(42),
                part: 73,
                health: 50,
            },
        ];
        let BotEvent::SceneryChanged { fragments, .. } =
            reader.reliable.recv().await.unwrap().event
        else {
            panic!("missing destruction")
        };
        assert_eq!(fragments, expected);
        viewer.send_changed_scenery(&scenery, 3);
        assert!(reader.reliable.try_recv().is_err());
        scenery.finish_observations();
        late_viewer.send_changed_scenery(&scenery, 3);
        let BotEvent::SceneryChanged { fragments, .. } =
            late_reader.reliable.recv().await.unwrap().event
        else {
            panic!("missing late snapshot")
        };
        assert_eq!(fragments, expected);
        let spans = exporter.get_finished_spans().unwrap();
        let origin = spans.iter().find(|s| s.name == "test.shell").unwrap();
        let published: Vec<_> = spans
            .iter()
            .filter(|s| {
                s.name == "battles.bot.scenery" && s.parent_span_id == origin.span_context.span_id()
            })
            .collect();
        assert_eq!(published.len(), 2);
        for publish in published {
            assert!(spans.iter().any(|s| {
                s.name == "battles.bot.delivery"
                    && s.parent_span_id == publish.span_context.span_id()
                    && s.attributes.iter().any(|f| {
                        f.key.as_str() == "input.bot.event"
                            && f.value.to_string() == "scenery_changed"
                    })
            }));
        }
    }
}
