use super::{Peer, Pickle, Value, dict, equipment_flow, player_fixture, telemetry_capture};
use opentelemetry_sdk::trace::SpanData;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use wot_accounts::contract::{
    GrantCurrency, GrantOperationId, PlayerGrant,
    garage::{GarageCommands, GrantCommit},
};
use wot_accounts::test_support::{GarageCatalog, PostgresAccounts};
use wot_platform::mercury::{app::dispatch::ScriptDispatch, script::StringValue};
use wot_player_sessions::{Gateway, GatewayConfig};

pub fn assert_kicked(peer: &mut Peer, script: &ScriptDispatch) {
    peer.until(script, |p| {
        p.methods
            .iter()
            .any(|(name, _)| name.ends_with("onKickedFromServer"))
    });
    let (_, args) = peer
        .methods
        .iter()
        .find(|(name, _)| name.ends_with("onKickedFromServer"))
        .unwrap();
    assert_eq!(
        *args,
        vec![
            Value::String(StringValue::String(
                "#system_messages:login_to_other_game_wot".into()
            )),
            Value::UInt8(1),
            Value::UInt32(0),
        ]
    );
}

struct SessionFixture {
    gateway: Gateway,
    garage: GarageCommands,
    repository: PostgresAccounts,
    script: ScriptDispatch,
    username: String,
    account_id: i64,
}

