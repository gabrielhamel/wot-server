use super::{Peer, ScriptDispatch, Value, equipment_flow, player_fixture, telemetry_capture};
use axum::{
    body::{Body, to_bytes},
    extract::Request,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hyper::service::Service;
use hyper_util::service::TowerToHyperService;
use opentelemetry::trace::SpanId;
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio_stream::wrappers::ReceiverStream;
use wot_accounts::test_support::{
    self as accounts, Accounts, CosmeticState, GarageCatalog, OutfitSeason, PostgresAccounts,
    PostgresPlayers, VehicleAmmunition, VehicleOutfit,
};
use wot_battles::contract::bots::{
    BotAction, BotCombatEvent, BotCommand, BotControlError, BotEvent, BotId, BotSession,
    DriveInput, Throttle,
};
use wot_bot_protocol::{
    self as bot_api, bot_connector_client::BotConnectorClient, client_message,
    server_message::Message as GrpcEvent,
};
use wot_player_administration::contract::{DashboardConfig, router};
use wot_player_sessions::{Gateway, GatewayConfig};

#[path = "quickybaby_trace.rs"]
mod quickybaby_trace;
use super::training_room_flow::gun_markers;
use quickybaby_trace::{TracedConnector, verify_connector_traces};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR with Training terrain"]
async fn dashboard_launches_player_and_bots_with_health_settings() {
    let exporter = telemetry_capture::exporter();
    let resources =
        wot_resources::ResourceBundle::open(Path::new(&std::env::var("WOT_RESOURCE_DIR").unwrap()))
            .unwrap();
    let repository = PostgresAccounts::new(
        wot_server_runtime::test_support::connect_database(
            &std::env::var("WOT_TEST_DATABASE_URL").unwrap(),
            8,
        )
        .await
        .unwrap(),
    );
    let prefix = format!(
        "admin_battle_{}",
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    let login_name = format!("{prefix}@example.test");
    let tank = "ussr:R04_T-34".to_owned();
    let styled_tank = "ussr:R19_IS-3";
    let account = player_fixture::insert_player(
        &repository,
        &login_name,
        "Battle Commander",
        "password",
        &[
            tank.clone(),
            "france:F01_RenaultFT".into(),
            styled_tank.into(),
        ],
    )
    .await
    .unwrap();
    sqlx::query("UPDATE accounts.accounts SET role = 'admin' WHERE id = $1")
        .bind(account)
        .execute(&repository.connection_pool())
        .await
        .unwrap();

    sqlx::query("UPDATE accounts.owned_vehicles SET has_crew = false WHERE account_id = $1 AND inventory_id = 2")
        .bind(account)
        .execute(&repository.connection_pool())
        .await
        .unwrap();
    let guest_login = format!("{prefix}_guest@example.test");
    let guest_account = player_fixture::insert_player(
        &repository,
        &guest_login,
        "Battle Guest",
        "password",
        std::slice::from_ref(&tank),
    )
    .await
    .unwrap();

    let teammate_login = format!("{prefix}_teammate@example.test");
    let teammate_account = player_fixture::insert_player(
        &repository,
        &teammate_login,
        "Battle Teammate",
        "password",
        std::slice::from_ref(&tank),
    )
    .await
    .unwrap();

    let traced_login = format!("{prefix}_traced@example.test");
    let traced_player = player_fixture::insert_player(
        &repository,
        &traced_login,
        "Traced Command Driver",
        "password",
        std::slice::from_ref(&tank),
    )
    .await
    .unwrap();

    let interrupted_login = format!("{prefix}_interrupted@example.test");
    let interrupted_account = player_fixture::insert_player(
        &repository,
        &interrupted_login,
        "Interrupted Driver",
        "password",
        std::slice::from_ref(&tank),
    )
    .await
    .unwrap();

    let catalog =
        Arc::new(GarageCatalog::load(resources.clone(), std::slice::from_ref(&tank)).unwrap());
    let garage = accounts::garage_queries(catalog.clone());
    let styled_type = catalog.vehicle_catalog_entry(styled_tank).unwrap().id;
    let styled_catalog = serde_json::to_value(
        garage
            .custom_battle_loadout_options(styled_type)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    let styled_shell = styled_catalog["ammunition"][0]["id"].as_i64().unwrap() as i32;
    let styled_ammo = VehicleAmmunition {
        loaded: vec![(styled_shell, 7)],
    };
    let mut cosmetics = CosmeticState::default();
    cosmetics.outfits.insert(
        3,
        BTreeMap::from([(
            OutfitSeason::Common,
            VehicleOutfit {
                style: Some(111),
                ..Default::default()
            },
        )]),
    );
    sqlx::query("UPDATE accounts.accounts SET progression = jsonb_set(progression, '{cosmetics}', $2) WHERE id = $1")
        .bind(account)
        .bind(sqlx::types::Json(&cosmetics))
        .execute(&repository.connection_pool()).await.unwrap();
    sqlx::query("UPDATE accounts.owned_vehicles SET ammunition = $2 WHERE account_id = $1 AND inventory_id = 3")
        .bind(account)
        .bind(sqlx::types::Json(&styled_ammo))
        .execute(&repository.connection_pool()).await.unwrap();

    let access =
        accounts::player_access(PostgresPlayers::new(&repository, catalog.clone()).unwrap());
    let secret = URL_SAFE_NO_PAD.encode(Sha256::digest(&prefix));
    assert!(
        access
            .open_web_session(account, Sha256::digest(&secret).as_ref(), 600)
            .await
            .unwrap()
    );
    let mut gateway = Gateway::bind(
        wot_battles::mercury::bind,
        GatewayConfig {
            training_room_visible: true,
            periphery_id: 250,
            login_bind: "127.0.0.1:0".parse().unwrap(),
            base_bind: "127.0.0.1:0".parse().unwrap(),
            advertised_base: None,
            private_key: None,
            max_clients: 4,
            max_pending: 4,
        },
        &resources,
        player_fixture::gateway_accounts(&repository, &catalog),
        wot_social::postgres::service(
            repository.connection_pool(),
            accounts::directory(repository.connection_pool()),
        ),
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    let handoff_disconnects = gateway.handoff_disconnects();
    let metrics = telemetry_capture::GatewayMetrics::attach(&mut gateway);
    let bot_control = gateway.bot_control();
    let registry = gateway.bot_connectors();
    let bot_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bot_address = bot_listener.local_addr().unwrap();
    let (bot_stop, bot_shutdown) = tokio::sync::watch::channel(false);
    let bot_server = tokio::spawn(registry.serve(bot_listener, bot_shutdown));
    let (login, _) = gateway.addresses().unwrap();
    let api = TowerToHyperService::new(router(
        access,
        accounts::game_accounts(Accounts::new(repository.clone())),
        garage.clone(),
        gateway.player_grants(),
        None,
        DashboardConfig {
            secure_cookies: false,
            trusted_proxies: vec![],
            battles: Some(gateway.training_battle_launches()),
        },
    ));
    let running = Arc::new(AtomicBool::new(false));
    let stop = running.clone();
    let gateway = tokio::task::spawn_blocking(move || gateway.run(stop));
    struct Stop(Arc<AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let stop = Stop(running);
    let runtime = tokio::runtime::Handle::current();
    let (transition_battle, host_avatar, teammate_avatar, connector_spans, expected_launch_speed, controlled_seat, parameter_count) = tokio::task::spawn_blocking(move || {
        let script = ScriptDispatch::new(wot_platform::mercury::script::load(&resources).unwrap());
        let mut peer = Peer::new(None);
        peer.connect(login, &login_name, "password");
        peer.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut peer, &script);

        let request = |method: &str, path: &str, cookie: &str, body: Json| {
            let req = Request::builder().method(method)
                .uri(format!("/api/admin{path}"))
                .header("cookie", cookie)
                .header("content-type", "application/json")
                .header("x-wot-admin", "1")
                .header("traceparent", "00-29c2a78c107b11efaef448210f071ee0-2a70f170c9056666-01")
                .body(Body::from(body.to_string())).unwrap();
            runtime.block_on(async {
                let response = tokio::time::timeout(std::time::Duration::from_secs(45), api.call(req))
                    .await.expect("dashboard request timed out").unwrap();
                let status = response.status().as_u16();
                let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
                (status, serde_json::from_slice::<Json>(&body).unwrap())
            })
        };
        let cookie = format!("wot_admin_session={secret}");
        assert_eq!(request("GET", "/battles", "", Json::Null).0, 401);
        let (status, options) = request("GET", "/battles", &cookie, Json::Null);
        assert_eq!(status, 200, "{options}");
        assert_eq!(options["players"][0]["id"], account);
        assert_eq!(options["limits"], json!({
            "max_entrants": 30,
            "min_duration_seconds": 300,
            "max_duration_seconds": 1800,
            "duration_step_seconds": 60,
            "default_duration_seconds": 900,
        }));
        let parameters = options["parameters"].as_array().unwrap();
        assert!(parameters.iter().all(|p| p["group"] != "Bot AI"));
        assert_eq!(parameters[0]["group"], "Gameplay");
        assert_eq!(parameters[0]["key"], "spotting_system");
        assert_eq!(parameters[0]["control"], "select");
        assert_eq!(parameters[0]["options"][2]["disabled"], true);
        let duration = parameters.iter().find(|p| p["key"] == "spotting_retention_ticks").unwrap();
        assert_eq!(duration["group"], "Spotting");
        assert_eq!(duration["default"], 100.0);
        assert_eq!(duration["max"], f64::from(u32::MAX));
        let countdown = parameters.iter().find(|p| p["key"] == "countdown_seconds").unwrap();
        assert_eq!(countdown["default"], 10.0);
        assert_eq!(countdown["integer"], true);
        for key in ["max_hp", "regeneration", "disable_module_damage", "friendly_fire"] {
            let switch = parameters.iter().find(|p| p["key"] == key).unwrap();
            assert_eq!(switch["control"], "switch");
            assert_eq!(switch["default"], 0.0);
        }
        for key in ["auto_flip_enabled", "global_chat_enabled"] {
            let switch = parameters.iter().find(|p| p["key"] == key).unwrap();
            assert_eq!(switch["control"], "switch");
            assert_eq!(switch["default"], 1.0);
        }
        let overturn = parameters.iter().find(|p| p["key"] == "overturn_destruction_time_seconds").unwrap();
        assert_eq!(overturn["default"], 30.0);
        assert_eq!(overturn["min"], 0.0);
        let rng = parameters.iter().find(|p| p["key"] == "combat_rng").unwrap();
        assert_eq!(rng["control"], "switch");
        assert_eq!(rng["default"], 1.0);
        for (key, default, min, max) in [
            ("shot_radial_standard_deviation", 0.5, 0.0, f64::from(f32::MAX)),
            ("shot_bullseye_radius_fraction", 0.1, 0.0, 1.0),
            ("shot_bullseye_retention", 0.625, 0.0, 1.0),
            ("injured_gunner_efficiency", 0.57, f64::from(f32::from_bits(1)), f64::from(f32::MAX)),
        ] {
            let field = parameters.iter().find(|p| p["key"] == key).unwrap();
            assert_eq!(field["control"], "number");
            assert_eq!(field["default"], default);
            assert_eq!(field["min"], min);
            assert_eq!(field["max"], max);
        }
        for key in ["hull_rotation_speed_multiplier", "turret_rotation_speed_multiplier", "reload_time_multiplier", "shell_velocity_multiplier"] {
            let multiplier = parameters.iter().find(|p| p["key"] == key).unwrap();
            assert_eq!(multiplier["control"], "number");
            assert_eq!(multiplier["default"], 1.0);
            assert_eq!(multiplier["min"], 0.0);
        }
        let regeneration_delay = parameters.iter().find(|p| p["key"] == "regeneration_delay_seconds").unwrap();
        assert_eq!(regeneration_delay["integer"], true);
        assert_eq!(regeneration_delay["default"], 10.0);
        assert!(parameters.iter().all(|p| p["key"] != "hull_physics" && p["key"] != "max_passive_speed_mps"));
        let climb = parameters.iter().find(|p| p["key"] == "track_step_height_scale").unwrap();
        assert_eq!(climb["group"], "Hull physics");
        assert_eq!(climb["default"], 1.0);
        assert_eq!(climb["min"], 0.0);
        let gravity = parameters.iter().find(|p| p["key"] == "gravity_mps2").unwrap();
        assert!(gravity["min"].as_f64().unwrap() < 0.0);
        assert!(gravity["max"].as_f64().unwrap() > 30.0);
        let track_repair = parameters.iter().find(|p| p["key"] == "track_repair_time_scale").unwrap();
        assert_eq!(track_repair["group"], "Tracks");
        assert_eq!(track_repair["default"], 1.0);
        assert_eq!(track_repair["min"], 0.0);
        assert!(track_repair["max"].as_f64().unwrap() > 10.0);
        assert_eq!(track_repair["integer"], false);
        for (key, default) in [
            ("ramming_damage_per_kilojoule", 0.1),
            ("ramming_armor_absorption_per_mm", 1.1),
        ] {
            let field = parameters.iter().find(|p| p["key"] == key).unwrap();
            assert_eq!(field["group"], "Ramming");
            assert_eq!(field["default"], default);
            assert_eq!(field["min"], 0.0);
            assert_eq!(field["max"], f64::from(f32::MAX));
        }
        let vehicles = options["players"][0]["vehicles"].as_array().unwrap();
        let unavailable = |id| vehicles.iter().find(|vehicle| vehicle["id"] == id).unwrap()["unavailable_reason"].clone();
        assert_eq!(unavailable(1), Json::Null);
        assert_eq!(unavailable(2), "Crew incomplete");
        let arena = (1 << 16) | 5;
        let maps = options["maps"].as_array().unwrap();
        assert!(maps.iter().any(|map| map["id"] == arena && map["name"].as_str().unwrap().contains("Encounter")));
        let bot = options["custom_vehicles"].as_array().unwrap().iter()
            .find(|entry| entry["key"] == tank).unwrap()["id"].as_i64().unwrap();
        let (status, loadout) = request("GET", &format!("/battles/vehicles/{bot}"), &cookie, Json::Null);
        assert_eq!(status, 200, "{loadout}");
        let hardening = loadout["equipment"].as_array().unwrap().iter()
            .find(|entry| entry["name"].as_str().unwrap().contains("Improved Hardening")).unwrap()["id"].clone();
        let spall_liner = loadout["equipment"].as_array().unwrap().iter()
            .find(|entry| entry["name"].as_str().unwrap().contains("Spall Liner"))
            .unwrap()["id"].clone();
        let factors = &loadout["equipment_health_factors"][hardening.to_string()];
        assert!(factors[0].as_f64().unwrap() > 1.0);
        let consumable = loadout["consumables"].as_array().unwrap().iter()
            .find(|entry| entry["name"] == "Small Repair Kit").unwrap()["id"].clone();
        let stock_hp = loadout["stock_hit_points"].as_i64().unwrap();
        let capacity = loadout["ammunition_capacity"].as_u64().unwrap();
        let shells = loadout["ammunition"].as_array().unwrap();
        let shell = shells[0]["id"].as_i64().unwrap();
        assert_eq!(shells[0]["default_count"], capacity);
        assert!(shells[1..].iter().all(|shell| shell["default_count"] == 0));
        assert!(!shells[0]["name"].as_str().unwrap().starts_with("Shell type"));
        let seats = loadout["crew"].as_array().unwrap();
        let driver = seats.iter().position(|seat| seat["name"] == "Driver").unwrap();
        let mut perks = vec![vec![]; seats.len()];
        perks[driver] = vec![31, 33]; // Controlled Impact and Engineer
        let mut efficiency = vec![100; seats.len()];
        efficiency[driver] = 50;
        let mut battle = json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [{"account_id": account, "team": 1, "inventory_id": 1}],
            "bots": [
                {"team": 1, "loadout": {"vehicle": bot, "equipment": [hardening.clone(), hardening]}},
                {"team": 1, "loadout": {"vehicle": bot}},
                {"team": 2, "loadout": {"vehicle": bot}},
            ],
        });
        assert_eq!(request("POST", "/battles", &cookie, battle.clone()).0, 400);
        assert_eq!(peer.resets, 0);
        battle["bots"][0]["behavior"] = json!("stationary");
        let mut invalid_behavior = battle.clone();
        invalid_behavior["bots"][0]["behavior"] = json!("unknown");
        assert_eq!(request("POST", "/battles", &cookie, invalid_behavior).0, 422);
        battle["bots"][0]["loadout"]["equipment"] = json!([hardening]);
        battle["bots"][0]["loadout"]["consumables"] = json!([consumable]);
        battle["bots"][0]["loadout"]["crew_perks"] = json!([[9]]);
        let mut off_step = battle.clone();
        off_step["duration_seconds"] = json!(301);
        assert_eq!(request("POST", "/battles", &cookie, off_step).0, 400);
        let mut over_limit = battle.clone();
        over_limit["bots"].as_array_mut().unwrap().resize(30, battle["bots"][1].clone());
        assert_eq!(request("POST", "/battles", &cookie, over_limit).0, 400);
        for (field, value) in [
            ("crew_perk_efficiency", json!([101])),
            ("hit_points", json!(0)),
            ("ammunition", json!([[shell, capacity + 1]])),
            ("ammunition", json!([[shell, 1], [shell, 1]])),
            ("ammunition", json!([[0, 1]])),
        ] {
            let mut invalid = battle.clone();
            invalid["bots"][1]["loadout"][field] = value;
            assert_eq!(request("POST", "/battles", &cookie, invalid).0, 400, "{field}");
        }
        let (bot_modules, bot_shell, _) = alternative_gun(&garage, &loadout, bot);
        let mut wrong_module = battle.clone();
        wrong_module["bots"][1]["loadout"]["modules"] = json!({"Engine": loadout["stock_modules"]["Gun"]});
        assert_eq!(request("POST", "/battles", &cookie, wrong_module).0, 400);
        battle["bots"][1]["loadout"]["modules"] = bot_modules;
        battle["bots"][1]["loadout"]["hit_points"] = json!(71);
        let mut invalid_ramming = battle.clone();
        invalid_ramming["bots"][1]["loadout"]["ramming_dealt_multiplier"] = json!(-0.25);
        assert_eq!(request("POST", "/battles", &cookie, invalid_ramming).0, 400);
        battle["bots"][1]["loadout"]["ramming_dealt_multiplier"] = json!(1.5);
        battle["bots"][1]["loadout"]["ramming_received_multiplier"] = json!(0.0);
        battle["bots"][1]["loadout"]["equipment"] = json!([spall_liner]);
        battle["bots"][1]["loadout"]["ammunition"] = json!([[bot_shell, 0]]);
        battle["bots"][1]["loadout"]["crew_perks"] = json!(perks);
        battle["bots"][1]["loadout"]["crew_perk_efficiency"] = json!(efficiency);
        for parameters in [
            json!({"bot_waypoint_metres": 5}),
            json!({"unlimited_life": 1}),
            json!({"regeneration_delay_seconds": 1.5}),
            json!({"regeneration_delay_seconds": -1}),
            json!({"countdown_seconds": 1.5}),
            json!({"parked_vehicle_pose_interval_ticks": 1}),
            json!({"countdown_seconds": 429_496_729}),
            json!({"suspension_frequency_hz": -1}),
            json!({"track_step_height_scale": -0.25}),
            json!({"max_flight_segments": 10000}),
            json!({"hull_physics": 0}),
            json!({"track_repair_time_scale": -1.0}),
            json!({"fall_minimum_airtime_seconds": -1.0}),
            json!({"fall_module_damage_multiplier": -1.0}),
            json!({"ramming_damage_per_kilojoule": -0.1}),
            json!({"ramming_armor_absorption_per_mm": 1e40}),
            json!({"spotting_near_metres": 30}),
            json!({"spotting_system": 2}),
            json!({"combat_rng": 0.5}),
            json!({"shot_radial_standard_deviation": -0.5}),
            json!({"shot_bullseye_radius_fraction": 1.5}),
            json!({"shot_bullseye_retention": -0.1}),
            json!({"injured_gunner_efficiency": 0}),
            json!({"weight_multiplier": 0}),
            json!({"horsepower_multiplier": -1}),
            json!({"hull_rotation_speed_multiplier": -1}),
            json!({"turret_rotation_speed_multiplier": -1}),
            json!({"friendly_fire": 0.5}),
            json!({"global_chat_enabled": 0.5}),
            json!({"auto_flip_enabled": 0.5}),
            json!({"overturn_destruction_time_seconds": -1}),
            json!({"reload_time_multiplier": 1e40}),
            json!({"shell_velocity_multiplier": -0.5}),
            json!({"disable_module_damage": 0.5}),
        ] {
            let mut invalid = battle.clone();
            let invalid_spotting_order = parameters.get("spotting_near_metres").is_some();
            invalid["parameters"] = parameters;
            let (status, rejection) = request("POST", "/battles", &cookie, invalid);
            assert_eq!(status, 400);
            let message = rejection["message"].as_str().unwrap();
            assert!(!message.is_empty());
            if invalid_spotting_order {
                assert_eq!(
                    message,
                    "Proximity spotting range must be less than near spotting range."
                );
                assert_eq!(
                    rejection["errors"],
                    json!({"spotting_proximity_metres": message, "spotting_near_metres": message})
                );
            }
        }
        battle["parameters"] = json!({
            "countdown_seconds": 2,
            "spotting_system": 1,
            "horsepower_multiplier": 1.5,
            "hull_rotation_speed_multiplier": 1.25,
            "turret_rotation_speed_multiplier": 2.5,
            "friendly_fire": 1,
            "global_chat_enabled": 0,
            "auto_flip_enabled": 0,
            "overturn_destruction_time_seconds": 19,
            "reload_time_multiplier": 0.5,
            "shell_velocity_multiplier": 2.0,
            "disable_module_damage": 1,
            "speed_limit_enabled": 0,
            "unlimited_ammo": 1,
            "regeneration": 1,
            "regeneration_delay_seconds": 4,
            "weight_multiplier": 1.25,
            "combat_rng": 0,
            "shot_radial_standard_deviation": 0.75,
            "shot_bullseye_radius_fraction": 0.25,
            "shot_bullseye_retention": 0.5,
            "injured_gunner_efficiency": 0.375,
            "gravity_mps2": 31.0,
            "track_step_height_scale": 0.75,
            "track_repair_time_scale": 12.125,
            "fall_safe_speed_mps": 11.0,
            "fall_crew_injury_threshold_percent": 35.0,
            "ramming_damage_per_kilojoule": 0.25,
            "ramming_armor_absorption_per_mm": 0.5,
            "spotting_retention_ticks": u32::MAX,
        });
        let mut unready = battle.clone();
        unready["parameters"]["ramming_damage_per_kilojoule"] = json!(f64::from(f32::MAX));
        unready["players"][0]["inventory_id"] = json!(2);
        let (status, rejected) = request("POST", "/battles", &cookie, unready);
        assert_eq!(status, 409);
        assert!(rejected["message"].as_str().unwrap().contains("Crew incomplete"));

        let custom_tank = options["custom_vehicles"].as_array().unwrap().iter()
            .find(|vehicle| vehicle["key"] == "usa:A01_T1_Cunningham").unwrap()["id"].as_i64().unwrap();
        let (status, custom_options) =
            request("GET", &format!("/battles/vehicles/{custom_tank}"), &cookie, Json::Null);
        assert_eq!(status, 200, "{custom_options}");
        let (custom_modules, custom_shell, _) = alternative_gun(&garage, &custom_options, custom_tank);
        let custom_loadout = json!({
            "vehicle": custom_tank, "modules": custom_modules, "hit_points": 987, "ammunition": [[custom_shell, 5]],
        });
        let mut ambiguous = battle.clone();
        ambiguous["players"][0]["loadout"] = custom_loadout.clone();
        assert_eq!(request("POST", "/battles", &cookie, ambiguous).0, 400);
        for loadout in [Json::Null, custom_loadout.clone()] {
            let mut invalid = battle.clone();
            invalid["players"][0]["inventory_id"] = Json::Null;
            invalid["players"][0]["loadout"] = loadout;
            invalid["players"][0]["owned_overrides"] = custom_loadout.clone();
            let (status, error) = request("POST", "/battles", &cookie, invalid);
            assert_eq!(status, 400);
            assert!(error["message"].as_str().unwrap().contains("Observer"));
        }
        battle["players"][0]["inventory_id"] = Json::Null;
        battle["players"][0]["loadout"] = custom_loadout.clone();
        let mut invalid = battle.clone();
        invalid["players"][0]["loadout"]["hit_points"] = json!(0);
        assert_eq!(request("POST", "/battles", &cookie, invalid).0, 400);
        let custom: wot_accounts::contract::CustomBattleLoadout =
            serde_json::from_value(custom_loadout).unwrap();
        let descriptor = garage.custom_battle_vehicle(&custom, None).unwrap().unwrap().descriptor;

        let parameter_count = battle["parameters"].as_object().unwrap().len();
        let (status, launched) = request("POST", "/battles", &cookie, battle.clone());
        assert_eq!(status, 200, "{launched}");
        assert_eq!(launched["players_handed_off"], 1);
        let battle_id = launched["battle_id"].as_u64().unwrap();
        assert_eq!(request("POST", "/battles", &cookie, battle.clone()).0, 409);
        let (status, busy) = request("GET", "/battles", &cookie, Json::Null);
        assert_eq!(status, 200);
        assert_eq!(busy["players"][0]["unavailable_reason"], "In battle");

        peer.until(&script, |p| p.resets == 1);
        assert!(peer.methods.iter().any(|(name, _)| name == "onArenaCreated"));
        peer.enable_entities();
        peer.until(&script, |p| p.arena_roster.is_some());
        assert_eq!(peer.entered_arena, Some((battle_id, arena)));
        assert_eq!(peer.friendly_fire, Some(true));
        assert_eq!(peer.global_chat_enabled, Some(false));
        assert_eq!(peer.auto_flip, Some(false));
        let (vehicle_type, schema) = script.entity_from_name("Vehicle").unwrap();
        peer.until(&script, |p| p.arena_entities.iter()
            .filter(|entity| entity.type_id == vehicle_type).count() == 4);
        use wot_platform::mercury::net::codec::Codec;
        let own = peer.cell.as_ref().unwrap().vehicle_id;
        let mut bot_health = peer.arena_entities.iter()
            .filter(|entity| entity.type_id == vehicle_type)
            .map(|entity| {
                let mut properties = entity.properties.as_slice();
                let count = u8::read(&mut properties, &()).unwrap();
                let mut health = None;
                let mut max_health = None;
                for _ in 0..count {
                    let id = u8::read(&mut properties, &()).unwrap();
                    let property = &schema.properties[usize::from(id)];
                    let value = Value::read(&mut properties, &property.ty).unwrap();
                    match (&*property.name, value) {
                        ("health", value) => health = value.as_i64(),
                        ("publicInfo", Value::Dict(info)) => {
                            max_health = info["maxHealth"].as_i64();
                            if entity.entity_id == own {
                                assert_eq!(
                                    info["compDescr"],
                                    Value::String(wot_platform::mercury::script::StringValue::Raw(descriptor.clone())),
                                );
                            }
                        }
                        _ => {}
                    }
                }
                assert_eq!(health, max_health);
                (entity.entity_id, health.unwrap())
            }).filter_map(|(id, health)| {
                if id == own {
                    assert_eq!(health, 987);
                    None
                } else {
                    Some(health)
                }
            }).collect::<Vec<_>>();
        bot_health.sort_unstable();
        assert_eq!(bot_health.len(), 3);
        assert_eq!(bot_health[0], 71);
        assert_eq!(bot_health[1], stock_hp);
        assert!(bot_health[2] > stock_hp, "Hardening must increase bot HP: {bot_health:?}");
        let bots = peer.arena_entities.iter()
            .filter(|entity| entity.type_id == vehicle_type && entity.entity_id != own)
            .map(|entity| entity.entity_id).collect::<Vec<_>>();
        assert_eq!(bots.len(), 3);
        peer.command(&script, "setClientReady", vec![]);
        peer.until(&script, |p| p.methods.iter().any(|(name, args)| {
            if name != "updateArena" || args[0].as_i64() != Some(3) { return false; }
            let Value::String(wot_platform::mercury::script::StringValue::Raw(data)) = &args[1] else { return false; };
            matches!(wot_platform::client_formats::pickle::from_reader(flate2::read::ZlibDecoder::new(data.as_slice())),
                Ok(super::Pickle::Tuple(fields)) if fields.first() == Some(&super::Pickle::I64(2))
                    && fields.get(2) == Some(&super::Pickle::I64(2)))
        }));
        peer.until(&script, |p| p.methods.iter().any(|(name, args)| {
            if name != "updateArena" || args[0].as_i64() != Some(3) { return false; }
            let Value::String(wot_platform::mercury::script::StringValue::Raw(data)) = &args[1] else { return false; };
            matches!(wot_platform::client_formats::pickle::from_reader(flate2::read::ZlibDecoder::new(data.as_slice())),
                Ok(super::Pickle::Tuple(fields)) if fields.first() == Some(&super::Pickle::I64(3)))
        }) && p.arena_tick.is_some());
        let ready_ack = peer.last_sent_reliable + 1;
        let pose_frames = peer.observe_consecutive_arena_ticks(&script, 15);
        assert_eq!(peer.avatar_position_frames - pose_frames.avatar, 15);
        assert_eq!(peer.vehicle_position_frames[&own] - pose_frames.vehicles[&own], 15);
        assert!(peer.snapshot_ack_through.is_some_and(|ack| ack.wrapping_cmp(ready_ack).is_ge()));
        for &id in &bots {
            assert!(peer.positions[&id].is_finite());
            assert_eq!(peer.vehicle_position_frames[&id] - pose_frames.vehicles[&id], 15);
        }
        let arena_id = u32::try_from(battle_id).unwrap();
        let seats = runtime.block_on(bot_control.list(arena_id)).unwrap();
        assert_eq!(seats.len(), 3);
        assert_eq!(seats[0].name, "Bot 1");
        let controlled = seats[0].id;
        assert!(bots.contains(&controlled.0));
        assert!(matches!(
            runtime.block_on(bot_control.attach(arena_id, BotId(own))),
            Err(BotControlError::BotUnavailable)
        ));
        let mut controller = runtime.block_on(bot_control.attach(arena_id, controlled)).unwrap();
        assert!(matches!(
            runtime.block_on(bot_control.attach(arena_id, controlled)),
            Err(BotControlError::AlreadyControlled)
        ));
        let BotEvent::Snapshot(snapshot) = next_bot_event(&runtime, &mut controller).unwrap() else {
            panic!("bot snapshot must arrive first");
        };
        let contact = snapshot.state.visible.iter().find(|contact| contact.vehicle == own)
            .expect("visible player has a bot contact");
        let visible_parts = wot_resources::catalog::VehicleAppearance::from_descriptor(&descriptor)
            .expect("native creation carries the rendered vehicle parts");
        assert_eq!(contact.appearance, Some(visible_parts));
        let mut private_variant = descriptor.clone();
        let modules = 2 + usize::from(descriptor[0] & 2 != 0);
        // Same rendered model with different engine, fuel tank and radio identifiers.
        for byte in &mut private_variant[modules + 2..modules + 8] {
            *byte ^= 0x7f;
        }
        assert_eq!(contact.appearance, wot_resources::catalog::VehicleAppearance::from_descriptor(&private_variant));
        assert_eq!(snapshot.bot_id, controlled);
        assert_eq!(snapshot.state.visible.len(), 3);
        assert_eq!(snapshot.map_id, arena);
        let map = resources.arena_definitions().unwrap().into_iter()
            .find(|map| map.id == snapshot.map_id).unwrap().layout.unwrap();
        assert!(resources.has_terrain(&map.geometry));
        let selected = snapshot.state.own.selected_shell;
        let fitted = serde_json::from_value(battle["bots"][0]["loadout"].clone()).unwrap();
        let vehicle = garage.custom_battle_vehicle(&fitted, None).unwrap().unwrap();
        let stock_speed = vehicle.performance.gun.shell_ballistics[&selected].speed;
        assert!(stock_speed > 0.0);
        assert_eq!(snapshot.loadout.fittings.gun, vehicle.fittings.gun);
        assert!(vehicle.ammunition.iter().any(|&(shell, count)| shell == selected && count > 0));
        let velocity_multiplier = battle["parameters"]["shell_velocity_multiplier"].as_f64().unwrap() as f32;
        let expected_launch_speed = stock_speed * velocity_multiplier;
        assert!(snapshot.poses.own_track_motion.is_none());
        assert!(snapshot.poses.own_engine_gear.is_none());
        let start = glam::Vec3::from_array(snapshot.poses.own.position);
        let issue = |controller: &mut BotSession, request_id, action| {
            controller.try_command(BotCommand { request_id, action }).unwrap();
            let BotEvent::CommandResult { request_id: echoed, outcome, .. } =
                wait_bot_event(&runtime, controller, |event| matches!(event, BotEvent::CommandResult { .. }))
            else { unreachable!() };
            assert_eq!(echoed, request_id);
            outcome
        };
        assert_eq!(issue(&mut controller, 1, BotAction::Drive(DriveInput {
            throttle: Throttle::Forward, ..Default::default()
        })), "accepted");
        assert_eq!(issue(&mut controller, 1, BotAction::Fire), "stale_request");
        assert_eq!(issue(&mut controller, 2, BotAction::AimWorld([f32::NAN, 0.0, 0.0])), "invalid_aim");
        assert_eq!(issue(&mut controller, 3, BotAction::AimAngles { yaw: 0.05, pitch: -0.01 }), "accepted");
        assert_eq!(issue(&mut controller, 4, BotAction::SelectShell(snapshot.state.own.selected_shell)), "shell_selected");
        assert_eq!(issue(&mut controller, 5, BotAction::Reload), "manual_reload_unavailable");
        peer.until(&script, |p| p.positions[&controlled.0].distance(start) > 0.2);
        wait_bot_event(&runtime, &mut controller, |event| {
            matches!(event, BotEvent::Poses(poses)
                if glam::Vec3::from_array(poses.own.position).distance(start) > 0.2
                    && poses.own_track_motion.is_some()
                    && (poses.own.gun_yaw - 0.05).abs() < 0.001)
        });
        assert_eq!(issue(&mut controller, 6, BotAction::Drive(DriveInput::default())), "accepted");
        controller.try_command(BotCommand { request_id: 7, action: BotAction::Fire }).unwrap();
        let mut shot = false;
        let mut tracer = false;
        wait_bot_event(&runtime, &mut controller, |event| match event {
            BotEvent::Combat { event: BotCombatEvent::Tracer { shooter, direction, .. }, .. } => {
                assert_eq!(*shooter, controlled.0);
                assert!((glam::Vec3::from_array(*direction).length() - 1.0).abs() < 1e-5);
                tracer = true;
                false
            }
            BotEvent::Combat { event: BotCombatEvent::ShotFired { vehicle }, .. } => {
                assert_eq!(*vehicle, controlled.0);
                shot = true;
                false
            }
            BotEvent::CommandResult { request_id: 7, outcome, .. } => {
                assert_eq!(*outcome, "fired");
                true
            }
            _ => false,
        });
        assert!(shot && tracer);
        peer.until(&script, |p| p.vehicle_methods.iter().any(|(entity, name, _)| {
            *entity == controlled.0 && name == "showShooting"
        }));
        drop(controller);
        let mut controller = runtime.block_on(bot_control.attach(arena_id, controlled)).unwrap();
        assert!(matches!(next_bot_event(&runtime, &mut controller),
            Some(BotEvent::Snapshot(snapshot)) if snapshot.poses.own_track_motion.is_none()
                && snapshot.poses.own_engine_gear.is_none()));

        let own_position = peer.positions[&own];
        peer.cell_command(&script, "vehicle_moveWith", vec![Value::UInt8(1)]);
        peer.until(&script, |p| p.positions[&own].distance(own_position) > 0.2);
        let movement_frames = peer.observe_consecutive_arena_ticks(&script, 5);
        assert_eq!(peer.vehicle_position_frames[&own] - movement_frames.vehicles[&own], 5);
        peer.cell_command(&script, "setServerMarker", vec![Value::UInt8(1)]);
        peer.until(&script, |p| !gun_markers(p, &script).is_empty());
        assert_eq!(gun_markers(&peer, &script).last().unwrap().2, 0.0);
        peer.cell_command(&script, "vehicle_shoot", vec![]);
        peer.until(&script, |p| p.vehicle_methods.iter().any(|(entity, name, _)| {
            *entity == own && name == "showShooting"
        }));
        let (_, tracer) = peer.methods.iter().find(|(name, args)| {
            name == "showTracer" && args[0].as_i64() == Some(i64::from(own))
        }).expect("the moving shooter receives its own tracer");
        let (Value::Vector3(start), Value::Vector3(velocity)) = (&tracer[7], &tracer[8]) else {
            panic!("expected native tracer launch vectors");
        };
        assert!(gun_markers(&peer, &script).contains(&(*start, *velocity, 0.0)),
            "a centered launch must reproduce the moving gun marker's origin and velocity");
        peer.command(&script, "leaveArena", vec![]);
        peer.until(&script, |p| p.resets == 2);
        let BotEvent::BattleEnded { winner_team, reason, .. } =
            wait_bot_event(&runtime, &mut controller, |event| matches!(event, BotEvent::BattleEnded { .. }))
        else { unreachable!() };
        assert_eq!(winner_team, 2);
        assert_eq!(reason, 1);
        assert!(next_bot_event(&runtime, &mut controller).is_none());
        peer.enable_entities();
        peer.until(&script, |p| p.created && p.shown);
        peer.clear_resource(617);
        equipment_flow::full_cache(&mut peer, &script);
        let (status, back_in_garage) = request("GET", "/battles", &cookie, Json::Null);
        assert_eq!(status, 200);
        assert!(back_in_garage["players"][0]["unavailable_reason"].is_null());
        assert_eq!(back_in_garage["players"][0]["vehicles"], options["players"][0]["vehicles"]);
        let owned_path = format!("/battles/players/{account}/vehicles/3");
        assert_eq!(request("GET", &owned_path, "", Json::Null).0, 401);
        let (status, owned) = request("GET", &owned_path, &cookie, Json::Null);
        assert_eq!(status, 200, "{owned}");
        assert_eq!(owned["current"]["vehicle"], styled_type);
        assert_eq!(owned["current"]["modules"], owned["stock_modules"]);
        assert_eq!(owned["current"]["ammunition"], json!([[styled_shell, 7]]));
        assert!(owned["equipped_hit_points"].as_i64().unwrap() > 0);
        let (styled_modules, _, styled_descriptor) = alternative_gun(&garage, &owned, i64::from(styled_type));
        battle["players"][0] = json!({
            "account_id": account, "team": 1, "inventory_id": 3,
            "owned_overrides": {"vehicle": styled_type, "modules": styled_modules, "hit_points": 811},
        });
        let mut invalid = battle.clone();
        invalid["players"][0]["owned_overrides"]["vehicle"] = json!(custom_tank);
        assert_eq!(request("POST", "/battles", &cookie, invalid).0, 400);
        battle["parameters"].as_object_mut().unwrap().remove("spotting_system");
        battle["parameters"]["max_hp"] = json!(1);
        assert_eq!(request("GET", "/battles/bot-connectors", "", Json::Null).0, 401);
        assert_eq!(request("GET", "/battles/bot-connectors", &cookie, Json::Null).1, json!([]));
        battle["bots"][1]["behavior"] = json!("connector");
        battle["bots"][1]["connector_id"] = json!("invalid connector");
        assert_eq!(request("POST", "/battles", &cookie, battle.clone()).0, 400);
        battle["bots"][1]["connector_id"] = json!("0123456789abcdef0123456789abcdef");
        let (status, stale_connector) = request("POST", "/battles", &cookie, battle.clone());
        assert_eq!(status, 409, "{stale_connector}");
        assert!(stale_connector["message"].as_str().unwrap().contains("Bot 2"));
        let (grpc_commands, mut grpc, registration) = connect_bot(&runtime, bot_address, "QuickyBaby", None);

        assert_eq!(request("GET", "/battles/bot-connectors", &cookie, Json::Null).1, json!([
            {"id": registration.session_id, "name": "QuickyBaby"},
        ]));
        battle["bots"][1]["connector_id"] = json!(registration.session_id);
        let stress_loadout = battle["bots"][0]["loadout"].clone();
        let (status, owned_battle) = request("POST", "/battles", &cookie, battle);
        assert_eq!(status, 200, "{owned_battle}");
        peer.until(&script, |p| p.resets == 3);
        peer.enable_entities();
        peer.until(&script, |p| p.arena_roster.is_some());
        let styled_vehicle = peer.cell.as_ref().unwrap().vehicle_id;
        let vehicle = peer.arena_entities.iter().find(|entity| entity.entity_id == styled_vehicle).unwrap();
        let mut properties = vehicle.properties.as_slice();
        let count = u8::read(&mut properties, &()).unwrap();
        let mut public = None;
        let mut health = None;
        for _ in 0..count {
            let id = u8::read(&mut properties, &()).unwrap();
            let property = &schema.properties[usize::from(id)];
            let value = Value::read(&mut properties, &property.ty).unwrap();
            match &*property.name {
                "publicInfo" => public = Some(value),
                "health" => health = value.as_i64(),
                _ => {}
            }
        }
        let Value::Dict(public) = public.unwrap() else { panic!("expected Vehicle public info") };
        use wot_platform::mercury::script::StringValue::Raw;
        assert_eq!(public["compDescr"], Value::String(Raw(styled_descriptor)));
        let Value::String(wot_platform::mercury::script::StringValue::String(outfit)) = &public["outfit"] else {
            panic!("expected the saved style descriptor");
        };
        assert_eq!(outfit.as_bytes(), &[4, 16, 111]);
        assert_eq!(public["maxHealth"].as_i64(), Some(i64::from(i16::MAX)));
        assert_eq!(health, Some(i64::from(i16::MAX)));
        peer.until(&script, |p| p.arena_tick.is_some() && p.vehicle_position_frames.len() == 3);
        let second_arena = u32::try_from(owned_battle["battle_id"].as_u64().unwrap()).unwrap();
        let seats = runtime.block_on(bot_control.list(second_arena)).unwrap();
        let autonomous = seats.iter().find(|seat| seat.name == "Bot 2").unwrap().id;
        assert!(matches!(
            runtime.block_on(bot_control.attach(second_arena, autonomous)),
            Err(BotControlError::AlreadyControlled)
        ));
        let (seat, GrpcEvent::BattleStarted(snapshot)) = wait_grpc_event(&runtime, &mut grpc, |event| matches!(event, GrpcEvent::BattleStarted(_))) else { unreachable!() };
        let seat = seat.unwrap();
        assert_eq!(seat.battle_id, second_arena);
        assert_eq!(seat.bot_id, autonomous.0);
        let observed_state = snapshot.state.unwrap();
        assert!(observed_state.roster.iter().any(|entry| entry.vehicle == styled_vehicle));
        assert!(observed_state.visible.is_empty());
        let loadout = snapshot.loadout.unwrap();
        assert!(loadout.vehicle_type_id.is_some());
        assert!(loadout.fittings.unwrap().gun.is_some());
        assert_eq!(snapshot.map_id, arena);
        let queue = |seat, request_id, action| {
            grpc_commands.blocking_send(bot_api::ClientMessage {
                message: Some(client_message::Message::Command(bot_api::Command {
                    traceparent: (request_id == 90).then(|| "invalid traceparent".into()),
                    seat: Some(seat), request_id, action: Some(action),
                })),
            }).unwrap();
        };
        queue(bot_api::Seat { battle_id: seat.battle_id, bot_id: styled_vehicle }, 90, bot_api::command::Action::Fire(bot_api::Empty {}));
        let (_, GrpcEvent::CommandResult(result)) = wait_grpc_event(&runtime, &mut grpc, |event| matches!(event, GrpcEvent::CommandResult(result) if result.request_id == 90)) else { unreachable!() };
        assert_eq!(result.outcome, "seat_unavailable");
        queue(seat, 91, bot_api::command::Action::ServerGunMarker(true));
        let (_, GrpcEvent::CommandResult(result)) = wait_grpc_event(&runtime, &mut grpc, |event| matches!(event, GrpcEvent::CommandResult(result) if result.request_id == 91)) else { unreachable!() };
        assert_eq!(result.outcome, "accepted");
        assert!(result.tick.is_some());
        let enemy_bot = seats.into_iter().find(|seat| seat.team == 2).unwrap().id;
        let mut enemy_controller = runtime.block_on(bot_control.attach(second_arena, enemy_bot)).unwrap();
        let BotEvent::Snapshot(enemy_view) = next_bot_event(&runtime, &mut enemy_controller).unwrap() else {
            panic!("expected enemy bot snapshot");
        };
        assert!(enemy_view.state.roster.iter().any(|entry| entry.vehicle == styled_vehicle));
        assert!(enemy_view.poses.visible.is_empty());
        assert!(enemy_view.state.visible.is_empty());
        assert!(enemy_view.state.minimap.is_empty());
        drop(enemy_controller);
        let counts = peer.observe_consecutive_arena_ticks(&script, 5).vehicles;
        assert_eq!(counts.len(), 3);
        for (id, count) in counts {
            assert_eq!(peer.vehicle_position_frames[&id] - count, 5);
        }
        let mut guest = Peer::new(None);
        guest.connect(login, &guest_login, "password");
        guest.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut guest, &script);
        let (stall_commands, mut stalled, stall_registration) = connect_bot(&runtime, bot_address, "Slow reader", Some(1024));
        let (status, parallel) = request("POST", "/battles", &cookie, json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [{"account_id": guest_account, "team": 1, "inventory_id": 1}],
            "bots": [{"team": 2, "behavior": "connector", "connector_id": stall_registration.session_id,
                      "loadout": stress_loadout}],
        }));
        assert_eq!(status, 200, "{parallel}");
        let (stalled_seat, _) = wait_grpc_event(&runtime, &mut stalled, |event| matches!(event, GrpcEvent::BattleStarted(_)));
        let stalled_seat = stalled_seat.unwrap();
        let (pause_reads, mut reads_paused) = tokio::sync::oneshot::channel();
        let reading = runtime.spawn(async move {
            loop {
                tokio::select! {
                    result = &mut reads_paused => {
                        result.unwrap();
                        break stalled;
                    }
                    event = stalled.message() => {
                        assert!(event.unwrap().is_some());
                    }
                }
            }
        });
        assert_ne!(stalled_seat.battle_id, second_arena);
        guest.until(&script, |p| p.resets == 1);
        guest.enable_entities();
        guest.until(&script, |p| p.arena_roster.is_some());
        assert_eq!(guest.friendly_fire, Some(false));
        assert_eq!(guest.global_chat_enabled, Some(true));
        assert_eq!(guest.auto_flip, Some(true));
        metrics.assert_snapshot(2, 2, true);

        let observe_updates = |peer: &mut Peer, frames| {
            let baseline = peer.vehicle_position_frames[&styled_vehicle];
            let start = std::time::Instant::now();
            peer.until(&script, |peer| peer.vehicle_position_frames[&styled_vehicle] >= baseline + frames);
            start.elapsed()
        };
        observe_updates(&mut peer, 3);
        let metrics_start = metrics.battle_tick_totals();
        let normal_updates = observe_updates(&mut peer, 20);
        let metrics_normal = metrics.battle_tick_totals();
        pause_reads.send(()).unwrap();
        let stalled = runtime.block_on(reading).unwrap();
        let flood = runtime.spawn(async move {
            let mut cadence = tokio::time::interval(std::time::Duration::from_millis(20));
            cadence.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            for sequence in 0..240_u64 {
                cadence.tick().await;
                for offset in 0..12 {
                    let request_id = sequence * 12 + offset + 1;
                    if stall_commands.send(bot_api::ClientMessage {
                        message: Some(client_message::Message::Command(bot_api::Command {
                    traceparent: None,
                            seat: Some(stalled_seat), request_id,
                            action: Some(bot_api::command::Action::AimAngles(bot_api::Angles {
                                yaw: 0.2, pitch: -0.05,
                            })),
                        })),
                    }).await.is_err() {
                        return request_id;
                    }
                }
            }
            2880
        });
        let stressed_updates = observe_updates(&mut peer, 20);
        let metrics_stressed = metrics.battle_tick_totals();
        let average_ms = |a: (u64, f64, f64), b: (u64, f64, f64)| {
            let count = (b.0 - a.0) as f64;
            ((b.1 - a.1) * 1000.0 / count, (b.2 - a.2) * 1000.0 / count)
        };
        eprintln!("Native pose window (20 updates): {normal_updates:?} normal, {stressed_updates:?} with a stalled connector. Mean worker duration and delay in ms: {:?} normal, {:?} stressed",
            average_ms(metrics_start, metrics_normal), average_ms(metrics_normal, metrics_stressed));
        assert!(stressed_updates <= normal_updates * 2, "native updates stalled");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let (_, choices) = request("GET", "/battles/bot-connectors", &cookie, Json::Null);
            if choices.as_array().unwrap().iter().all(|choice| choice["id"] != stall_registration.session_id) {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "slow reader remained registered");
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(runtime.block_on(flood).unwrap() >= 80);
        drop(stalled);
        guest.command(&script, "leaveArena", vec![]);
        guest.until(&script, |p| p.resets == 2);
        guest.enable_entities();
        guest.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut guest, &script);
        peer.command(&script, "leaveArena", vec![]);
        peer.until(&script, |p| p.resets == 4);
        let (ended_seat, GrpcEvent::BattleEnded(ended)) = wait_grpc_event(&runtime, &mut grpc, |event| matches!(event, GrpcEvent::BattleEnded(_))) else { unreachable!() };
        assert_eq!(ended_seat, Some(seat));
        assert_eq!(ended.winner_team, 2);
        assert_eq!(ended.reason, 1);
        drop(grpc_commands);
        drop(grpc);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while request("GET", "/battles/bot-connectors", &cookie, Json::Null).1 != json!([]) {
            assert!(std::time::Instant::now() < deadline, "connector remained listed");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        peer.enable_entities();
        peer.until(&script, |p| p.created && p.shown);
        peer.clear_resource(617);
        equipment_flow::full_cache(&mut peer, &script);
        let (status, unchanged) = request("GET", &owned_path, &cookie, Json::Null);
        assert_eq!(status, 200, "{unchanged}");
        assert_eq!(unchanged["current"], owned["current"]);
        peer.command(&script, "doCmdIntArr", vec![
            Value::Int16(683),
            Value::Int16(105),
            Value::Seq([1, -1, -1, 0, 1].into_iter().map(Value::Int32).collect()),
        ]);
        peer.until(&script, |p| p.responses.contains(&(683, 0)));
        let (status, after_crew_change) = request("GET", "/battles", &cookie, Json::Null);
        assert_eq!(status, 200);
        let vehicles = after_crew_change["players"][0]["vehicles"].as_array().unwrap();
        assert_eq!(vehicles.iter().find(|vehicle| vehicle["id"] == 1).unwrap()["unavailable_reason"], "Crew incomplete");
        metrics.assert_snapshot(2, 0, true);

        let mut teammate = Peer::new(None);
        teammate.connect(login, &teammate_login, "password");
        teammate.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut teammate, &script);
        let chat_starts = [peer.methods.len(), teammate.methods.len(), guest.methods.len()];
        let (status, launched) = request("POST", "/battles", &cookie, json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [
                {"account_id": account, "team": 1, "tactical_unit": 1, "inventory_id": 3},
                {"account_id": guest_account, "team": 2, "tactical_unit": 1, "inventory_id": 1},
                {"account_id": teammate_account, "team": 1, "tactical_unit": 1, "inventory_id": 1},
            ],
            "bots": [],
            "parameters": {"results_seconds": 0, "countdown_seconds": 0, "global_chat_enabled": 0},
        }));
        assert_eq!(status, 200, "{launched}");
        assert_eq!(launched["players_handed_off"], 3);
        for (client, reset) in [(&mut peer, 5), (&mut guest, 3), (&mut teammate, 1)] {
            client.until(&script, |p| p.resets == reset);
            client.enable_entities();
            client.until(&script, |p| p.arena_roster.is_some());
        }
        let host_avatar = peer.player_entity_id;
        let teammate_avatar = teammate.player_entity_id;
        super::battle_chat_flow::allied_and_unit(
            &mut peer, &mut teammate, &mut guest, &script, teammate_account, chat_starts,
        );
        guest.command(&script, "leaveArena", vec![]);
        guest.until(&script, |p| p.resets == 4);
        peer.until(&script, |p| p.resets == 6);
        teammate.until(&script, |p| p.resets == 2);

        let (encoding, resume) = telemetry_capture::pause_next_transition("player_sessions.encode_garage", Some(account));
        peer.enable_entities();
        encoding.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        teammate.enable_entities();
        teammate.until(&script, |p| p.created && p.shown);
        drop(resume);
        peer.until(&script, |p| p.created && p.shown);
        guest.disconnect();
        teammate.disconnect();

        let mut connector = TracedConnector::start(&runtime, bot_address);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let connector_id = loop {
            let (_, choices) = request("GET", "/battles/bot-connectors", &cookie, Json::Null);
            if let Some(choice) = choices.as_array().unwrap().iter().find(|choice| choice["name"] == "QuickyBaby") {
                break choice["id"].clone();
            }
            assert!(std::time::Instant::now() < deadline && connector.running(), "QuickyBaby failed to register");
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        let mut traced_peer = Peer::new(None);
        traced_peer.connect(login, &traced_login, "password");
        traced_peer.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut traced_peer, &script);
        let (status, traced) = request("POST", "/battles", &cookie, json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [{"account_id": traced_player, "team": 1, "inventory_id": 1}],
            "bots": [
                {"team": 1, "behavior": "connector", "connector_id": connector_id, "loadout": {"vehicle": bot}},
                {"team": 1, "behavior": "connector", "connector_id": connector_id, "loadout": {"vehicle": bot}},
                {"team": 2, "behavior": "connector", "connector_id": connector_id, "loadout": {"vehicle": bot}}
            ],
            "parameters": {"countdown_seconds": 0, "results_seconds": 0},
        }));
        assert_eq!(status, 200, "{traced}");
        traced_peer.until(&script, |p| p.resets == 1);
        traced_peer.enable_entities();
        traced_peer.until(&script, |p| p.arena_roster.is_some());
        traced_peer.command(&script, "setClientReady", vec![]);
        let traced_arena = u32::try_from(traced["battle_id"].as_u64().unwrap()).unwrap();
        let seats = runtime.block_on(bot_control.list(traced_arena)).unwrap();
        assert_eq!(seats.len(), 3);
        let expected_peers: Vec<_> = seats.iter().map(|seat| {
            let peers = seats.iter().filter(|other| other.team == seat.team && other.id != seat.id).count();
            (seat.id.0, u32::try_from(peers).unwrap())
        }).collect();
        traced_peer.until_with_diagnostics(&script, |_| connector.pending_export(&expected_peers).is_none(),
            |_| format!(" (waiting for {})", connector.pending_export(&expected_peers).unwrap_or_default()));
        let connector_spans = connector.spans();
        traced_peer.command(&script, "leaveArena", vec![]);
        traced_peer.until(&script, |p| p.resets == 2);
        drop(connector);

        traced_peer.enable_entities();
        traced_peer.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut traced_peer, &script);
        let mut interrupted = Peer::new(None);
        interrupted.connect(login, &interrupted_login, "password");
        interrupted.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut interrupted, &script);
        let launch_pair = || request("POST", "/battles", &cookie, json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [
                {"account_id": interrupted_account, "team": 1, "inventory_id": 1},
                {"account_id": traced_player, "team": 1, "inventory_id": 1}
            ],
            "bots": [{"team": 2, "loadout": {"vehicle": bot}}],
            "parameters": {"countdown_seconds": 0, "results_seconds": 0},
        }));
        let (projecting, resume) = telemetry_capture::pause_next_transition(
            "accounts.admin_battle_vehicle", Some(interrupted_account),
        );
        std::thread::scope(|scope| {
            let launch = scope.spawn(launch_pair);
            projecting.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            // The unrelated garage must finish a fresh request while projection is still paused.
            peer.clear_resource(617);
            equipment_flow::full_cache(&mut peer, &script);
            interrupted.command(&script, "doCmdIntArr", vec![
                Value::Int16(684), Value::Int16(1600),
                Value::Seq(vec![Value::Int32(12), Value::Int32(22)]),
            ]);
            interrupted.until(&script, |p| p.responses.contains(&(684, 0)));
            resume.send(()).expect("projection must still be waiting");
            let (status, rejected) = launch.join().unwrap();
            assert_eq!(status, 409, "{rejected}");
            assert_eq!(rejected["message"], "A selected player or vehicle is no longer available. Refresh the player list and try again.");
            assert_eq!(interrupted.resets, 0);
        });
        let (preparing, resume) = telemetry_capture::pause_admin_preparation();
        std::thread::scope(|scope| {
            let launch = scope.spawn(launch_pair);
            if preparing.recv_timeout(std::time::Duration::from_secs(10)).is_err() {
                drop(resume);
                panic!("Launch did not reach arena preparation: {:?}", launch.join().unwrap());
            }
            let mut replacement = Peer::new(None);
            replacement.connect(login, &interrupted_login, "password");
            replacement.until(&script, |p| p.created && p.shown);
            equipment_flow::full_cache(&mut replacement, &script);
            drop(resume);
            let (status, rejected) = launch.join().unwrap();
            assert_eq!(status, 409, "{rejected}");
            assert_eq!(replacement.resets, 0);
            interrupted = replacement;
        });
        handoff_disconnects.disconnect_next(interrupted_account);
        let (status, partial) = launch_pair();
        assert_eq!(status, 200, "{partial}");
        assert_eq!(partial["players_handed_off"], 1);
        traced_peer.until(&script, |p| p.resets == 3);
        traced_peer.enable_entities();
        traced_peer.until(&script, |p| p.arena_roster.is_some());
        assert_eq!(interrupted.resets, 0);
        traced_peer.command(&script, "leaveArena", vec![]);
        traced_peer.until(&script, |p| p.resets == 4);
        let mut recovered = Peer::new(None);
        recovered.connect(login, &interrupted_login, "password");
        recovered.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut recovered, &script);

        let (status, observer_battle) = request("POST", "/battles", &cookie, json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [{"account_id": interrupted_account, "team": 1, "inventory_id": null}],
            "bots": [
                {"team": 1, "loadout": {"vehicle": bot}},
                {"team": 1, "loadout": {"vehicle": bot}},
                {"team": 2, "loadout": {"vehicle": bot}}
            ],
            "parameters": {"countdown_seconds": 0}
        }));
        assert_eq!(status, 200, "{observer_battle}");
        recovered.until(&script, |p| p.resets == 1);
        recovered.enable_entities();
        recovered.until(&script, |p| p.arena_roster.is_some());
        let arena_id = u32::try_from(observer_battle["battle_id"].as_u64().unwrap()).unwrap();
        let seats = runtime.block_on(bot_control.list(arena_id)).unwrap();
        let allies: Vec<_> = seats.iter().filter(|seat| seat.team == 1).map(|seat| seat.id.0).collect();
        exercise_spectator_viewpoints(&mut recovered, &script, &allies);
        recovered.command(&script, "leaveArena", vec![]);
        recovered.until(&script, |p| p.resets == 2);
        recovered.enable_entities();
        recovered.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut recovered, &script);
        handoff_disconnects.disconnect_next(interrupted_account);
        let (status, failure) = request("POST", "/battles", &cookie, json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [{"account_id": interrupted_account, "team": 1, "inventory_id": 1}],
            "bots": [{"team": 2, "loadout": {"vehicle": bot}}],
        }));
        assert_eq!(status, 500);
        assert_eq!(failure["message"], "The arena could not be prepared.");

        let reconnect = |username: &str| {
            let mut peer = Peer::new(None);
            peer.connect(login, username, "password");
            peer.until(&script, |p| p.created && p.shown);
            equipment_flow::full_cache(&mut peer, &script);
            peer
        };
        let _traced = reconnect(&traced_login);
        let _interrupted = reconnect(&interrupted_login);
        peer.disconnect();
        let mut host = reconnect(&guest_login);
        let mut guest = reconnect(&teammate_login);
        assert_stopped_worker_releases_launches(
            |method, body| request(method, "/battles", &cookie, body),
            [traced_player, interrupted_account], arena, bot,
            |interrupt| super::training_room_flow::assert_worker_stop_releases_round(
                &mut host, &mut guest, &script, || interrupt.send(()).unwrap()
            ),
        );

        (launched["battle_id"].as_u64().unwrap(), host_avatar, teammate_avatar, connector_spans, expected_launch_speed, (battle_id, controlled.0), parameter_count)
    }).await.unwrap();
    bot_stop.send(true).unwrap();
    bot_server.await.unwrap().unwrap();
    drop(stop);
    gateway.await.unwrap().unwrap();

    let saved = Accounts::new(repository.clone())
        .snapshot(account)
        .await
        .unwrap();
    assert_eq!(saved.progression.cosmetics, cosmetics);
    assert!(!saved.progression.installed.contains_key(&3));
    assert_eq!(
        saved
            .vehicles
            .iter()
            .find(|vehicle| vehicle.inventory_id == 3)
            .unwrap()
            .ammunition
            .as_ref(),
        Some(&styled_ammo)
    );

    let spans = exporter.get_finished_spans().unwrap();
    for (request, operation, outcome, deliveries) in [
        (7261, "battles.messenger", "broadcast", 3),
        (7262, "battles.messenger", "broadcast", 3),
        (7263, "battles.tactical_ping", "delivered", 3),
        (7264, "battles.tactical_ping", "delivered", 3),
        (7265, "battles.messenger", "global_chat_disabled", 1),
    ] {
        super::battle_chat_flow::assert_trace(&spans, request, operation, outcome, deliveries);
    }
    let get = |span: &opentelemetry_sdk::trace::SpanData, field: &str| {
        span.attributes
            .iter()
            .find(|attr| attr.key.as_str() == field)
            .map(|attr| attr.value.to_string())
    };
    let failed_room =
        super::training_room_flow::training_launch_span(&spans, guest_account, "5905");
    assert_eq!(
        get(failed_room, "output.outcome").as_deref(),
        Some("preparation_failed")
    );
    assert_eq!(
        spans
            .iter()
            .filter(|span| {
                span.name == "mercury.response"
                    && span.parent_span_id == failed_room.span_context.span_id()
            })
            .count(),
        1
    );
    let chat_launch = spans
        .iter()
        .find(|span| {
            span.name == "player_sessions.start_admin_battle"
                && get(span, "output.battle.id") == Some(transition_battle.to_string())
        })
        .unwrap();
    let chat_handler = spans
        .iter()
        .find(|span| {
            span.name == "admin.start_battle"
                && span.span_context.span_id() == chat_launch.parent_span_id
        })
        .unwrap();
    for span in [chat_handler, chat_launch] {
        assert_eq!(
            get(span, "input.players.tactical_unit_member_count").as_deref(),
            Some("3")
        );
    }
    for method in ["switchViewPointOrBindToVehicle", "bindToVehicle"] {
        let request = spans
            .iter()
            .find(|span| {
                span.name == "game.cell_command"
                    && get(span, "rpc.method").as_deref() == Some(method)
                    && get(span, "output.outcome").as_deref() == Some("spectating")
            })
            .unwrap();
        let control = spans
            .iter()
            .find(|span| {
                span.name == "battles.control"
                    && span.parent_span_id == request.span_context.span_id()
                    && get(span, "output.outcome").as_deref() == Some("spectating")
            })
            .unwrap();
        let focus = spans
            .iter()
            .find(|span| {
                span.name == "battles.spectator_focus"
                    && span.parent_span_id == control.span_context.span_id()
                    && get(span, "output.outcome").as_deref() == Some("spectating")
            })
            .unwrap();
        assert!(spans.iter().any(|span| span.name == "mercury.response"
            && span.parent_span_id == focus.span_context.span_id()
            && get(span, "rpc.method").as_deref() == Some("onSwitchViewpoint")
            && get(span, "output.delivery").as_deref() == Some("sent")));
        assert!(
            spans
                .iter()
                .any(|span| span.name == "mercury.arena_delivery"
                    && span.parent_span_id == focus.span_context.span_id()
                    && get(span, "input.element_id").as_deref() == Some("23")
                    && get(span, "output.delivery").as_deref() == Some("sent"))
        );
    }
    let partial = spans
        .iter()
        .find(|span| {
            span.name == "player_sessions.start_admin_battle"
                && get(span, "output.outcome").as_deref() == Some("launched_partial")
        })
        .unwrap();
    let zero = spans
        .iter()
        .find(|span| {
            span.name == "player_sessions.start_admin_battle"
                && get(span, "output.outcome").as_deref() == Some("preparation_failed")
                && get(span, "output.players.handoff_count").as_deref() == Some("0")
        })
        .unwrap();
    assert!(matches!(
        zero.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    assert!(spans.iter().any(|span| span.name == "admin.start_battle"
        && span.span_context.span_id() == zero.parent_span_id
        && get(span, "output.outcome").as_deref() == Some("preparation_failed")));
    assert!(
        spans
            .iter()
            .any(|span| span.name == "player_sessions.handoff_to_arena"
                && span.parent_span_id == zero.span_context.span_id()
                && get(span, "user.id") == Some(interrupted_account.to_string())
                && get(span, "output.outcome").as_deref() == Some("delivery_failed"))
    );
    assert!(!spans.iter().any(|span| span.name == "battles.activate"
        && span.parent_span_id == zero.span_context.span_id()));
    let rejected_seats = spans
        .iter()
        .filter(|span| {
            span.name == "admin.start_battle"
                && get(span, "output.outcome").as_deref() == Some("invalid_player_loadout")
                && !spans.iter().any(|child| {
                    child.name == "player_sessions.start_admin_battle"
                        && child.parent_span_id == span.span_context.span_id()
                })
        })
        .count();
    assert!(rejected_seats >= 3);
    assert_eq!(
        get(partial, "output.players.handoff_count").as_deref(),
        Some("1")
    );
    for (account_id, outcome) in [
        (interrupted_account, "delivery_failed"),
        (traced_player, "handed_off"),
    ] {
        let handoff = spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.handoff_to_arena"
                    && span.parent_span_id == partial.span_context.span_id()
                    && get(span, "user.id") == Some(account_id.to_string())
            })
            .unwrap();
        assert_eq!(get(handoff, "output.outcome").as_deref(), Some(outcome));
        assert_eq!(
            get(handoff, "ddd.bounded_context.name").as_deref(),
            Some("player_sessions")
        );
        assert!(get(handoff, "input.participant.id").is_some());
        assert!(get(handoff, "input.entity_id").is_some());
        if outcome == "delivery_failed" {
            assert!(matches!(
                handoff.status,
                opentelemetry::trace::Status::Error { .. }
            ));
        } else {
            assert!(
                spans
                    .iter()
                    .any(|delivery| delivery.name == "mercury.response"
                        && delivery.parent_span_id == handoff.span_context.span_id()
                        && get(delivery, "rpc.method").as_deref() == Some("onArenaCreated")
                        && get(delivery, "output.delivery").as_deref() == Some("sent"))
            );
        }
    }
    let stale = spans
        .iter()
        .find(|span| {
            span.name == "player_sessions.start_admin_battle"
                && get(span, "output.outcome").as_deref() == Some("player_unavailable")
                && spans.iter().any(|child| {
                    child.name == "battles.prepare"
                        && child.parent_span_id == span.span_context.span_id()
                })
        })
        .unwrap();
    assert!(
        !spans
            .iter()
            .any(|span| span.name == "player_sessions.handoff_to_arena"
                && span.parent_span_id == stale.span_context.span_id())
    );
    let options = spans
        .iter()
        .find(|span| span.name == "player_sessions.admin_battle_options")
        .expect("battle options trace");
    for (field, value) in [
        ("output.max_entrants", "30"),
        ("output.round_length.min.seconds", "300"),
        ("output.round_length.max.seconds", "1800"),
        ("output.round_length.step.seconds", "60"),
        ("output.round_length.default.seconds", "900"),
    ] {
        assert_eq!(get(options, field).as_deref(), Some(value), "{field}");
    }
    let options_parent = spans
        .iter()
        .find(|span| span.span_context.span_id() == options.parent_span_id)
        .expect("battle options HTTP handler");
    assert_eq!(options_parent.name, "admin.battle_options");
    let options_http = spans
        .iter()
        .find(|span| span.span_context.span_id() == options_parent.parent_span_id)
        .expect("battle options HTTP root");
    assert_eq!(options_http.name, "admin.http.request");
    assert_eq!(
        options_http.parent_span_id,
        SpanId::from_hex("2a70f170c9056666").unwrap()
    );
    assert_eq!(
        get(options_http, "http.response.status_code").as_deref(),
        Some("200")
    );
    verify_connector_traces(&connector_spans, &spans);
    let (battle, vehicle) = controlled_seat;
    let player_shot_control = spans
        .iter()
        .find(|span| {
            span.name == "battles.control"
                && get(span, "input.battle.id") == Some(battle.to_string())
                && get(span, "rpc.method").as_deref() == Some("vehicle_shoot")
                && spans.iter().any(|request| {
                    request.name == "game.cell_command"
                        && request.span_context.span_id() == span.parent_span_id
                        && get(request, "rpc.method").as_deref() == Some("vehicle_shoot")
                })
        })
        .expect("native shoot command reached the arena");
    let player_shot = spans
        .iter()
        .find(|span| {
            span.name == "battles.shot"
                && span.parent_span_id == player_shot_control.span_context.span_id()
        })
        .unwrap();
    assert_eq!(
        get(player_shot, "input.battle.combat_rng").as_deref(),
        Some("false")
    );
    assert_eq!(
        get(player_shot, "input.gun.dispersion_radians").as_deref(),
        Some("0")
    );
    assert_eq!(
        get(player_shot, "output.shot.deviation_radians").as_deref(),
        Some("0")
    );
    assert!(spans.iter().any(|span| span.name == "mercury.response"
        && span.parent_span_id == player_shot.span_context.span_id()
        && get(span, "rpc.method").as_deref() == Some("showTracer")
        && get(span, "output.delivery").as_deref() == Some("sent")));
    let seat_command = |request: &str, action: &str| {
        spans
            .iter()
            .find(|span| {
                span.name == "battles.bot.command"
                    && get(span, "input.battle.id") == Some(battle.to_string())
                    && get(span, "input.entity_id") == Some(vehicle.to_string())
                    && get(span, "input.request_id").as_deref() == Some(request)
                    && get(span, "input.bot.action").as_deref() == Some(action)
            })
            .unwrap_or_else(|| {
                panic!("missing {action} request {request} for seat {battle}/{vehicle}")
            })
    };
    let bot_command = seat_command("7", "fire");
    assert_eq!(get(bot_command, "output.outcome").as_deref(), Some("fired"));
    let bot_control = spans
        .iter()
        .find(|span| {
            span.name == "battles.control"
                && span.parent_span_id == bot_command.span_context.span_id()
        })
        .unwrap();
    assert_eq!(get(bot_control, "rpc.method").as_deref(), Some("fire"));
    let shot = spans
        .iter()
        .find(|span| {
            span.name == "battles.shot" && span.parent_span_id == bot_control.span_context.span_id()
        })
        .unwrap();
    assert_eq!(
        get(shot, "input.shell.velocity_mps")
            .unwrap()
            .parse::<f32>()
            .unwrap(),
        expected_launch_speed
    );
    assert!(spans.iter().any(|span| {
        span.name == "battles.bot.delivery"
            && span.parent_span_id == shot.span_context.span_id()
            && get(span, "input.bot.event").as_deref() == Some("combat")
            && get(span, "output.outcome").as_deref() == Some("delivered")
    }));
    assert!(spans.iter().any(|span| {
        span.name == "battles.bot.delivery"
            && span.parent_span_id == bot_command.span_context.span_id()
            && get(span, "input.bot.event").as_deref() == Some("command_result")
            && get(span, "output.outcome").as_deref() == Some("delivered")
    }));
    assert_eq!(
        get(seat_command("2", "aim_world"), "output.outcome").as_deref(),
        Some("invalid_aim")
    );
    let closed = spans
        .iter()
        .find(|span| {
            span.name == "battles.close_round"
                && get(span, "input.battle.id") == Some(transition_battle.to_string())
        })
        .expect("round return");
    assert_eq!(get(closed, "output.players.count").as_deref(), Some("2"));
    let garage_encoding = |team_player: &str| {
        let entrance = spans
            .iter()
            .find(|span| {
                span.name == "battles.enter"
                    && get(span, "input.battle.id") == Some(transition_battle.to_string())
                    && get(span, "input.entity_id").as_deref() == Some(team_player)
            })
            .unwrap();
        let participant = get(entrance, "input.participant.id");
        let reset = spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.return_from_battle"
                    && span.parent_span_id == closed.span_context.span_id()
                    && get(span, "input.participant.id") == participant
            })
            .unwrap();
        let enable = spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.enable"
                    && span.parent_span_id == reset.span_context.span_id()
                    && get(span, "output.outcome").as_deref() == Some("garage_created")
            })
            .unwrap();
        spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.encode_garage"
                    && span.parent_span_id == enable.span_context.span_id()
                    && get(span, "output.outcome").as_deref() == Some("encoded")
            })
            .unwrap()
    };
    let (host_encoding, teammate_encoding) = (
        garage_encoding(&host_avatar.to_string()),
        garage_encoding(&teammate_avatar.to_string()),
    );
    assert!(host_encoding.start_time <= teammate_encoding.start_time);
    assert!(teammate_encoding.end_time < host_encoding.end_time);
    let launch = spans
        .iter()
        .find(|s| {
            s.name == "player_sessions.start_admin_battle"
                && get(s, "output.outcome").as_deref() == Some("launched")
                && get(s, "input.players.custom_loadout_count").as_deref() == Some("1")
        })
        .unwrap();
    let owned_launch = spans
        .iter()
        .find(|span| {
            span.name == "player_sessions.start_admin_battle"
                && get(span, "input.players.owned_override_count").as_deref() == Some("1")
                && get(span, "output.outcome").as_deref() == Some("launched")
        })
        .unwrap();
    assert!(spans.iter().any(|span| {
        span.name == "battles.prepare"
            && span.parent_span_id == owned_launch.span_context.span_id()
            && get(span, "input.battle.max_hp").as_deref() == Some("true")
            && get(span, "input.bots.connector_count").as_deref() == Some("1")
    }));
    assert_eq!(
        get(owned_launch, "input.bots.connector_count").as_deref(),
        Some("1")
    );
    let owned_handler = spans
        .iter()
        .find(|span| span.span_context.span_id() == owned_launch.parent_span_id)
        .unwrap();
    assert_eq!(
        get(owned_handler, "input.bots.connector_count").as_deref(),
        Some("1")
    );
    let assignment = spans
        .iter()
        .find(|span| {
            span.name == "battles.bot.assign"
                && span.parent_span_id == owned_launch.span_context.span_id()
                && get(span, "output.outcome").as_deref() == Some("assigned")
        })
        .unwrap();
    assert_eq!(
        assignment.parent_span_id,
        owned_launch.span_context.span_id()
    );
    let start = spans
        .iter()
        .find(|span| {
            span.name == "battles.bot.delivery"
                && span.parent_span_id == assignment.span_context.span_id()
                && get(span, "input.bot.event").as_deref() == Some("snapshot")
        })
        .unwrap();
    assert_eq!(get(start, "output.outcome").as_deref(), Some("delivered"));
    let registered = spans
        .iter()
        .find(|span| {
            span.name == "battles.bot.register"
                && get(span, "output.outcome").as_deref() == Some("registered")
        })
        .unwrap();
    assert_eq!(
        registered.parent_span_id,
        SpanId::from_hex("3a70f170c9056666").unwrap()
    );
    let submitted = spans
        .iter()
        .find(|span| {
            span.name == "battles.bot.submit"
                && get(span, "input.request_id").as_deref() == Some("91")
                && get(span, "input.battle.id") == get(owned_launch, "output.battle.id")
        })
        .unwrap();
    let command = spans
        .iter()
        .find(|span| {
            span.name == "battles.bot.command"
                && span.parent_span_id == submitted.span_context.span_id()
        })
        .unwrap();
    assert!(spans.iter().any(|span| span.name == "battles.bot.delivery"
        && span.parent_span_id == command.span_context.span_id()
        && get(span, "output.outcome").as_deref() == Some("delivered")));
    let session = spans
        .iter()
        .find(|span| {
            span.name == "battles.bot.connect"
                && get(span, "input.bot.connector_id") == get(submitted, "input.bot.connector_id")
        })
        .unwrap();
    for request in ["90", "91"] {
        let span = spans
            .iter()
            .find(|span| {
                span.name == "battles.bot.submit"
                    && get(span, "input.request_id").as_deref() == Some(request)
                    && get(span, "input.bot.connector_id")
                        == get(submitted, "input.bot.connector_id")
            })
            .unwrap();
        assert_eq!(span.parent_span_id, session.span_context.span_id());
        assert!(!span.parent_span_is_remote);
    }
    let readiness = spans
        .iter()
        .find(|span| {
            span.name == "accounts.admin_battle_vehicle"
                && span.parent_span_id == owned_launch.span_context.span_id()
                && get(span, "input.loadout.edited").as_deref() == Some("true")
        })
        .unwrap();
    assert!(spans.iter().any(|span| {
        span.name == "accounts.edit_battle_loadout"
            && span.parent_span_id == readiness.span_context.span_id()
            && get(span, "output.vehicle.hit_points").as_deref() == Some("811")
            && get(span, "output.outcome").as_deref() == Some("prepared")
    }));
    let prefill = spans
        .iter()
        .find(|span| span.name == "accounts.owned_battle_loadout_options")
        .unwrap();
    let prefill_handler = spans
        .iter()
        .find(|span| span.span_context.span_id() == prefill.parent_span_id)
        .unwrap();
    assert_eq!(prefill_handler.name, "admin.owned_battle_loadout");
    assert_eq!(get(prefill, "input.inventory_id").as_deref(), Some("3"));
    let handler = spans
        .iter()
        .find(|s| s.span_context.span_id() == launch.parent_span_id)
        .unwrap();
    assert_eq!(handler.name, "admin.start_battle");
    let http = spans
        .iter()
        .find(|s| s.span_context.span_id() == handler.parent_span_id)
        .unwrap();
    assert_eq!(http.name, "admin.http.request");
    assert_eq!(
        http.parent_span_id,
        SpanId::from_hex("2a70f170c9056666").unwrap()
    );
    assert_eq!(get(launch, "input.bots.count").as_deref(), Some("3"));
    for span in [launch, handler] {
        assert_eq!(
            get(span, "input.players.custom_loadout_count").as_deref(),
            Some("1")
        );
        assert_eq!(
            get(span, "input.players.tactical_unit_member_count").as_deref(),
            Some("0")
        );
    }
    let player_projection = spans
        .iter()
        .find(|s| {
            s.name == "accounts.custom_battle_vehicle"
                && s.parent_span_id == launch.span_context.span_id()
                && get(s, "user.id").as_deref() == Some(account.to_string().as_str())
        })
        .unwrap();
    assert_eq!(
        get(player_projection, "output.vehicle.hit_points").as_deref(),
        Some("987")
    );
    assert_eq!(
        get(player_projection, "output.ammunition.rounds").as_deref(),
        Some("5")
    );
    for span in [launch, handler] {
        assert_eq!(
            get(span, "input.battle.parameters.count"),
            Some(parameter_count.to_string())
        );
    }
    assert!(spans.iter().any(|span| {
        span.name == "mercury.arena_snapshot"
            && get(span, "input.arena.tick").is_some()
            && get(span, "output.packet.sequence").is_some()
            && get(span, "output.delivery").as_deref() == Some("sent")
    }));
    for name in [
        "accounts.custom_battle_vehicle",
        "battles.prepare",
        "battles.activate",
    ] {
        assert!(
            spans
                .iter()
                .any(|s| s.name == name && s.parent_span_id == launch.span_context.span_id()),
            "{name}"
        );
    }
    let projected = spans
        .iter()
        .find(|s| {
            s.name == "accounts.custom_battle_vehicle"
                && s.parent_span_id == launch.span_context.span_id()
                && get(s, "input.vehicle.hit_points").as_deref() == Some("71")
        })
        .unwrap();
    assert_eq!(
        get(projected, "input.crew.perk_efficiency_min").as_deref(),
        Some("50")
    );
    assert_eq!(
        get(projected, "input.ammunition.types").as_deref(),
        Some("1")
    );
    assert_eq!(
        get(projected, "output.vehicle.hit_points").as_deref(),
        Some("71")
    );
    assert_eq!(
        get(projected, "output.ammunition.rounds").as_deref(),
        Some("0")
    );
    let mobility_value = |bot: &opentelemetry_sdk::trace::SpanData, key: &str| {
        let edits = spans
            .iter()
            .find(|span| {
                span.name == "accounts.edit_battle_loadout"
                    && span.parent_span_id == bot.span_context.span_id()
            })
            .unwrap();
        let vehicle = spans
            .iter()
            .find(|s| {
                s.name == "accounts.battle_vehicle"
                    && s.parent_span_id == edits.span_context.span_id()
            })
            .unwrap();
        let mobility = spans
            .iter()
            .find(|s| {
                s.name == "accounts.battle_mobility"
                    && s.parent_span_id == vehicle.span_context.span_id()
            })
            .unwrap();
        get(mobility, key).unwrap().parse::<f64>().unwrap()
    };
    let default_efficiency = spans
        .iter()
        .find(|s| {
            s.name == "accounts.custom_battle_vehicle"
                && s.parent_span_id == launch.span_context.span_id()
                && get(s, "input.vehicle.hit_points").is_none()
        })
        .unwrap();
    assert_eq!(
        get(projected, "input.ramming.dealt_multiplier").as_deref(),
        Some("1.5")
    );
    assert!(
        (get(projected, "output.ramming.dealt_multiplier")
            .unwrap()
            .parse::<f64>()
            .unwrap()
            - 1.65)
            .abs()
            < 1e-5
    );
    assert_eq!(
        get(projected, "output.ramming.received_multiplier").as_deref(),
        Some("0")
    );
    let speed = "output.mobility.forward_speed_mps";
    assert!(
        (mobility_value(projected, speed) - mobility_value(default_efficiency, speed) - 0.5 / 3.6)
            .abs()
            < 1e-4
    );
    assert!((mobility_value(projected, "output.ramming.damage_dealt_factor") - 1.1).abs() < 1e-5);
    assert_eq!(
        mobility_value(projected, "output.ramming.damage_received_factor"),
        0.875
    );
    assert!(
        (mobility_value(projected, "output.ramming.armor_protection_factor") - 1.5).abs() < 1e-5
    );
    assert_eq!(
        mobility_value(projected, "output.crew.hit_chance_factor"),
        0.5
    );
    let bot_options = spans
        .iter()
        .find(|s| {
            s.name == "accounts.custom_battle_loadout_options"
                && get(s, "input.vehicle_type") == get(default_efficiency, "input.vehicle_type")
        })
        .unwrap();
    assert!(get(default_efficiency, "input.ammunition.types").is_none());
    assert_eq!(
        get(default_efficiency, "output.ammunition.rounds").unwrap(),
        get(bot_options, "output.ammunition.capacity").unwrap(),
    );
    let rejected_ammunition = spans
        .iter()
        .find(|s| {
            s.name == "accounts.custom_battle_vehicle"
                && get(s, "input.ammunition.types").is_some()
                && get(s, "output.outcome").as_deref() == Some("invalid_loadout")
        })
        .unwrap();
    assert!(
        spans
            .iter()
            .any(|s| s.name == "player_sessions.start_admin_battle"
                && s.span_context.span_id() == rejected_ammunition.parent_span_id
                && get(s, "output.outcome").as_deref() == Some("invalid_bot"))
    );
    let preparation = spans
        .iter()
        .find(|s| s.name == "battles.prepare" && s.parent_span_id == launch.span_context.span_id())
        .unwrap();
    assert!(spans.iter().any(|step| step.name == "battles.hull_physics"
        && get(step, "output.physics.substeps").as_deref() == Some("6")
        && spans.iter().any(|command| command.name == "battles.control"
            && step.parent_span_id == command.span_context.span_id())));
    for (key, value) in [
        ("spotting_system", "everyone_visible"),
        ("horsepower_multiplier", "1.5"),
        ("hull_rotation_speed_multiplier", "1.25"),
        ("turret_rotation_speed_multiplier", "2.5"),
        ("friendly_fire", "true"),
        ("global_chat_enabled", "false"),
        ("auto_flip_enabled", "false"),
        ("overturn_destruction_time_seconds", "19"),
        ("reload_time_multiplier", "0.5"),
        ("shell_velocity_multiplier", "2"),
        ("disable_module_damage", "true"),
        ("speed_limit_enabled", "false"),
        ("unlimited_ammo", "true"),
        ("max_hp", "false"),
        ("regeneration", "true"),
        ("regeneration_delay_seconds", "4"),
        ("weight_multiplier", "1.25"),
        ("combat_rng", "false"),
        ("shot_radial_standard_deviation", "0.75"),
        ("shot_bullseye_radius_fraction", "0.25"),
        ("shot_bullseye_retention", "0.5"),
        ("injured_gunner_efficiency", "0.375"),
        ("fall.safe_speed_mps", "11"),
        ("fall.crew_injury_threshold_percent", "35"),
        ("ramming.damage_per_kilojoule", "0.25"),
        ("ramming.armor_absorption_per_mm", "0.5"),
    ] {
        assert_eq!(
            get(preparation, &format!("input.battle.{key}")).as_deref(),
            Some(value)
        );
    }
    assert_eq!(
        get(preparation, "input.battle.countdown.seconds").as_deref(),
        Some("2")
    );
    assert_eq!(
        get(preparation, "input.battle.track_step_height_scale").as_deref(),
        Some("0.75")
    );
    assert_eq!(
        get(preparation, "input.battle.fallback_track_height_metres").as_deref(),
        Some("1")
    );
    assert_eq!(
        get(preparation, "input.battle.gravity.mps2").as_deref(),
        Some("31")
    );
    assert_eq!(
        get(preparation, "input.battle.suspension.frequency.hz").as_deref(),
        Some("3")
    );
    assert_eq!(
        get(preparation, "input.battle.load_timeout.seconds").as_deref(),
        Some("60")
    );
    assert!(spans.iter().any(
        |s| s.name == "battles.enter" && s.parent_span_id == preparation.span_context.span_id()
    ));
    let crew_rejection = spans
        .iter()
        .find(|s| {
            s.name == "accounts.admin_battle_vehicle"
                && get(s, "output.outcome").as_deref() == Some("crew_incomplete")
        })
        .unwrap();
    assert_eq!(
        get(crew_rejection, "input.inventory_id").as_deref(),
        Some("2")
    );
    assert!(
        spans
            .iter()
            .any(|s| s.name == "player_sessions.start_admin_battle"
                && s.span_context.span_id() == crew_rejection.parent_span_id
                && get(s, "output.outcome").as_deref() == Some("crew_incomplete"))
    );
    assert!(spans.iter().any(|s| {
        s.name == "player_sessions.start_admin_battle"
            && get(s, "output.outcome").as_deref() == Some("invalid_parameters")
            && get(s, "input.battle.parameters.count").as_deref() == Some("1")
            && spans.iter().any(|parent| {
                parent.name == "admin.start_battle"
                    && parent.span_context.span_id() == s.parent_span_id
                    && get(parent, "output.outcome").as_deref() == Some("invalid_parameters")
                    && get(parent, "output.battle.invalid_fields.count").as_deref() == Some("2")
            })
    }));
    let invalid_duration = spans
        .iter()
        .find(|span| {
            span.name == "battles.prepare"
                && get(span, "output.outcome").as_deref() == Some("invalid_round_length")
        })
        .expect("Battles rejected the combined arena duration");
    assert_eq!(
        get(invalid_duration, "input.battle.countdown.seconds").as_deref(),
        Some("429496729")
    );
    assert!(
        spans
            .iter()
            .any(|launch| launch.name == "player_sessions.start_admin_battle"
                && launch.span_context.trace_id() == invalid_duration.span_context.trace_id()
                && launch.span_context.span_id() == invalid_duration.parent_span_id
                && get(launch, "output.outcome").as_deref() == Some("invalid_parameters"))
    );
    for expected in [
        "invalid_bot",
        "invalid_parameters",
        "invalid_player_loadout",
        "player_unavailable",
        "crew_incomplete",
    ] {
        assert!(
            spans.iter().any(|s| s.name == "admin.start_battle"
                && get(s, "output.outcome").as_deref() == Some(expected)),
            "{expected}"
        );
    }
    sqlx::query("DELETE FROM accounts.accounts WHERE id = $1")
        .bind(account)
        .execute(&repository.connection_pool())
        .await
        .unwrap();
}

