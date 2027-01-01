use super::*;
use flate2::read::ZlibDecoder;
use opentelemetry::trace::{Status, TracerProvider};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
use std::path::Path;
use tracing_subscriber::prelude::*;
use wot_battles::contract::TargetScore;
use wot_resources::ResourceBundle;
use wot_screenplay::Actor;

#[test]
fn interaction_ids_precede_little_endian_records_and_large_counters_saturate() {
    let player = PlayerScore {
        details: [
            (
                99,
                TargetScore {
                    spotted: true,
                    direct_hits: u32::MAX,
                    damage_dealt: 100_001,
                    ..Default::default()
                },
            ),
            (
                103,
                TargetScore {
                    death_reason: Some(0),
                    target_kills: 1,
                    damage_ramming: 750,
                    ..Default::default()
                },
            ),
        ]
        .into(),
        ..Default::default()
    };
    let Value::Bytes(bytes) = details::interactions(&player) else {
        panic!()
    };
    assert_eq!(bytes.len(), 2 * (8 + 55));
    assert_eq!(
        &bytes[..16],
        &[99, 0, 0, 0, 0, 0, 0, 0, 103, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(&bytes[16..20], &[1, 255, 255, 255]);
    assert_eq!(&bytes[28..32], &100_001u32.to_le_bytes());
    assert_eq!(&bytes[71..73], &[0, 0]);
    assert_eq!(bytes[119], 1);
    assert_eq!(&bytes[122..], &750u32.to_le_bytes());
}

fn decompress(value: &Value) -> Value {
    let Value::Bytes(bytes) = value else {
        panic!("Expected compressed bytes")
    };
    pickle::from_reader(ZlibDecoder::new(bytes.as_slice())).unwrap()
}

fn get<'a>(row: &ResultRow, data: &'a Value, key: &str) -> &'a Value {
    let Value::List(values) = data else {
        panic!("Expected packed list")
    };
    assert_eq!(values.len(), row.fields.len() + 1);
    assert_eq!(values[0], row.checksum.into());
    &values[row.fields.iter().position(|name| name == key).unwrap() + 1]
}

