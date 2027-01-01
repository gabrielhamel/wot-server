use super::*;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn scouts_receive_first_spot_and_shared_damage_only_for_an_allys_radio_contact() {
    const SECOND_SCOUT: ParticipantId = ParticipantId(4);
    let spans = record_flight(|| {
        let (id, mut battle, wire) = flight_battle_with_teams(0.0, &[1, 2, 1, 1]);
        battle.parameters.spotting_proximity_metres = 5.0;
        for (&peer, player) in &mut battle.players {
            player.tank.performance.as_mut().unwrap().spotting =
                Some(wot_shared_kernel::VehicleSpotting {
                    view_range: 5.0,
                    radio_range: 100.0,
                    still_concealment: 0.0,
                    moving_concealment: 0.0,
                    firing_multiplier: 1.0,
                    hull_bounds: [-Vec3::ONE, Vec3::ONE],
                    hull_offset: Vec3::ZERO,
                    turret_offset: Vec3::Y,
                    turret_top: 1.0,
                    gun_mount: Vec3::ZERO,
                    modifiers: Default::default(),
                });
            if peer == NEARBY_VICTIM || peer == SECOND_SCOUT {
                let x = if peer == SECOND_SCOUT { -4.0 } else { 4.0 };
                let position = Vec3::new(x, 0.0, 30.0);
                player
                    .tank
                    .sync_physics(position, Vec3::ZERO, 0.0, 0.0, false);
                player.vehicle.position = position;
            }
        }
        let mut delivery = ImpactDelivery::default();
        let now = battle.started_at;
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(update_visibility_at(now));
        let events_for_victim = |delivery: &ImpactDelivery, kind: u8| {
            let mut rows: Vec<_> = delivery
                .feedback_events
                .iter()
                .filter(|(_, event)| event.targetID.0 == 22 && event.eventType == kind)
                .map(|(peer, event)| (peer.0, event.details, event.count))
                .collect();
            rows.sort_unstable();
            rows
        };
        assert_eq!(events_for_victim(&delivery, 0), [(3, 0, 1)]);
        assert_eq!(events_for_victim(&delivery, 22), [(3, 0, 1), (4, 0, 1)]);
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(update_visibility_at(now + Duration::from_millis(100)));
        assert_eq!(events_for_victim(&delivery, 0).len(), 1);
        assert_eq!(events_for_victim(&delivery, 22).len(), 2);

        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(launch_from_control);
        official.attempts_to(advance_shells_to(now + Duration::from_secs(1)));
        assert_eq!(official.asks(health_of(VICTIM)), 90);
        assert_eq!(battle.players[&SHOOTER].score.ally_spotted_damage, 10);
        assert_eq!(battle.players[&NEARBY_VICTIM].score.spotted, 1);
        assert_eq!(battle.players[&SECOND_SCOUT].score.spotted, 0);
        for scout in [NEARBY_VICTIM, SECOND_SCOUT] {
            assert_eq!(
                battle.players[&scout].score.details[&22].damage_assisted_radio,
                5
            );
        }
        let five_hp = 0x0007_f800_0a00_fe10;
        assert_eq!(
            events_for_victim(&delivery, 1),
            [(3, five_hp, 1), (4, five_hp, 1)]
        );

        battle.parameters.spotting_draw_metres = 1.0;
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(update_visibility_at(now + Duration::from_secs(2)));
        for scout in [NEARBY_VICTIM, SECOND_SCOUT] {
            let seat = &battle.players[&scout];
            assert!(!seat.visible_vehicles.contains(&22));
            assert!(seat.minimap_positions.contains_key(&22));
        }
        delivery.feedback_events.clear();
        battle.publish_spotting_assist(&mut delivery, 32, 22, 10, avatar::SHOT_ATTACK_REASON);
        assert!(delivery.feedback_events.is_empty());
        delivery.reject_hud = Some(SECOND_SCOUT);
        battle.publish_spotting_assist(&mut delivery, 12, 22, 1, avatar::SHOT_ATTACK_REASON);
        assert_eq!(events_for_victim(&delivery, 1).len(), 1);
        assert!(delivery.disconnected.is_empty());
        battle.publish_spotting_assist(&mut delivery, 12, 22, 10, avatar::SHOT_ATTACK_REASON);
        assert_eq!(delivery.disconnected, [SECOND_SCOUT]);

        delivery.reject_hud = None;
        battle.players.get_mut(&NEARBY_VICTIM).unwrap().tank.health = 0;
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(update_visibility_at(now + Duration::from_secs(3)));
        let dead = &battle.players[&NEARBY_VICTIM];
        assert!(!dead.visible_vehicles.contains(&22));
        assert!(dead.minimap_positions.contains_key(&22));
        for (focus, expected) in [(0, true), (12, false), (0, true)] {
            if focus != 0 || battle.players[&NEARBY_VICTIM].spectating.is_some() {
                assert_eq!(
                    battle.spectate(&mut delivery, &wire, NEARBY_VICTIM, focus, "requested"),
                    "spectating"
                );
            }
            assert!(
                battle.players[&NEARBY_VICTIM]
                    .minimap_positions
                    .contains_key(&22)
            );
            delivery.feedback_events.clear();
            battle.publish_spotting_assist(&mut delivery, 12, 22, 10, avatar::SHOT_ATTACK_REASON);
            let rows = events_for_victim(&delivery, 1);
            assert_eq!(rows.contains(&(NEARBY_VICTIM.0, five_hp, 1)), expected);
            assert!(rows.contains(&(SECOND_SCOUT.0, five_hp, 1)));
            assert!(
                !rows
                    .iter()
                    .any(|(peer, _, _)| *peer == SHOOTER.0 || *peer == VICTIM.0)
            );
        }
    });
    let shot = spans
        .iter()
        .find(|span| span.name == "battles.shot")
        .unwrap();
    let assist = spans
        .iter()
        .find(|span| {
            span.name == "battles.spotting_assist"
                && span.parent_span_id == shot.span_context.span_id()
        })
        .unwrap();
    assert_eq!(field(assist, "output.spotters.count"), "2");
    assert_eq!(field(assist, "output.recipients"), "2");
    assert!(spans.iter().any(|span| span.name == "test.hud_delivery"
        && span.parent_span_id == assist.span_context.span_id()));
    let failure = spans
        .iter()
        .find(|span| {
            span.name == "battles.spotting_assist"
                && matches!(span.status, opentelemetry::trace::Status::Error { .. })
        })
        .unwrap();
    assert_eq!(field(failure, "output.recipients"), "1");
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn glacier_artillery_camera_draws_distant_radio_contacts_without_spotting_from_above() {
    let spans = record_flight(|| {
        let (id, mut battle, wire) = projectile_battle(&[1, 2, 1, 2]);
        let now = battle.started_at;
        let hull = Vec3::new(-366.282, 39.032, -419.865);
        let camera = Vec3::new(-16.192, 132.553, -8.213);
        let target = Vec3::new(18.767, 0.250, 332.315);
        let mut delivery = ImpactDelivery::default();
        for (&peer, player) in &mut battle.players {
            let position = match peer {
                SHOOTER => hull,
                VICTIM => target,
                NEARBY_VICTIM => target + Vec3::X,
                _ => camera,
            };
            player.tank.position = position;
            player.vehicle.position = position;
            let performance = player.tank.performance.as_mut().unwrap();
            performance.artillery = peer == SHOOTER;
            performance.spotting = Some(wot_shared_kernel::VehicleSpotting {
                view_range: 50.0,
                radio_range: 500.0,
                still_concealment: 0.0,
                moving_concealment: 0.0,
                firing_multiplier: 1.0,
                hull_bounds: [-Vec3::ONE, Vec3::ONE],
                hull_offset: Vec3::ZERO,
                turret_offset: Vec3::Y,
                turret_top: 1.0,
                gun_mount: Vec3::ZERO,
                modifiers: Default::default(),
            });
        }
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(update_visibility_at(now));
        let view = &battle.players[&SHOOTER];
        assert!(!view.visible_vehicles.contains(&22));
        assert!(view.minimap_positions.contains_key(&22));

        let control = VehicleControl {
            participant: SHOOTER,
            entity_id: 11,
            method: "moveTo".into(),
            argument_count: 1,
            command: VehicleCommand::MoveObserverCamera(camera),
        };
        assert_eq!(
            battle.control(
                &mut delivery,
                &wire,
                id,
                control,
                now,
                &tracing::Span::current()
            ),
            "accepted"
        );
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(update_visibility_at(now + Duration::from_millis(100)));
        let view = &battle.players[&SHOOTER];
        assert!(view.visible_vehicles.contains(&22));
        assert!(!view.visible_vehicles.contains(&42));
        assert!(!view.minimap_positions.contains_key(&42));

        assert_eq!(
            battle.reattach_artillery_camera(&mut delivery, SHOOTER),
            "accepted"
        );
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(update_visibility_at(now + Duration::from_millis(200)));
        assert!(!official.asks(sees(SHOOTER, 22)));
        assert!(battle.players[&SHOOTER].minimap_positions.contains_key(&22));
    });
    let control = spans
        .iter()
        .find(|span| span.name == "battles.control")
        .unwrap();
    let projection = spans
        .iter()
        .find(|span| {
            span.name == "battles.spotting" && span.parent_span_id == control.span_context.span_id()
        })
        .unwrap();
    assert!(spans.iter().any(|span| span.name == "test.track_delivery"
        && span.parent_span_id == projection.span_context.span_id()));
}