fn assert_stopped_worker_releases_launches(
    request: impl Fn(&str, Json) -> (u16, Json) + Sync,
    players: [i64; 2],
    arena: i32,
    bot: i64,
    stop_with_pending_room: impl FnOnce(std::sync::mpsc::SyncSender<()>),
) {
    use std::time::{Duration, Instant};

    let launch = |player| {
        request(
            "POST",
            json!({
                "arena_type": arena, "duration_seconds": 300,
                "players": [{"account_id": player, "team": 1, "inventory_id": 1}],
                "bots": [{"team": 2, "loadout": {"vehicle": bot}}],
            }),
        )
    };
    let reservation_count = || {
        let (status, options) = request("GET", Json::Null);
        assert_eq!(status, 200);
        options["players"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|player| {
                players.contains(&player["id"].as_i64().unwrap())
                    && player["unavailable_reason"] == "Battle is being prepared"
            })
            .count()
    };
    let (preparing, interrupt) = telemetry_capture::interrupt_admin_preparation();
    std::thread::scope(|scope| {
        let first = scope.spawn(|| launch(players[0]));
        preparing.recv_timeout(Duration::from_secs(10)).unwrap();
        let second = scope.spawn(|| launch(players[1]));
        let deadline = Instant::now() + Duration::from_secs(10);
        while reservation_count() != 2 {
            assert!(
                Instant::now() < deadline,
                "both launches must reach preparation"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        stop_with_pending_room(interrupt);
        for pending in [first, second] {
            let (status, failure) = pending.join().unwrap();
            assert_eq!(status, 500, "{failure}");
            assert_eq!(failure["message"], "The arena could not be prepared.");
        }
    });
    assert_eq!(reservation_count(), 0);
}

fn alternative_gun(
    garage: &wot_accounts::contract::garage::GarageQueries,
    options: &Json,
    vehicle: i64,
) -> (Json, i64, Vec<u8>) {
    let stock_gun = &options["stock_modules"]["Gun"];
    let stock_turret = &options["stock_modules"]["Turret"];
    for weapon in options["weapons"].as_array().unwrap() {
        if &weapon["gun"] == stock_gun {
            continue;
        }
        for suspension in options["modules"]["Chassis"].as_array().unwrap() {
            let mut modules = json!({ "Gun": weapon["gun"] });
            if &weapon["turret"] != stock_turret {
                modules["Turret"] = weapon["turret"].clone();
            }
            if suspension["id"] != options["stock_modules"]["Chassis"] {
                modules["Chassis"] = suspension["id"].clone();
            }
            let loadout =
                serde_json::from_value(json!({"vehicle": vehicle, "modules": modules})).unwrap();
            if let Some(projected) = garage.custom_battle_vehicle(&loadout, None).unwrap() {
                return (
                    modules,
                    weapon["ammunition"][0]["id"].as_i64().unwrap(),
                    projected.descriptor,
                );
            }
        }
    }
    panic!("fixture has no compatible alternative gun");
}

fn next_bot_event(runtime: &tokio::runtime::Handle, session: &mut BotSession) -> Option<BotEvent> {
    runtime.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(5), session.recv())
            .await
            .expect("bot event arrived")
    })
}

