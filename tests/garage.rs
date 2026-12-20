#[path = "support/admin_battle_flow.rs"]
mod admin_battle_flow;
#[path = "support/ammunition_flow.rs"]
mod ammunition_flow;
#[path = "support/battle_chat_flow.rs"]
mod battle_chat_flow;
#[path = "support/camouflage_flow.rs"]
mod camouflage_flow;
#[path = "support/consumables_flow.rs"]
mod consumables_flow;
#[path = "support/crew_flow.rs"]
mod crew_flow;
#[path = "support/depot_flow.rs"]
mod depot_flow;
#[path = "support/directives_flow.rs"]
mod directives_flow;
#[path = "support/equipment_flow.rs"]
mod equipment_flow;
#[path = "support/garage_peer.rs"]
mod garage_peer;
#[path = "support/garage_persistence.rs"]
mod garage_persistence;
#[path = "support/grants_flow.rs"]
mod grants_flow;
#[path = "support/messenger_flow.rs"]
mod messenger_flow;
#[path = "support/modules_flow.rs"]
mod modules_flow;
#[path = "support/vehicle_sales_flow.rs"]
mod vehicle_sales_flow;
#[path = "support/vehicles_flow.rs"]
mod vehicles_flow;
use garage_peer::Peer;
#[path = "support/player_actions.rs"]
mod player_actions;
use player_actions::{enter_garage, refresh_cache, request_ticket, sync_garage, update_garage};
use wot_screenplay::Actor;
#[path = "support/player_fixture.rs"]
mod player_fixture;
#[path = "support/random_battle_flow.rs"]
mod random_battle_flow;
#[path = "support/session_flow.rs"]
mod session_flow;
#[path = "support/social_flow.rs"]
mod social_flow;
#[path = "support/store_flow.rs"]
mod store_flow;
#[path = "support/telemetry_capture.rs"]
mod telemetry_capture;
#[path = "support/training_room_flow.rs"]
mod training_room_flow;
#[path = "support/web_flow.rs"]
mod web_flow;
#[path = "support/xmpp_flow.rs"]
mod xmpp_flow;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use wot_accounts::test_support::{AccountRepository, Accounts, GarageCatalog};
use wot_platform::client_formats::pickle::Value as Pickle;
use wot_platform::mercury::app::{
    dispatch::ScriptDispatch,
    login::element::{LoginError, LoginResponse},
};
use wot_platform::mercury::script::Value;
use wot_player_sessions::{Gateway, GatewayConfig};
use wot_resources::catalog::CustomizationTable;

fn dict(value: &Pickle, name: &str) -> Pickle {
    let Pickle::Dict(dict) = value else {
        panic!("Not a dict")
    };
    dict[&Pickle::Bytes(name.as_bytes().to_vec())].clone()
}

