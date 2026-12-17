use super::*;

fn set_siege(
    participant: ParticipantId,
    value: i32,
    now: Instant,
) -> impl FnOnce(&mut Arena) -> &'static str {
    move |arena| {
        let entity_id = arena.battle.players[&participant].avatar_id;
        arena.battle.control(
            arena.delivery,
            arena.wire,
            arena.id,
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
    }
}

fn advance_siege(at: Instant) -> impl FnOnce(&mut Arena) {
    move |arena| arena.battle.advance_siege(arena.delivery, arena.wire, at)
}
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
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        assert_eq!(
            official.attempts_to(set_siege(SHOOTER, 1, start)),
            "siege_unavailable"
        );
        assert_eq!(
            official.attempts_to(set_siege(VICTIM, 2, start)),
            "invalid_setting_value"
        );
        assert_eq!(
            official.attempts_to(set_siege(VICTIM, 1, start)),
            "accepted"
        );
        assert_eq!(
            official.attempts_to(set_siege(VICTIM, 0, start)),
            "siege_switch_in_progress"
        );
        official.attempts_to(advance_siege(start + Duration::from_millis(1999)));
        assert_eq!(
            official.asks(|arena| arena.battle.players[&VICTIM].tank.siege_state()),
            1
        );
        official
            .attempts_to(|arena| {
                wire.publish_visible_vehicle(
                    arena.delivery,
                    NEARBY_VICTIM,
                    &arena.battle.players[&VICTIM],
                    start,
                )
            })
            .unwrap();
        let (_, visible_state) = created_vehicle(official.asks(feedback), &wire, NEARBY_VICTIM, 22);
        assert_eq!(visible_state["siegeState"], ScriptValue::UInt8(1));
        official.attempts_to(advance_siege(start + Duration::from_secs(2)));
        let now = start + Duration::from_secs(3);
        assert_eq!(official.attempts_to(set_siege(VICTIM, 0, now)), "accepted");
        official.attempts_to(advance_siege(now + Duration::from_millis(1300)));
        for viewer in [VICTIM, SHOOTER] {
            let states: Vec<_> = official
                .asks(feedback)
                .stickers
                .iter()
                .filter(|(peer, _)| *peer == viewer)
                .map(|(_, bytes)| bytes.clone())
                .collect();
            assert_eq!(states, [[1], [2], [3], [0]]);
        }
        assert!(
            official
                .asks(feedback)
                .stickers
                .iter()
                .all(|(peer, _)| *peer != NEARBY_VICTIM)
        );
        let updates = owner_hud_updates(official.asks(feedback), &wire, VICTIM, "siegeStateStatus");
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
        official.ability_mut().delivery.reject_nrl_node = Some((1026 + index as u16).to_be_bytes());
        official.ability_mut().delivery.reject_hud = Some(VICTIM);
        assert_eq!(
            official.attempts_to(set_siege(VICTIM, 1, now + Duration::from_secs(2))),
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