fn wait_bot_event(
    runtime: &tokio::runtime::Handle,
    session: &mut BotSession,
    mut matches: impl FnMut(&BotEvent) -> bool,
) -> BotEvent {
    runtime.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let event = session.recv().await.expect("open bot session");
                if matches(&event) {
                    return event;
                }
            }
        })
        .await
        .expect("expected bot event arrived")
    })
}

fn wait_grpc_event(
    runtime: &tokio::runtime::Handle,
    stream: &mut tonic::Streaming<bot_api::ServerMessage>,
    predicate: impl Fn(&GrpcEvent) -> bool,
) -> (Option<bot_api::Seat>, GrpcEvent) {
    runtime
        .block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let message = stream.message().await.unwrap().expect("bot stream closed");
                    let event = message.message.unwrap();
                    if predicate(&event) {
                        break (message.seat, event);
                    }
                }
            })
            .await
        })
        .expect("bot event timed out")
}

pub(super) fn connect_bot(
    runtime: &tokio::runtime::Handle,
    address: std::net::SocketAddr,
    name: &str,
    stream_window: Option<u32>,
) -> (
    tokio::sync::mpsc::Sender<bot_api::ClientMessage>,
    tonic::Streaming<bot_api::ServerMessage>,
    bot_api::Registered,
) {
    let (outbox, mut grpc) = runtime.block_on(async {
        let channel = tonic::transport::Endpoint::from_shared(format!("http://{address}"))
            .unwrap()
            .initial_stream_window_size(stream_window)
            .connect()
            .await
            .unwrap();
        let mut client = BotConnectorClient::new(channel);
        let (outbox, input) = tokio::sync::mpsc::channel(16);
        outbox
            .send(bot_api::ClientMessage {
                message: Some(client_message::Message::Register(bot_api::Register {
                    display_name: name.into(),
                })),
            })
            .await
            .unwrap();
        let mut request = tonic::Request::new(ReceiverStream::new(input));
        request.metadata_mut().insert(
            "traceparent",
            "00-38c2a78c107b11efaef448210f071ee0-3a70f170c9056666-01"
                .parse()
                .unwrap(),
        );
        (outbox, client.open(request).await.unwrap().into_inner())
    });
    let (_, GrpcEvent::Registered(registered)) = wait_grpc_event(runtime, &mut grpc, |event| {
        matches!(event, GrpcEvent::Registered(_))
    }) else {
        unreachable!()
    };
    (outbox, grpc, registered)
}