fn account_version(script: &ScriptDispatch) -> (&str, &str) {
    let property = script
        .script
        .interfaces
        .iter()
        .find(|interface| &*interface.name == "AccountVersion")
        .unwrap()
        .properties
        .iter()
        .find(|property| property.name.starts_with("requiredVersion_"))
        .unwrap();
    (&property.name, property.default.as_deref().unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR; uses temporary accounts in that database"]
async fn postgres_to_plaintext_garage_with_isolated_clients() {
    let exporter = telemetry_capture::exporter();
    let server = player_fixture::TestServer::from_environment();
    let resources = server.session_resources();
    let repository = server.repository(4).await;
    let suffix = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
    let first = format!("plain_{suffix}_a@example.test");
    let second = format!("plain_{suffix}_b@example.test");
    let host = player_fixture::insert_player(
        &repository,
        &first,
        "Plaintext host",
        "password-a",
        &resources.starter,
    )
    .await
    .unwrap();
    let guest = player_fixture::insert_player(
        &repository,
        &second,
        "Plaintext guest",
        "password-b",
        &["germany:G12_Ltraktor".into()],
    )
    .await
    .unwrap();
    let gateway = Gateway::bind(
        wot_battles::mercury::bind,
        GatewayConfig {
            login_bind: "127.0.0.1:0".parse().unwrap(),
            base_bind: "0.0.0.0:0".parse().unwrap(),
            advertised_base: None,
            private_key: None,
            max_clients: 2,
            max_pending: 4,
            training_room_visible: false,
            periphery_id: 250,
        },
        &resources.bundle,
        player_fixture::gateway_accounts(&repository, &resources.catalog),
        wot_social::postgres::service(
            repository.connection_pool(),
            wot_accounts::test_support::directory(repository.connection_pool()),
        ),
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    let (login, _) = gateway.addresses().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = tokio::task::spawn_blocking(move || gateway.run(worker_stop));
    let script = resources.script.as_ref();
    let email = first.clone();
    let result = tokio::task::spawn_blocking(move || {
        assert!(matches!(
            Peer::login(login, &email, "wrong", None),
            LoginResponse::Error(LoginError::InvalidPassword, _)
        ));
        let mut host_peer = player_actions::player("Host");
        host_peer.attempts_to(enter_garage(script, login, &email, "password-a"));
        assert_eq!(
            host_peer.asks(|peer| peer.training_room_visible),
            Some(false)
        );
        host_peer.attempts_to(|peer| training_room_flow::exercise(peer, script, host, 1, false));
        let mut guest_peer = player_actions::player("Guest");
        guest_peer.attempts_to(enter_garage(script, login, &second, "password-b"));
        let host_cache = host_peer.attempts_to(sync_garage(script));
        let guest_cache = guest_peer.attempts_to(sync_garage(script));
        assert_ne!(
            dict(&host_cache, "inventory"),
            dict(&guest_cache, "inventory")
        );
        host_peer.attempts_to(Peer::disconnect);
        guest_peer.attempts_to(Peer::disconnect);
    })
    .await;
    stop.store(true, Ordering::Relaxed);
    worker.await.unwrap().unwrap();
    sqlx::query("DELETE FROM accounts.accounts WHERE id IN ($1, $2)")
        .bind(host)
        .bind(guest)
        .execute(&repository.connection_pool())
        .await
        .unwrap();
    result.unwrap();
    let spans = exporter.get_finished_spans().unwrap();
    telemetry_capture::assert_request_metadata(&spans, &["game.authenticate", "game.command"]);
    telemetry_capture::assert_player_spans(&spans, host, &first, "Plaintext host");
    telemetry_capture::assert_garage_bootstrap(&spans, host, false, script);
    training_room_flow::assert_traces(&spans, host, guest, false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR; uses temporary accounts in that database"]
async fn postgres_to_encrypted_garage_with_isolated_clients() {
    player_fixture::server_operator()
        .attempts_to_async(async |server| exercise_encrypted_garage(server).await)
        .await;
}

async fn exercise_encrypted_garage(server: &player_fixture::TestServer) {
    let exporter = telemetry_capture::exporter();
    let resources = server.resources();
    let repository = server.repository(8).await;
    let prefix = format!(
        "test_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let first = format!("{prefix}_a");
    let second = format!("{prefix}_b@example.test");
    let training_room_available = resources.has_arena_definitions();
    let training_battle_available =
        training_room_available && resources.has_terrain(training_room_flow::BATTLE_GEOMETRY);
    let training_fixture =
        training_battle_available.then(|| training_room_flow::battle_fixture(&resources));
    let cosmetic_fixtures = camouflage_flow::CosmeticFixtures::from_resources(&resources);
    let tank_a = "usa:A01_T1_Cunningham".to_string();
    let tank_b = "germany:G12_Ltraktor".to_string();
    player_fixture::insert_player(
        &repository,
        &first,
        "TestPlayerA",
        "password-a",
        std::slice::from_ref(&tank_a),
    )
    .await
    .unwrap();
    player_fixture::insert_player(
        &repository,
        &second,
        "TestPlayerB",
        "password-b",
        std::slice::from_ref(&tank_b),
    )
    .await
    .unwrap();
    let equipment_player = format!("{prefix}_equipment@example.test");
    player_fixture::insert_player(
        &repository,
        &equipment_player,
        "EquipmentPlayer",
        "password-equipment",
        &[
            "ussr:R04_T-34".into(),
            tank_a.clone(),
            "ussr:R111_ISU130".into(),
            "poland:Pl14_4TP".into(),
            "france:F01_RenaultFT".into(),
        ],
    )
    .await
    .unwrap();
    let accounts = Accounts::new(repository.clone());
    let equipment_account = accounts
        .authenticate(&equipment_player, "password-equipment".into())
        .await
        .unwrap()
        .unwrap()
        .id;
    let offline_visitor = if training_battle_available {
        let name = format!("{prefix}_visitor@example.test");
        player_fixture::insert_player(
            &repository,
            &name,
            "TrainingVisitor",
            "password-visitor",
            std::slice::from_ref(&tank_b),
        )
        .await
        .unwrap();
        let id = accounts
            .authenticate(&name, "password-visitor".into())
            .await
            .unwrap()
            .unwrap()
            .id;
        Some((name, id))
    } else {
        None
    };
    let visitor_account = offline_visitor.as_ref().map(|(_, id)| *id);
    assert!(
        accounts
            .authenticate(&first, "wrong-password".into())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        accounts
            .authenticate("missing-account", "password-a".into())
            .await
            .unwrap()
            .is_none()
    );
    let a = accounts
        .authenticate(&first, "password-a".into())
        .await
        .unwrap()
        .unwrap();
    let b = accounts
        .authenticate(&second, "password-b".into())
        .await
        .unwrap()
        .unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(a.vehicles[0].catalog_key, tank_a);
    let pool = sqlx::PgPool::connect(&server.database_url).await.unwrap();
    sqlx::query("UPDATE accounts.accounts SET progression = jsonb_set(progression, '{depot}', $2), equipment_components = 150, bonds = 10000 WHERE id=$1")
        .bind(equipment_account)
        .bind(sqlx::types::Json(equipment_flow::reward_stock()))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE accounts.accounts SET progression = jsonb_set(progression, '{unlocks}', to_jsonb(ARRAY[$2::integer])), free_xp = 1000000 WHERE id=$1")
        .bind(b.id)
        .bind(vehicles_flow::M14_41)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE accounts.accounts SET credits=1234 WHERE id=$1")
        .bind(a.id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE accounts.owned_vehicles SET inventory_id=42 WHERE account_id=$1")
        .bind(a.id)
        .execute(&pool)
        .await
        .unwrap();
    if cosmetic_fixtures.has_extension_styles {
        sqlx::query("INSERT INTO accounts.owned_vehicles (account_id, inventory_id, catalog_key) VALUES ($1, 43, 'uk:GB158_Executor')")
            .bind(a.id)
            .execute(&pool)
            .await
            .unwrap();
    }
    assert!(
        repository
            .credentials(&first)
            .await
            .unwrap()
            .unwrap()
            .1
            .starts_with("$argon2id$")
    );
    let (training_vehicle_id, guest_vehicle_id) =
        garage_persistence::verify_concurrent_settings(server, &accounts, &repository, a.id, b.id)
            .await;
    let mut catalog = GarageCatalog::load_with_store_terms(
        resources.clone(),
        &[tank_a.clone(), tank_b],
        wot_accounts::contract::StoreCatalogTerms {
            directive_category: |_, _| None,
            ..wot_store::contract::CATALOG_TERMS
        },
    )
    .unwrap();
    // The native directive Buy and Apply flow below must work outside the Store assortment.
    use wot_accounts::contract::StoreCategory;
    assert!(!catalog.store_offers().iter().any(|offer| matches!(
        offer.category,
        StoreCategory::CrewDirectives | StoreCategory::EquipmentDirectives
    )));
    if training_battle_available {
        // The Lakeville shot must hit a particular part at over 565 m with combat RNG enabled.
        catalog.set_fixture_stock_gun_dispersion(&tank_a, 1.0e-6);
    }
    let catalog = Arc::new(catalog);
    let has_camouflage = resources
        .customization()
        .contains(CustomizationTable::Camouflages);
    let script = Arc::new(ScriptDispatch::new(
        wot_platform::mercury::script::load(&resources).unwrap(),
    ));
    let private_key = Arc::new(rsa::RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap());
    let public_key = Arc::new(rsa::RsaPublicKey::from(private_key.as_ref()));
    let roster_failure = social_flow::RosterReadFailure::new(
        wot_accounts::test_support::directory(repository.connection_pool()),
    );
    let garage_capacity = if training_room_available { 3 } else { 2 };
    let mut gateway = Gateway::bind(
        wot_battles::mercury::bind,
        GatewayConfig {
            login_bind: "127.0.0.1:0".parse().unwrap(),
            base_bind: "0.0.0.0:0".parse().unwrap(),
            advertised_base: Some("198.51.100.1:30017".parse().unwrap()),
            private_key: Some(private_key),
            max_clients: garage_capacity,
            max_pending: 4,
            training_room_visible: true,
            periphery_id: 250,
        },
        &resources,
        player_fixture::gateway_accounts(&repository, &catalog),
        wot_social::postgres::service(repository.connection_pool(), roster_failure.clone()),
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    let handoff_disconnects = gateway.handoff_disconnects();
    let metrics = telemetry_capture::GatewayMetrics::attach(&mut gateway);
    metrics.assert_snapshot(0, 0, false);
    let store = training_battle_available.then(|| {
        let store = gateway
            .configure_store("http://127.0.0.1:8081".to_owned())
            .unwrap();
        let accounts = player_fixture::gateway_accounts(&repository, &catalog);
        wot_store::contract::router(wot_store::contract::Store::new(
            accounts.accounts,
            accounts.catalog,
            store,
        ))
    });
    let (login, base) = gateway.addresses().unwrap();
    let grants = gateway.player_grants();
    let runtime = tokio::runtime::Handle::current();
    let chat_address = std::net::SocketAddr::new("127.0.0.1".parse().unwrap(), base.port());
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = tokio::task::spawn_blocking(move || gateway.run(worker_stop));
    let roster_pool = pool.clone();
    let first_peer_name = first.clone();
    let bootstrap_script = script.clone();
    let result = tokio::task::spawn_blocking(move || {
        assert!(matches!(
            Peer::login(login, &first_peer_name, "wrong", Some(public_key.clone())),
            LoginResponse::Error(LoginError::InvalidPassword, _)
        ));
        let sign_in = |name, username: &str, password: &str| {
            let mut player = Actor::named(name).who_can(Peer::new(Some(public_key.clone())));
            player.attempts_to(enter_garage(&script, login, username, password));
            player
        };
        let mut first_peer = sign_in("Host", &first_peer_name, "password-a").into_ability();
        metrics.assert_snapshot(1, 0, false);
        assert_eq!(first_peer.training_room_visible, Some(true));
        training_room_flow::exercise(
            &mut first_peer,
            &script,
            a.id,
            training_vehicle_id,
            training_room_available,
        );
        let mut second_peer = sign_in("Guest", &second, "password-b").into_ability();
        let mut invite_peer = if training_room_available {
            let mut peer =
                sign_in("Invitee", &equipment_player, "password-equipment").into_ability();
            training_room_flow::exercise_shared(
                &mut first_peer,
                &mut second_peer,
                &script,
                a.id,
                b.id,
                &mut peer,
                equipment_account,
            );
            Some(peer)
        } else {
            None
        };
        social_flow::exercise(
            &mut first_peer,
            &mut second_peer,
            &script,
            a.id,
            b.id,
            &roster_failure,
        );
        social_flow::assert_roster_capacity(
            &mut first_peer,
            &script,
            &roster_pool,
            a.id,
            b.id,
            equipment_account,
        );
        xmpp_flow::exercise(
            &mut first_peer,
            &mut second_peer,
            &script,
            chat_address,
            [a.id, b.id, equipment_account],
            &roster_pool,
            &roster_failure,
        );
        assert!(matches!(
            Peer::login(login, &first_peer_name, "wrong", Some(public_key.clone())),
            LoginResponse::Error(LoginError::InvalidPassword, _)
        ));
        first_peer.command(
            &script,
            "doCmdInt3",
            vec![
                Value::Int16(220),
                Value::Int16(100),
                Value::Int64(0),
                Value::Int64(0),
                Value::Int64(0),
            ],
        );
        first_peer.until(&script, |p| p.has_resource(220));
        let mut pending =
            Actor::named("Superseded host").who_can(Peer::new(Some(public_key.clone())));
        let superseded = pending.attempts_to(request_ticket(login, &first_peer_name, "password-a"));
        session_flow::assert_kicked(&mut first_peer, &script);
        let replacement = sign_in("Replacement host", &first_peer_name, "password-a");
        pending.attempts_to(|peer| peer.assert_handoff_rejected(&superseded));
        if let Some(peer) = &mut invite_peer {
            peer.disconnect();
        }
        let mut first_peer = replacement.into_ability();
        if training_room_available {
            training_room_flow::assert_room_gone(&mut first_peer, &script, training_vehicle_id);
            training_room_flow::assert_room_gone(&mut second_peer, &script, training_vehicle_id);
            training_room_flow::assert_empty_list(&mut second_peer, &script);
        }
        let store_after_battle =
            if let (Some(fixture), Some(router), Some((visitor_name, visitor_id))) =
                (training_fixture, store, offline_visitor)
            {
                equipment_flow::full_cache(&mut second_peer, &script);
                let shop_url = second_peer.shop_url.clone().unwrap();
                let token = shop_url.split_once('#').unwrap().1;
                let check_store = |phase, status| {
                    runtime.block_on(store_flow::assert_catalog_access(
                        &router, token, phase, status,
                    ));
                };
                check_store(1, axum::http::StatusCode::OK);
                let room_id = training_room_flow::exercise_battle(
                    &mut first_peer,
                    training_vehicle_id,
                    &mut second_peer,
                    guest_vehicle_id,
                    &script,
                    fixture,
                    visitor_id,
                    |room_id| {
                        metrics.assert_snapshot(2, 1, true);
                        check_store(2, axum::http::StatusCode::UNAUTHORIZED);
                        let mut visitor =
                            sign_in("Training visitor", &visitor_name, "password-visitor")
                                .into_ability();
                        training_room_flow::join_during_battle(
                            &mut visitor,
                            &script,
                            room_id,
                            a.id,
                        );
                        visitor.disconnect();
                    },
                );
                metrics.assert_snapshot(2, 0, true);
                Some((router, shop_url, room_id))
            } else {
                None
            };
        let sync = |id, cmd| {
            vec![
                Value::Int16(id),
                Value::Int16(cmd),
                Value::Int64(0),
                Value::Int64(0),
                Value::Int64(0),
            ]
        };
        let first_before = first_peer.methods.len();
        first_peer.command(&script, "doCmdInt3", sync(221, 100));
        second_peer.command(&script, "doCmdInt3", sync(221, 100));
        first_peer.until(&script, |p| p.has_resource(221));
        second_peer.until(&script, |p| p.has_resource(221));
        if let Some((router, shop_url, room_id)) = store_after_battle {
            first_peer.until(&script, |p| {
                p.methods[first_before..].iter().any(|(name, args)| {
                    name == "onPrebattleJoined" && args[0].as_i64() == Some(room_id)
                })
            });
            xmpp_flow::assert_roster_available_after_battle(
                &mut second_peer,
                &script,
                chat_address,
                b.id,
            );
            let token = shop_url.split_once('#').unwrap().1;
            runtime.block_on(store_flow::assert_catalog_access(
                &router,
                token,
                3,
                axum::http::StatusCode::OK,
            ));
            assert!(second_peer.shop_url.as_deref() == Some(shop_url.as_str()));
        }
        let first_cache = first_peer.resource(221);
        let second_cache = second_peer.resource(221);
        assert_eq!(dict(&first_cache, "rev"), Pickle::I64(3));
        assert_eq!(dict(&second_cache, "rev"), Pickle::I64(1));
        assert_eq!(
            dict(&dict(&first_cache, "stats"), "credits"),
            Pickle::I64(1234)
        );
        let Pickle::Dict(inventory) = dict(&first_cache, "inventory") else {
            panic!("inventory dict")
        };
        let Pickle::Dict(descriptors) = dict(&inventory[&Pickle::I64(1)], "compDescr") else {
            panic!("vehicle descriptors")
        };
        assert!(descriptors.contains_key(&Pickle::I64(42)));
        assert_ne!(
            dict(&first_cache, "inventory"),
            dict(&second_cache, "inventory")
        );
        first_peer.command(
            &script,
            "doCmdInt3",
            vec![
                Value::Int16(224),
                Value::Int16(100),
                Value::Int64(3),
                Value::Int64(0),
                Value::Int64(0),
            ],
        );
        first_peer.until(&script, |p| p.responses.contains(&(224, 0)));
        assert!(
            !first_peer.has_resource(224),
            "Current revision must finish sync, not start another full stream"
        );
        first_peer.command(
            &script,
            "doCmdIntArr",
            vec![
                Value::Int16(225),
                Value::Int16(1600),
                Value::Seq(vec![Value::Int32(12), Value::Int32(22)]),
            ],
        );
        first_peer.until(&script, |p| p.responses.contains(&(225, 0)));
        first_peer.command(&script, "doCmdInt3", sync(226, 100));
        first_peer.until(&script, |p| p.has_resource(226));
        assert_eq!(dict(&first_peer.resource(226), "rev"), Pickle::I64(4));
        first_peer.command(&script, "doCmdInt3", sync(222, 300));
        first_peer.command(&script, "doCmdInt3", sync(223, 600));
        first_peer.until(&script, |p| p.has_resource(222) && p.has_resource(223));
        let shop = first_peer.resource(222);
        assert_eq!(
            dict(&shop, "slotsPrices"),
            wot_platform::pickle!((12, [("credits", 250000)]))
        );
        assert_eq!(first_peer.resource(223), wot_platform::pickle!((1, [])));
        first_peer.command(
            &script,
            "doCmdNoArgs",
            vec![Value::Int16(228), Value::Int16(12345)],
        );
        first_peer.command(&script, "doCmdInt3", sync(202, 12345));
        first_peer.command(&script, "doCmdInt3", sync(227, 12345));
        first_peer.until(&script, |p| p.responses.contains(&(227, -1)));
        let mut buyer = Actor::named("Vehicle buyer").who_can(second_peer);
        let module_cache = buyer.attempts_to(update_garage(
            &script,
            modules_flow::exercise,
            &[vehicles_flow::exercise, crew_flow::exercise],
        ));
        let module_cache = buyer.attempts_to(|peer| {
            vehicles_flow::buy_slot(&mut first_peer, peer, &script, &module_cache, &shop)
        });
        let module_cache = buyer
            .attempts_to(|peer| vehicles_flow::buy_with_consumables(peer, &script, &module_cache));

        let mut last_cache =
            ammunition_flow::exercise(&mut first_peer, &script, a.id, &roster_pool);
        if has_camouflage {
            last_cache =
                camouflage_flow::exercise(&mut first_peer, &script, &last_cache, cosmetic_fixtures);
        }
        if cosmetic_fixtures.has_attachments {
            last_cache = camouflage_flow::exercise_attachments(
                &mut first_peer,
                &script,
                &last_cache,
                |grant| runtime.block_on(grants.grant(a.id, grant)),
            );
        }
        if cosmetic_fixtures.has_stat_trackers {
            last_cache = camouflage_flow::exercise_stat_tracker(
                &mut first_peer,
                &script,
                &last_cache,
                |grant| runtime.block_on(grants.grant(a.id, grant)),
            );
        }
        xmpp_flow::exercise_game_disconnect(&mut first_peer, &script, chat_address, a.id);
        buyer.attempts_to(|peer| social_flow::wait_presence(peer, &script, a.id, false));
        std::thread::sleep(std::time::Duration::from_millis(250));
        let mut host = sign_in("Returning host", &first_peer_name, "password-a");
        buyer.attempts_to(|peer| social_flow::wait_presence(peer, &script, a.id, true));
        buyer.attempts_to(Peer::disconnect);
        std::thread::sleep(std::time::Duration::from_millis(250));
        let mut guest = sign_in("Returning guest", &second, "password-b");
        assert_eq!(guest.attempts_to(refresh_cache(&script, 415)), module_cache);
        assert_eq!(host.attempts_to(refresh_cache(&script, 221)), last_cache);
        if training_battle_available {
            handoff_disconnects.disconnect_next(a.id);
            handoff_disconnects.disconnect_next(b.id);
            training_room_flow::retry_training_battle_after_garage_change(
                host.ability_mut(),
                guest.ability_mut(),
                &script,
                training_vehicle_id,
                guest_vehicle_id,
            );
            metrics.assert_snapshot(0, 0, true);
        } else {
            guest.attempts_to(Peer::disconnect);
            host.attempts_to(Peer::disconnect);
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
        let mut mechanic = sign_in("Equipment player", &equipment_player, "password-equipment");
        let final_cache = mechanic.attempts_to(update_garage(
            &script,
            equipment_flow::exercise,
            &[
                depot_flow::exercise,
                directives_flow::exercise,
                consumables_flow::exercise,
                crew_flow::accelerated_training,
                vehicle_sales_flow::exercise,
                equipment_flow::exercise_special_equipment,
                equipment_flow::exercise_disassembly,
                equipment_flow::exercise_bounty_upgrade,
                equipment_flow::exercise_experimental_upgrade,
            ],
        ));
        mechanic.attempts_to(Peer::disconnect);
        std::thread::sleep(std::time::Duration::from_millis(250));
        let mut returning = sign_in(
            "Returning equipment player",
            &equipment_player,
            "password-equipment",
        );
        assert_eq!(returning.attempts_to(sync_garage(&script)), final_cache);
        returning.attempts_to(Peer::disconnect);
    })
    .await;
    stop.store(true, Ordering::Relaxed);
    worker.await.unwrap().unwrap();
    if result.is_ok() {
        let spans = exporter.get_finished_spans().unwrap();
        telemetry_capture::assert_player_spans(&spans, a.id, &first, "TestPlayerA");
        telemetry_capture::assert_request_metadata(
            &spans,
            &["game.authenticate", "game.command", "xmpp.request"],
        );
        telemetry_capture::assert_unimplemented_command_traces(&spans, a.id);
        telemetry_capture::assert_unimplemented_chat_traces(&spans, a.id);
        telemetry_capture::assert_friendship_traces(&spans, a.id, b.id);
        telemetry_capture::assert_contact_traces(&spans, a.id, b.id, equipment_account);
        telemetry_capture::assert_garage_bootstrap(&spans, a.id, true, &bootstrap_script);
        training_room_flow::assert_traces(&spans, a.id, b.id, training_room_available);
        if let Some(fixture) = training_fixture {
            training_room_flow::assert_battle_traces(&spans, a.id, b.id, fixture);
            store_flow::assert_battle_catalog_traces(&spans, b.id);
        }
        telemetry_capture::assert_operation_traces(&spans, a.id, b.id, garage_capacity);
        telemetry_capture::assert_equipment_traces(&spans, equipment_account);
        crew_flow::assert_crew_traces(&spans, equipment_account, b.id);
        vehicles_flow::assert_progression_writes(&spans, b.id, equipment_account);
        if has_camouflage {
            camouflage_flow::assert_traces(&spans, a.id, cosmetic_fixtures);
        }
    }
    let fresh_pool = wot_server_runtime::test_support::connect_database(&server.database_url, 2)
        .await
        .unwrap();
    let fresh_social = wot_social::postgres::service(
        fresh_pool.clone(),
        wot_accounts::test_support::directory(fresh_pool),
    );
    if result.is_ok() {
        vehicle_sales_flow::verify_storage(&repository, &catalog, equipment_account).await;
        let mut operator =
            Actor::named("Garage operator").who_can(garage_persistence::StoredGarages {
                server,
                repository: &repository,
                pool: &pool,
                catalog: &catalog,
            });
        let expected_revision = cosmetic_fixtures.expected_revision(has_camouflage);
        let stored = operator
            .asks_async(async |storage| storage.restore_host(a.id, expected_revision).await)
            .await;
        operator
            .attempts_to_async(async |storage| {
                storage
                    .verify_vehicle_progression(b.id, &resources, training_battle_available)
                    .await
            })
            .await;
        operator
            .attempts_to_async(async |storage| storage.verify_ammunition_writes(stored).await)
            .await;
        garage_persistence::verify_conversation_history(&fresh_social, a.id, b.id).await;
    }
    let pool = sqlx::PgPool::connect(&server.database_url).await.unwrap();
    let mut fixture_accounts = vec![a.id, b.id, equipment_account];
    fixture_accounts.extend(visitor_account);
    sqlx::query("DELETE FROM accounts.accounts WHERE id = ANY($1)")
        .bind(fixture_accounts)
        .execute(&pool)
        .await
        .unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "Requires WOT_TEST_DATABASE_URL; closes an isolated pool to verify database error telemetry"]
async fn database_failure_records_sql_error_status_and_metrics() {
    telemetry_capture::exporter();
    let mut operator =
        Actor::named("Database operator").who_can(std::env::var("WOT_TEST_DATABASE_URL").unwrap());
    operator
        .attempts_to_async(async |url| telemetry_capture::assert_database_failure(url).await)
        .await;
}