async fn session_fixture(max_clients: usize) -> SessionFixture {
    let url = std::env::var("WOT_TEST_DATABASE_URL").unwrap();
    let directory = std::env::var("WOT_RESOURCE_DIR").unwrap();
    let resources = wot_resources::ResourceBundle::open(Path::new(&directory)).unwrap();
    let repository = PostgresAccounts::new(
        wot_server_runtime::test_support::connect_database(&url, 6)
            .await
            .unwrap(),
    );
    let username = format!(
        "garage_{}",
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    let starter = ["usa:A01_T1_Cunningham".to_owned()];
    let account_id = player_fixture::insert_player(
        &repository,
        &username,
        "Replacement test",
        "takeover",
        &starter,
    )
    .await
    .unwrap();
    let catalog = Arc::new(GarageCatalog::load(resources.clone(), &starter).unwrap());
    let script = ScriptDispatch::new(wot_platform::mercury::script::load(&resources).unwrap());
    let accounts = player_fixture::gateway_accounts(&repository, &catalog);
    let garage = accounts.garage.clone();
    let gateway = Gateway::bind(
        wot_battles::mercury::bind,
        GatewayConfig {
            training_room_visible: true,
            periphery_id: 250,
            login_bind: "127.0.0.1:0".parse().unwrap(),
            base_bind: "127.0.0.1:0".parse().unwrap(),
            advertised_base: None,
            private_key: None,
            max_clients,
            max_pending: 4,
        },
        &resources,
        accounts,
        wot_social::postgres::service(
            repository.connection_pool(),
            wot_accounts::test_support::directory(repository.connection_pool()),
        ),
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    SessionFixture {
        gateway,
        garage,
        repository,
        script,
        username,
        account_id,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR"]
async fn overlapping_logins_refresh_only_the_account_whose_garage_changed() {
    let exporter = telemetry_capture::exporter();
    let SessionFixture {
        gateway,
        repository,
        script,
        username,
        account_id,
        ..
    } = session_fixture(2).await;
    let other_name = format!("{username}_other");
    let other_id = player_fixture::insert_player(
        &repository,
        &other_name,
        "Unrelated player",
        "takeover",
        &["usa:A01_T1_Cunningham".to_owned()],
    )
    .await
    .unwrap();
    let (login, _) = gateway.addresses().unwrap();
    let grants = gateway.player_grants();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = tokio::task::spawn_blocking(move || gateway.run(worker_stop));
    let exercise = tokio::task::spawn_blocking(move || {
        std::thread::scope(|scope| {
            let peers = [(account_id, &username), (other_id, &other_name)].map(|(id, name)| {
                let gate = telemetry_capture::pause_next_transition("accounts.prepare", Some(id));
                let script = &script;
                let client = scope.spawn(move || {
                    let mut peer = Peer::new(None);
                    peer.connect(login, name, "takeover");
                    peer.until(script, |p| p.created && p.shown);
                    let cache = equipment_flow::full_cache(&mut peer, script);
                    peer.disconnect();
                    dict(&cache, "rev")
                });
                (gate, client)
            });
            for ((paused, _), _) in &peers {
                paused.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            // Both snapshots have been read. Complete the grant before either login uses its snapshot.
            let (committed, _) = tokio::runtime::Handle::current()
                .block_on(grants.grant(
                    account_id,
                    PlayerGrant::Currency {
                        currency: GrantCurrency::Credits,
                        amount: 1,
                    },
                ))
                .unwrap();
            assert_eq!(committed.revision(), 2);
            for ((_, resume), _) in &peers {
                resume.send(()).unwrap();
            }
            for ((_, client), revision) in peers.into_iter().zip([2, 1]) {
                assert_eq!(client.join().unwrap(), Pickle::I64(revision));
            }
        });
    })
    .await;
    stop.store(true, Ordering::Relaxed);
    worker.await.unwrap().unwrap();
    sqlx::query("DELETE FROM accounts.accounts WHERE id IN ($1, $2)")
        .bind(account_id)
        .bind(other_id)
        .execute(&repository.connection_pool())
        .await
        .unwrap();
    exercise.unwrap();

    let spans = exporter.get_finished_spans().unwrap();
    for (id, expected_reads) in [(other_id, 1), (account_id, 2)] {
        let admit = spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.admit"
                    && has(span, "user.id", &id.to_string())
                    && has(span, "output.outcome", "admitted")
            })
            .unwrap();
        let trace: Vec<_> = spans
            .iter()
            .filter(|span| span.span_context.trace_id() == admit.span_context.trace_id())
            .collect();
        assert_eq!(
            trace
                .iter()
                .filter(|span| span.name == "accounts.postgres.snapshot")
                .count(),
            expected_reads,
            "Unexpected snapshot reads for account {id}"
        );
        assert_eq!(
            trace.iter().any(|span| span.name == "player_sessions.admit"
                && has(span, "output.outcome", "refreshing_snapshot")),
            id == account_id
        );
        let parent = trace
            .iter()
            .find(|span| span.span_context.span_id() == admit.parent_span_id)
            .expect("Missing admission parent");
        assert_eq!(
            parent.name, "game.authenticate",
            "Admission parent for account {id}"
        );
        assert!(
            trace
                .iter()
                .any(|span| span.name == "mercury.login.response"
                    && span.parent_span_id == admit.span_context.span_id()
                    && has(span, "output.delivery", "sent"))
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR"]
async fn replacement_waits_for_account_write_and_loads_its_revision() {
    let spans = telemetry_capture::exporter();
    let SessionFixture {
        gateway,
        repository,
        script,
        username,
        account_id,
        ..
    } = session_fixture(1).await;
    let pool = repository.connection_pool();
    let (login, _) = gateway.addresses().unwrap();
    let grants = gateway.player_grants();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = tokio::task::spawn_blocking(move || gateway.run(worker_stop));

    let mut lock = pool.begin().await.unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *lock)
        .await
        .unwrap();
    sqlx::query("SELECT id FROM accounts.accounts WHERE id = $1 FOR UPDATE")
        .bind(account_id)
        .execute(&mut *lock)
        .await
        .unwrap();
    let (sent, requested) = tokio::sync::oneshot::channel();
    let (start, proceed) = std::sync::mpsc::channel();
    let exercise = tokio::task::spawn_blocking(move || {
        let mut original = Peer::new(None);
        original.connect(login, &username, "takeover");
        original.until(&script, |p| p.created && p.shown);
        original.command(
            &script,
            "doCmdIntArr",
            vec![
                Value::Int16(3200),
                Value::Int16(1600),
                Value::Seq(vec![Value::Int32(12), Value::Int32(22)]),
            ],
        );
        sent.send(()).unwrap();
        proceed.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut replacement = Peer::new(None);
        replacement.connect(login, &username, "takeover");
        replacement.until(&script, |p| p.created && p.shown);
        let state = equipment_flow::full_cache(&mut replacement, &script);
        assert_eq!(
            dict(&state, "intUserSettings"),
            wot_platform::pickle!({12: 22})
        );
        assert_eq!(dict(&state, "rev"), Pickle::I64(2));
        assert_kicked(&mut original, &script);
        replacement.disconnect();
    });

    let wait_pool = pool.clone();
    let wait_result = async move {
        requested.await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let blocking_status =
            "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)))";
        while !sqlx::query_scalar::<_, bool>(blocking_status)
            .bind(pid)
            .fetch_one(&wait_pool)
            .await
            .unwrap()
        {
            assert!(
                Instant::now() < deadline,
                "Garage write never waited on the account lock"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let grant = tokio::time::timeout(
            Duration::from_secs(2),
            grants.grant(
                account_id,
                PlayerGrant::Currency {
                    currency: GrantCurrency::Credits,
                    amount: 1,
                },
            ),
        )
        .await
        .expect("Grant should get a busy response while a settings write is pending");
        assert!(matches!(
            grant,
            Err(wot_player_sessions::contract::GrantRequestError::Busy)
        ));
        start.send(()).unwrap();
        while !spans
            .get_finished_spans()
            .unwrap()
            .iter()
            .any(|span| is_deferred(span, account_id))
        {
            assert!(
                Instant::now() < deadline,
                "Replacement did not wait for the account write"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let waited = tokio::spawn(wait_result).await;
    lock.commit().await.unwrap();
    let result = exercise.await;
    stop.store(true, Ordering::Relaxed);
    worker.await.unwrap().unwrap();
    sqlx::query("DELETE FROM accounts.accounts WHERE id=$1")
        .bind(account_id)
        .execute(&pool)
        .await
        .unwrap();
    waited.unwrap();
    result.unwrap();

    let spans = spans.get_finished_spans().unwrap();
    let settings = spans
        .iter()
        .find(|span| {
            span.name == "player_sessions.settings.response"
                && has(span, "user.id", &account_id.to_string())
                && has(span, "input.request_id", "3200")
        })
        .expect("Missing settings completion");
    assert!(has(settings, "output.outcome", "committed"));
    assert!(has(settings, "output.revision", "2"));
    assert!(has(settings, "output.delivery", "queued"));
    let find_child = |parent: &SpanData, name| {
        spans
            .iter()
            .find(|span| {
                span.name == name
                    && span.span_context.trace_id() == parent.span_context.trace_id()
                    && span.parent_span_id == parent.span_context.span_id()
            })
            .unwrap_or_else(|| panic!("Missing {name} under {}", parent.name))
    };
    let wait = spans
        .iter()
        .find(|span| is_deferred(span, account_id))
        .unwrap();
    let grant = spans
        .iter()
        .find(|span| {
            span.name == "player_sessions.grants.grant"
                && has(span, "input.account_id", &account_id.to_string())
        })
        .expect("Missing concurrent grant trace");
    let rejected = find_child(grant, "player_sessions.gateway.grant");
    assert!(has(rejected, "output.outcome", "busy"));
    assert!(!spans.iter().any(|span| span.span_context.trace_id()
        == grant.span_context.trace_id()
        && span.name == "accounts.grants.plan_grant"));
    let login = spans
        .iter()
        .find(|span| {
            span.name == "game.authenticate" && span.span_context.span_id() == wait.parent_span_id
        })
        .expect("Missing authentication parent");
    let admit = spans
        .iter()
        .find(|span| {
            span.name == "player_sessions.admit"
                && span.parent_span_id == login.span_context.span_id()
                && has(span, "output.outcome", "replaced")
        })
        .expect("Missing replacement admission");
    assert!(has(admit, "input.revision", "2"));
    let replaced = find_child(admit, "player_sessions.replace_session");
    let kick = find_child(replaced, "mercury.response");
    assert!(has(kick, "rpc.method", "onKickedFromServer") && has(kick, "output.delivery", "sent"));
    let reply = find_child(admit, "mercury.login.response");
    assert!(has(reply, "output.response_code", "1") && has(reply, "output.delivery", "sent"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR"]
async fn replayed_grants_recover_stale_garages_and_tickets() {
    use wot_platform::mercury::app::login::element::LoginResponse;
    use wot_player_sessions::contract::GrantDelivery;

    let exporter = telemetry_capture::exporter();
    let SessionFixture {
        gateway,
        garage,
        repository,
        script,
        username,
        account_id,
    } = session_fixture(1).await;
    let (login, _) = gateway.addresses().unwrap();
    let grants = gateway.player_grants();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = tokio::task::spawn_blocking(move || gateway.run(worker_stop));
    let exercise = tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Handle::current();
        let grant = PlayerGrant::Currency {
            currency: GrantCurrency::Bonds,
            amount: 7,
        };
        let key =
            |number| GrantOperationId::parse(&format!("replay-{account_id}-{number}")).unwrap();
        let commit_outside_gateway = |number| {
            assert!(matches!(
                runtime
                    .block_on(garage.grant_once(account_id, key(number), grant))
                    .unwrap(),
                GrantCommit::Committed(_)
            ));
        };
        let replay = |number, committed_revision| {
            let (_, delivery) = runtime
                .block_on(grants.grant_once(account_id, key(number), grant))
                .unwrap();
            assert_eq!(
                delivery,
                GrantDelivery::AlreadyApplied { committed_revision }
            );
        };
        let check_cache = |peer: &mut Peer, revision, bonds| {
            peer.clear_resource(617);
            let cache = equipment_flow::full_cache(peer, &script);
            assert_eq!(dict(&cache, "rev"), Pickle::I64(revision));
            assert_eq!(dict(&dict(&cache, "stats"), "crystal"), Pickle::I64(bonds));
            assert!(
                !peer
                    .methods
                    .iter()
                    .any(|(name, _)| name.ends_with("update"))
            );
        };

        let mut original = Peer::new(None);
        let LoginResponse::Success(ticket) = original.authenticate(login, &username, "takeover")
        else {
            panic!("Expected a handoff ticket")
        };
        // Model a durable commit whose acknowledgement never reached this gateway.
        commit_outside_gateway(1);
        replay(1, 2);
        original.handoff(ticket);
        original.until(&script, |peer| peer.created && peer.shown);
        check_cache(&mut original, 2, 7);

        commit_outside_gateway(2);
        replay(2, 3);
        let mut fresh = Peer::new(None);
        fresh.connect(login, &username, "takeover");
        fresh.until(&script, |peer| peer.created && peer.shown);
        check_cache(&mut fresh, 3, 14);
        replay(1, 2);
        check_cache(&mut fresh, 3, 14);
        fresh.disconnect();
    })
    .await;
    stop.store(true, Ordering::Relaxed);
    worker.await.unwrap().unwrap();
    sqlx::query("DELETE FROM accounts.accounts WHERE id=$1")
        .bind(account_id)
        .execute(&repository.connection_pool())
        .await
        .unwrap();
    exercise.unwrap();

    let spans = exporter.get_finished_spans().unwrap();
    let replays = spans
        .iter()
        .filter(|span| {
            span.name == "player_sessions.gateway.grant_response"
                && has(span, "user.id", &account_id.to_string())
                && has(span, "output.outcome", "replayed")
        })
        .collect::<Vec<_>>();
    assert_eq!(replays.len(), 3);
    for action in ["ticket_refreshed", "reconnect"] {
        assert_eq!(
            replays
                .iter()
                .filter(|span| has(span, "output.cache_recovery", action))
                .count(),
            1
        );
    }
    assert!(replays.iter().all(
        |reply| !spans.iter().any(|span| span.span_context.trace_id()
            == reply.span_context.trace_id()
            && span.name == "mercury.response"
            && has(span, "rpc.method", "update"))
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR"]
async fn settings_diff_with_a_stale_base_recovers_the_committed_garage() {
    check_settings_recovery(SettingsFault::StaleRevision).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR"]
async fn settings_projection_failure_recovers_the_committed_garage() {
    check_settings_recovery(SettingsFault::MissingVehicle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR"]
async fn unchanged_settings_with_a_stale_garage_recover_the_current_revision() {
    check_settings_recovery(SettingsFault::UnchangedWithStaleSession).await;
}

enum SettingsFault {
    StaleRevision,
    UnchangedWithStaleSession,
    MissingVehicle,
}

async fn set_fixture_vehicle(pool: &sqlx::PgPool, account_id: i64, catalog_key: &str) {
    let update =
        sqlx::query("UPDATE accounts.owned_vehicles SET catalog_key=$2 WHERE account_id=$1")
            .bind(account_id)
            .bind(catalog_key)
            .execute(pool)
            .await
            .unwrap();
    assert_eq!(update.rows_affected(), 1);
}

async fn check_settings_recovery(fault: SettingsFault) {
    let spans = telemetry_capture::exporter();
    let SessionFixture {
        gateway,
        repository,
        script,
        username,
        account_id,
        ..
    } = session_fixture(1).await;
    let pool = repository.connection_pool();
    let (login, _) = gateway.addresses().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let worker = tokio::task::spawn_blocking(move || gateway.run(worker_stop));
    let exercise = tokio::task::spawn_blocking(move || {
        let mut original = Peer::new(None);
        original.connect(login, &username, "takeover");
        original.until(&script, |peer| peer.created && peer.shown);
        let initial = equipment_flow::full_cache(&mut original, &script);
        assert_eq!(dict(&initial, "rev"), Pickle::I64(1));

        let runtime = tokio::runtime::Handle::current();
        let fixture_pool = repository.connection_pool();
        let (expected_revision, expected_settings) = match fault {
            SettingsFault::StaleRevision | SettingsFault::UnchangedWithStaleSession => {
                let accounts = wot_accounts::test_support::Accounts::new(repository);
                let repeated = matches!(fault, SettingsFault::UnchangedWithStaleSession);
                let setting = if repeated { (22, 32) } else { (21, 31) };
                runtime
                    .block_on(accounts.save_settings(account_id, [setting].into()))
                    .unwrap();
                if repeated {
                    (2, wot_platform::pickle!({22: 32}))
                } else {
                    (3, wot_platform::pickle!({21: 31, 22: 32}))
                }
            }
            SettingsFault::MissingVehicle => {
                runtime.block_on(set_fixture_vehicle(
                    &fixture_pool,
                    account_id,
                    "usa:missing_for_projection",
                ));
                (2, wot_platform::pickle!({22: 32}))
            }
        };
        original.command(
            &script,
            "doCmdIntArr",
            vec![
                Value::Int16(3201),
                Value::Int16(1600),
                Value::Seq(vec![Value::Int32(22), Value::Int32(32)]),
            ],
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        let (completion, command_trace) = loop {
            let finished = spans.get_finished_spans().unwrap();
            if let Some(completion) = finished.iter().find(|span| {
                span.name == "player_sessions.settings.response"
                    && has(span, "user.id", &account_id.to_string())
                    && has(span, "input.request_id", "3201")
            }) && finished.iter().any(|span| {
                span.name == "game.command"
                    && span.span_context.trace_id() == completion.span_context.trace_id()
                    && has(span, "input.request_id", "3201")
            }) {
                let completion = completion.clone();
                let trace = finished
                    .into_iter()
                    .filter(|span| {
                        span.span_context.trace_id() == completion.span_context.trace_id()
                    })
                    .collect::<Vec<_>>();
                break (completion, trace);
            }
            assert!(
                Instant::now() < deadline,
                "Missing completed settings command trace"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        let outcome = if matches!(fault, SettingsFault::UnchangedWithStaleSession) {
            "unchanged"
        } else {
            "committed"
        };
        assert!(has(&completion, "output.outcome", outcome));
        let write = command_trace
            .iter()
            .find(|span| span.name == "accounts.postgres.save_settings")
            .unwrap();
        assert!(has(write, "output.outcome", outcome));
        assert!(has(
            write,
            "output.revision",
            &expected_revision.to_string()
        ));
        assert_eq!(
            command_trace.iter().any(|span| {
                span.name == "postgresql.query"
                    && span.parent_span_id == write.span_context.span_id()
                    && has(span, "db.operation.name", "UPDATE")
            }),
            outcome == "committed"
        );
        assert!(has(&completion, "output.delivery", "failed"));
        assert!(has(
            &completion,
            "output.revision",
            &expected_revision.to_string()
        ));
        assert!(matches!(
            completion.status,
            opentelemetry::trace::Status::Error { .. }
        ));
        let update = command_trace
            .iter()
            .find(|span| span.name == "player_sessions.settings.update")
            .unwrap();
        assert_eq!(completion.parent_span_id, update.span_context.span_id());
        assert!(command_trace.iter().any(
            |span| span.name == "postgresql.query" && has(span, "db.operation.name", "COMMIT")
        ));
        assert!(
            !command_trace
                .iter()
                .any(|span| span.name == "mercury.response"
                    && (has(span, "rpc.method", "update")
                        || has(span, "rpc.method", "onCmdResponse")))
        );

        if matches!(fault, SettingsFault::MissingVehicle) {
            let prepare = command_trace
                .iter()
                .find(|span| {
                    span.name == "accounts.prepare"
                        && has(span, "input.revision", &expected_revision.to_string())
                })
                .unwrap();
            assert_eq!(prepare.parent_span_id, update.span_context.span_id());
            assert!(
                completion
                    .events
                    .iter()
                    .any(|event| event.name.contains("Could not project committed settings"))
            );
            runtime.block_on(set_fixture_vehicle(
                &fixture_pool,
                account_id,
                "usa:A01_T1_Cunningham",
            ));
        }
        let mut fresh = Peer::new(None);
        fresh.connect(login, &username, "takeover");
        fresh.until(&script, |p| p.created && p.shown);
        let state = equipment_flow::full_cache(&mut fresh, &script);
        assert_eq!(dict(&state, "rev"), Pickle::I64(expected_revision));
        assert_eq!(dict(&state, "intUserSettings"), expected_settings);
        let admits = spans.get_finished_spans().unwrap();
        assert!(
            admits
                .iter()
                .any(|span| span.name == "player_sessions.admit"
                    && has(span, "user.id", &account_id.to_string())
                    && has(span, "input.revision", &expected_revision.to_string())
                    && has(span, "output.outcome", "admitted"))
        );
        fresh.disconnect();
    })
    .await;
    stop.store(true, Ordering::Relaxed);
    worker.await.unwrap().unwrap();
    sqlx::query("DELETE FROM accounts.accounts WHERE id=$1")
        .bind(account_id)
        .execute(&pool)
        .await
        .unwrap();
    exercise.unwrap();
}

fn has(span: &SpanData, key: &str, value: &str) -> bool {
    span.attributes
        .iter()
        .any(|attr| attr.key.as_str() == key && attr.value.to_string() == value)
}

fn is_deferred(span: &SpanData, account_id: i64) -> bool {
    span.name == "player_sessions.admit"
        && has(span, "user.id", &account_id.to_string())
        && has(span, "output.outcome", "waiting_for_write")
}
