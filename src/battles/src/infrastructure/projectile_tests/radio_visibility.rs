use super::*;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn only_the_spotters_radio_peers_receive_entity_and_minimap_updates() {
    let (id, mut battle, wire) = projectile_battle(&[1, 1, 1, 2]);
    for (&peer, player) in &mut battle.players {
        let x = match peer.0 {
            1 => 0.0,
            2 => 150.0,
            3 => 300.0,
            _ => 335.0,
        };
        prepare_spotting_vehicle(player, x, 50.0, 0.0);
    }
    let enemy = 42_u32;
    let now = battle.started_at;
    let mut delivery = ImpactDelivery::default();
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(update_visibility_at(now));
    for (peer, expected) in [(SHOOTER, false), (VICTIM, true), (NEARBY_VICTIM, true)] {
        assert_eq!(
            delivery
                .track_updates
                .iter()
                .any(|(recipient, kind, body)| *recipient == peer
                    && *kind == CreateArenaEntity::ID
                    && body.get(1..5) == Some(&enemy.to_le_bytes())),
            expected
        );
        assert_eq!(
            battle.players[&peer].visible_vehicles.contains(&enemy),
            expected
        );
    }
    battle.parameters.spotting_draw_metres = 100.0;
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(update_visibility_at(now + TICK));
    let viewer = &battle.players[&VICTIM];
    assert!(!viewer.visible_vehicles.contains(&enemy));
    assert_eq!(viewer.minimap_positions[&enemy].position, [335, 0]);
    assert!(
        !battle.players[&SHOOTER]
            .minimap_positions
            .contains_key(&enemy)
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn sixth_sense_starts_threat_search_for_its_trained_owner_and_expires_on_time() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
    battle.parameters.spotting_retention_ticks = 0;
    battle.parameters.spotting_far_ticks = 1;
    prepare_spotting_vehicle(battle.players.get_mut(&SHOOTER).unwrap(), 0.0, 300.0, 0.02);
    prepare_spotting_vehicle(battle.players.get_mut(&VICTIM).unwrap(), 303.0, 400.0, 0.0);
    battle.players.get_mut(&SHOOTER).unwrap().last_view_range = None;
    let enemy = battle.players[&VICTIM].vehicle.entity_id;
    let now = battle.started_at;
    for (tick, expected_range, sees_enemy, hud_update) in [
        (0, 300, false, true),
        (29, 300, false, false),
        (30, 306, false, true),
        (31, 306, true, false),
        (79, 306, true, false),
        (80, 300, false, true),
    ] {
        let mut delivery = ImpactDelivery::default();
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(update_visibility_at(now + TICK * tick));
        let player = &battle.players[&SHOOTER];
        assert_eq!(player.tank.view_range() as u16, expected_range);
        assert_eq!(player.visible_vehicles.contains(&enemy), sees_enemy);
        let updates = owner_hud_updates(&delivery, &wire, SHOOTER, "syncVehicleAttrs");
        if hud_update {
            assert!(matches!(updates.as_slice(), [ScriptValue::Dict(row)]
                if row["circularVisionRadius"] == ScriptValue::UInt16(expected_range)));
        } else {
            assert!(updates.is_empty());
        }
    }
}

#[test]
fn distant_contacts_require_both_spotting_and_draw_range() {
    for (spotting, draw, visible) in [
        (500.0, 700.0, false),
        (700.0, 500.0, false),
        (700.0, 700.0, true),
    ] {
        let overrides = BTreeMap::from([
            ("spotting_max_metres".to_owned(), spotting),
            ("spotting_draw_metres".to_owned(), draw),
        ]);
        let (_, mut battle) = test_arena::active(&[1, 2]);
        battle.parameters = BattleParameters::from_overrides(&overrides).unwrap();
        prepare_spotting_vehicle(battle.players.get_mut(&SHOOTER).unwrap(), 0.0, 650.0, 0.0);
        prepare_spotting_vehicle(battle.players.get_mut(&VICTIM).unwrap(), 615.0, 500.0, 0.0);
        let mut spotter = Actor::named("Spotter").who_can(battle);
        spotter.attempts_to(|battle| {
            let combatants = battle
                .players
                .values()
                .map(|player| {
                    player.tank.spotting_state(
                        player.vehicle.entity_id,
                        player.team,
                        false,
                        false,
                        battle.started_at,
                    )
                })
                .collect::<Vec<_>>();
            battle
                .spotting
                .update(&battle.parameters, 0, &combatants, |_, _, _, _| Some(0.0));
        });
        let sees = |viewer, target| {
            spotter.asks(|battle| {
                battle
                    .project_visibility(&battle.players[&viewer])
                    .0
                    .contains(&target)
            })
        };
        assert_eq!(sees(SHOOTER, 22), visible);
        assert!(!sees(VICTIM, 12));
    }
}