fn exercise_spectator_viewpoints(peer: &mut Peer, script: &ScriptDispatch, allies: &[u32]) {
    use wot_platform::mercury::app::entity::{EntityId, ScriptType};
    let assert_parked_position = |peer: &Peer, target| {
        let vehicle = peer
            .arena_entities
            .iter()
            .find(|entity| entity.entity_id == target)
            .unwrap();
        let position = peer.positions.get(&target).unwrap_or(&vehicle.position);
        assert!(
            peer.spectator_world_position.distance(*position) < 2.0,
            "detached Avatar at {:?} should be near parked vehicle {target} at {position:?}",
            peer.spectator_world_position
        );
    };
    let own = peer.cell.as_ref().unwrap().vehicle_id;
    let avatar = script.entity_from_name("Avatar").unwrap().1;
    peer.command(script, "setClientReady", vec![]);
    peer.until(script, |peer| !peer.spectator_bindings.is_empty());
    let initial = peer.spectator_bindings[0];
    assert!(allies.contains(&initial));
    assert_parked_position(peer, initial);
    let target = *allies.iter().find(|&&id| id != initial).unwrap();
    for (name, requested, expected) in [
        ("switchViewPointOrBindToVehicle", target, target),
        ("bindToVehicle", initial, initial),
        ("bindToVehicle", 0, own),
    ] {
        let method = avatar
            .cell_methods
            .iter()
            .find(|method| &*method.name == name)
            .unwrap();
        let id = EntityId(requested).into_value(method.args.last().unwrap());
        let args = if name == "bindToVehicle" {
            vec![id]
        } else {
            vec![Value::UInt8(0), id]
        };
        let start = peer.spectator_bindings.len();
        peer.cell_command(script, name, args);
        peer.until_with_diagnostics(
            script,
            |peer| peer.spectator_bindings.get(start) == Some(&expected),
            |_| format!(" (waiting for {name} to switch camera to vehicle {expected})"),
        );
        assert_parked_position(peer, expected);
    }
}
