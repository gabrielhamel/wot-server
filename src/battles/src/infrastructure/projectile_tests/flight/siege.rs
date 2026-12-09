use super::*;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn siege_setting_delivers_replay_transitions_to_the_driver_and_visible_vehicles() {
    let spans = record_flight(|| {
        let (id, mut battle, wire) = flight_battle_with_teams(0.0, &[1, 2, 1]);
        battle
            .players
            .get_mut(&NEARBY_VICTIM)
            .unwrap()
            .visible_vehicles
            .remove(&22);
        let tank = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
        tank.performance.as_mut().unwrap().mobility.hydraulic_siege =
            Some(wot_shared_kernel::HydraulicSiege {
                enter_seconds: 2.0,
                exit_seconds: 1.3,
                damaged_engine_factor: 2.0,
                speed_delta: [-2.0, -1.0],
            });
        let mut delivery = ImpactDelivery::default();
        let start = battle.started_at;
        let command =
            |battle: &mut Battle, delivery: &mut ImpactDelivery, participant, value, now| {
                let entity_id = battle.players[&participant].avatar_id;
                battle.control(
                    delivery,
                    &wire,
                    id,
                    VehicleControl {
                        participant,
                        entity_id,
                        method: "vehicle_changeSetting".into(),
                        argument_count: 2,
                        command: VehicleCommand::ChangeSetting { setting: 3, value },
                    },
                    now,
                    &tracing::Span::current(),
                )
            };
        assert_eq!(
            command(&mut battle, &mut delivery, SHOOTER, 1, start),
            "siege_unavailable"
        );
        assert_eq!(
            command(&mut battle, &mut delivery, VICTIM, 2, start),
            "invalid_setting_value"
        );
        assert_eq!(
            command(&mut battle, &mut delivery, VICTIM, 1, start),
            "accepted"
        );
        assert_eq!(
            command(&mut battle, &mut delivery, VICTIM, 0, start),
            "siege_switch_in_progress"
        );
        battle.advance_siege(&mut delivery, &wire, start + Duration::from_millis(1999));
        assert_eq!(battle.players[&VICTIM].tank.siege_state(), 1);
        wire.publish_visible_vehicle(
            &mut delivery,
            NEARBY_VICTIM,
            &battle.players[&VICTIM],
            start,
        )
        .unwrap();
        let (_, visible_state) = created_vehicle(&delivery, &wire, NEARBY_VICTIM, 22);
        assert_eq!(visible_state["siegeState"], ScriptValue::UInt8(1));
        battle.advance_siege(&mut delivery, &wire, start + Duration::from_secs(2));
        let now = start + Duration::from_secs(3);
        assert_eq!(
            command(&mut battle, &mut delivery, VICTIM, 0, now),
            "accepted"
        );
        battle.advance_siege(&mut delivery, &wire, now + Duration::from_millis(1300));
        for viewer in [VICTIM, SHOOTER] {
            let states: Vec<_> = delivery
                .stickers
                .iter()
                .filter(|(peer, _)| *peer == viewer)
                .map(|(_, bytes)| bytes.clone())
                .collect();
            assert_eq!(states, [[1], [2], [3], [0]]);
        }
        assert!(
            delivery
                .stickers
                .iter()
                .all(|(peer, _)| *peer != NEARBY_VICTIM)
        );
        let updates = owner_hud_updates(&delivery, &wire, VICTIM, "siegeStateStatus");
        assert_eq!(updates.len(), 4);
        for (value, (state, end, seconds)) in
            updates
                .iter()
                .zip([(1, 2.0, 2.0), (2, -1.3, 1.3), (3, 4.3, 1.3), (0, -2.0, 2.0)])
        {
            let ScriptValue::Dict(value) = value else {
                panic!("expected a siege status")
            };
            assert_eq!(value.get("status"), Some(&ScriptValue::UInt8(state)));
            assert_eq!(value.get("endTime"), Some(&ScriptValue::Float32(end)));
            assert_eq!(value.get("timeLeft"), Some(&ScriptValue::Float32(seconds)));
        }
        let own = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
        let index = own
            .properties
            .iter()
            .position(|property| property.name.as_ref() == "siegeStateStatus")
            .unwrap();
        delivery.reject_nrl_node = Some((1026 + index as u16).to_be_bytes());
        delivery.reject_hud = Some(VICTIM);
        assert_eq!(
            command(
                &mut battle,
                &mut delivery,
                VICTIM,
                1,
                now + Duration::from_secs(2)
            ),
            "delivery_failed"
        );
        assert_eq!(delivery.disconnected, [VICTIM]);
    });
    let changes: Vec<_> = spans
        .iter()
        .filter(|span| span.name == "battles.siege_state")
        .collect();
    assert_eq!(changes.len(), 5);
    assert!(changes.iter().any(|change| {
        change
            .attributes
            .iter()
            .any(|v| v.key.as_str() == "otel.status_code" && v.value.to_string() == "ERROR")
            || matches!(change.status, opentelemetry::trace::Status::Error { .. })
    }));
    for change in changes {
        assert_eq!(field(change, "output.recipients.count"), "2");
        assert!(spans.iter().any(|span| span.name == "battles.control"
            && span.span_context.span_id() == change.parent_span_id
            && field(span, "input.vehicle.setting") == "3"));
    }
}