fn random_victory() -> (BattleResults, BattlePayout) {
    let first = PlayerScore {
        team: 1,
        vehicle_id: 21,
        vehicle_type_id: 32017,
        account_id: 41,
        prebattle_id: 257,
        watched_to_end: true,
        name: "Scout".into(),
        death_reason: -1,
        max_health: 850,
        health: 486,
        damage_received: 364,
        kills: 1,
        damage_dealt: 863,
        damaged: 1,
        damaged_hp: 1,
        has_entered: true,
        details: [(
            22,
            TargetScore {
                damage_received: 364,
                damage_dealt: 863,
                direct_hits: 3,
                piercings: 2,
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    let other = PlayerScore {
        team: 2,
        vehicle_id: 22,
        vehicle_type_id: 9233,
        account_id: 42,
        name: "Driver".into(),
        killer_id: 21,
        has_entered: true,
        max_health: 863,
        ..Default::default()
    };
    let battle = BattleResults {
        battle_id: 33,
        arena_unique_id: 393914721927876,
        arena_type: 7,
        mode: BattleMode::Random { battle_level: 10 },
        parameters: Default::default(),
        battle_started: true,
        duration: 565,
        arena_create_time: 1796375236,
        winner_team: 1,
        finish_reason: 1,
        players: vec![first, other],
    };
    let payout = BattlePayout {
        premium: true,
        first_victory: true,
        base_xp: 1943,
        original_crew_xp: 1943,
        premium_vehicle_xp_percent: 10,
        premium_vehicle_xp: 292,
        xp: 6122,
        crew_xp: 6122,
        free_xp: 292,
        base_credits: 59046,
        credits: 88569,
        ammo_cost: 150800,
        repair_cost: 27170,
        consumables_cost: 23000,
        directive_bonds: 8,
        ..Default::default()
    };
    (battle, payout)
}

fn encode_with_tracing(
    layout: &BattleResultLayout,
    battle: &BattleResults,
    payout: &BattlePayout,
) -> BattleReport {
    let first = &battle.players[0];
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("report-test")));
    let codec = Actor::named("Result encoder").who_can(layout.clone());
    let report = tracing::subscriber::with_default(subscriber, || {
        let _parent = tracing::info_span!("test.settle").entered();
        let observer = PlayerScore {
            observer: true,
            ..first.clone()
        };
        assert!(
            codec
                .asks(|layout| encode(layout, battle, &observer, payout))
                .is_err()
        );
        codec
            .asks(|layout| encode(layout, battle, first, payout))
            .unwrap()
    });
    let spans = exporter.get_finished_spans().unwrap();
    let parent = spans.iter().find(|s| s.name == "test.settle").unwrap();
    let children = spans
        .iter()
        .filter(|s| {
            s.name == "player_sessions.encode_battle_results"
                && s.parent_span_id == parent.span_context.span_id()
        })
        .collect::<Vec<_>>();
    assert_eq!(children.len(), 2);
    assert!(matches!(children[0].status, Status::Error { .. }));
    assert!(
        children[1]
            .attributes
            .iter()
            .any(|a| a.key.as_str() == "output.bytes"
                && a.value.to_string() == report.details.len().to_string())
    );
    report
}

fn assert_xp_replay(layout: &BattleResultLayout, replay: &Value) {
    let Value::Bytes(steps) = replay else {
        panic!()
    };
    let (steps_data, remainder) = steps[2..].as_chunks::<4>();
    assert!(remainder.is_empty());
    let instructions = steps_data
        .iter()
        .map(|&step| {
            let instruction = u32::from_le_bytes(step);
            (
                instruction & 15,
                layout.replay_fields[(instruction >> 22) as usize].as_str(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(&steps[..2], &5u16.to_le_bytes());
    assert_eq!(
        instructions,
        [
            (0, "originalXP"),
            (3, "appliedPremiumXPFactor100"),
            (5, "subtotalXP"),
            (3, "dailyXPFactor10"),
            (6, "premiumVehicleXPFactor100"),
        ]
    );
}

fn assert_crew_and_directive_costs(layout: &BattleResultLayout) {
    let defeated = BattlePayout {
        base_xp: 1478,
        original_crew_xp: 955,
        premium: true,
        crew_xp: 1433,
        consumables_cost: 6000,
        directive_credits: 10000,
        ..Default::default()
    };
    let field = |key| economics::field(layout, &defeated, key).unwrap();
    assert_eq!(field("originalTMenXP"), 955.into());
    assert_eq!(field("subtotalTMenXP"), 1433.into());
    assert_eq!(field("subtotalXP"), 2217.into());
    assert_eq!(field("autoEquipCost"), wot_platform::pickle!((16000, 0, 0)));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU battle result definitions"]
fn native_report_separates_public_scores_and_personal_earnings() {
    let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
    let bundle = ResourceBundle::open(Path::new(&path)).unwrap();
    let layout = bundle.battle_result_layout().unwrap();
    let (mut battle, payout) = random_victory();
    let first = &battle.players[0];
    let report = encode_with_tracing(&layout, &battle, &payout);
    let Value::Tuple(compact) = decompress(&Value::Bytes(report.details)) else {
        panic!()
    };
    assert_eq!(compact[0], Value::I64(393914721927876));
    let Value::Dict(notification) = pickle::from_bytes(report.notification).unwrap() else {
        panic!()
    };
    assert_eq!(notification[&"arenaUniqueID".into()], compact[0]);
    assert_eq!(notification[&"isWinner".into()], 1.into());
    assert_eq!(
        notification[&"playerVehicles".into()],
        wot_platform::pickle!({32017: {"popUpRecords": [(521, 1)]}})
    );
    let avatar = decompress(&compact[1]);
    assert_eq!(
        *get(&layout.random.personal, &avatar, "accountDBID"),
        41.into()
    );
    assert_eq!(
        *get(&layout.random.personal, &avatar, "watchedBattleToTheEnd"),
        true.into()
    );
    let Value::Dict(own) = decompress(&compact[2]) else {
        panic!()
    };
    assert_eq!(own.len(), 1);
    let vehicle = &own[&32017.into()];
    let private = |key| get(&layout.personal_vehicle, vehicle, key);
    assert_eq!(*private("xp"), 6122.into());
    assert_eq!(*private("subtotalXP"), 2915.into());
    assert_eq!(*private("subtotalTMenXP"), 2915.into());
    assert_eq!(*private("autoLoadCost"), wot_platform::pickle!((150800, 0)));
    assert_eq!(
        *private("autoEquipCost"),
        wot_platform::pickle!((23000, 0, 8))
    );
    assert_eq!(
        *private("autoEquipBoostersCost"),
        wot_platform::pickle!((0, 0, 8))
    );
    assert_eq!(*private("details"), details::interactions(first));
    assert_xp_replay(&layout, private("xpReplay"));
    assert_crew_and_directive_costs(&layout);

    let Value::Tuple(shared) = decompress(&compact[3]) else {
        panic!()
    };
    assert_eq!(*get(&layout.common, &shared[0], "winnerTeam"), 1.into());
    let Value::Dict(players) = &shared[1] else {
        panic!()
    };
    assert_eq!(
        *get(&layout.player, &players[&41.into()], "prebattleID"),
        257.into()
    );
    let Value::Dict(vehicles) = &shared[2] else {
        panic!()
    };
    assert_eq!(vehicles.len(), 2);
    let Value::Dict(own) = &vehicles[&21.into()] else {
        panic!()
    };
    let public = &own[&32017.into()];
    assert_eq!(*get(&layout.vehicle, public, "damageDealt"), 863.into());
    assert_eq!(
        *get(&layout.vehicle, public, "xp"),
        battle.base_rewards(first).0.into()
    );
    assert!(!layout.vehicle.fields.iter().any(|field| field == "details"));

    battle.mode = BattleMode::Training;
    let training = base_payout(&battle, first);
    assert_eq!(training, BattlePayout::default());
    let report = encode(&layout, &battle, first, &training).unwrap();
    let Value::Tuple(compact) = decompress(&Value::Bytes(report.details)) else {
        panic!()
    };
    assert_eq!(
        *get(&layout.training.personal, &decompress(&compact[1]), "xp"),
        0.into()
    );
}
