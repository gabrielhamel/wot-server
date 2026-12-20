use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{StatusCode, header},
    response::Response,
};
use hyper::service::Service;
use hyper_util::service::TowerToHyperService;
use opentelemetry::trace::{SpanId, TracerProvider};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider, SpanData};
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddr,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tracing_subscriber::prelude::*;
use wot_accounts::test_support::{
    self as accounts_fixtures, Accounts, GarageCatalog, PostgresAccounts, PostgresPlayers,
};
use wot_player_administration::contract::{DashboardConfig, router};
use wot_player_sessions::{
    GatewayAccounts, contract::GrantRequestError, test_support::grant_channel,
};
use wot_screenplay::Actor;
use wot_server_runtime::test_support::connect_database;

#[path = "support/admin_battle_library.rs"]
mod battle_library;

fn attribute(span: &SpanData, key: &str) -> Option<String> {
    span.attributes
        .iter()
        .find(|attribute| attribute.key.as_str() == key)
        .map(|attribute| attribute.value.to_string())
}

struct Dashboard<'a> {
    service: &'a TowerToHyperService<axum::Router>,
    cookie: &'a str,
    through_proxy: bool,
}

fn dashboard_user<'a>(
    name: &'static str,
    service: &'a TowerToHyperService<axum::Router>,
    cookie: &'a str,
) -> Actor<Dashboard<'a>> {
    Actor::named(name).who_can(Dashboard {
        service,
        cookie,
        through_proxy: false,
    })
}

fn admin_request(method: &str, path: &str, cookie: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(format!("/api/admin{path}"))
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-wot-admin", "1")
}

fn request(method: &str, path: &str, cookie: &str, body: &str) -> Request {
    admin_request(method, path, cookie)
        .header(
            "traceparent",
            "00-abcdef0123456789abcdef0123456789-1234567890abcdef-01",
        )
        .body(Body::from(body.to_owned()))
        .unwrap()
}

impl Dashboard<'_> {
    async fn send(&self, method: &str, path: &str, body: &str) -> Response {
        let request = if self.through_proxy {
            admin_request(method, path, self.cookie)
                .extension("192.0.2.10:2345".parse::<SocketAddr>().unwrap())
                .header("x-forwarded-for", "198.51.100.7")
                .header(header::CONTENT_LENGTH, body.len().to_string())
                .body(Body::from(body.to_owned()))
                .unwrap()
        } else {
            request(method, path, self.cookie, body)
        };
        self.service.call(request).await.unwrap()
    }
}

fn get(path: &str) -> impl AsyncFnOnce(&Dashboard<'_>) -> Response {
    async move |dashboard: &Dashboard<'_>| dashboard.send("GET", path, "").await
}

fn post(path: &str, body: &str) -> impl AsyncFnOnce(&mut Dashboard<'_>) -> Response {
    submit("POST", path, body)
}

fn submit(
    method: &str,
    path: &str,
    body: &str,
) -> impl AsyncFnOnce(&mut Dashboard<'_>) -> Response {
    async move |dashboard: &mut Dashboard<'_>| dashboard.send(method, path, body).await
}

#[tokio::test]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR"]
async fn exports_admin_http_request_inputs() {
    let url = std::env::var("WOT_TEST_DATABASE_URL").unwrap();
    let resource_dir = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
    let resources = wot_resources::ResourceBundle::open(Path::new(&resource_dir)).unwrap();
    let has_attachments = resources
        .customization()
        .contains(wot_resources::catalog::CustomizationTable::Attachments);
    let catalog = Arc::new(GarageCatalog::load(resources, &[]).unwrap());
    let attachment_count = catalog.grantable_attachments().count();
    let tracker_count = catalog.grantable_stat_trackers().count();
    let starter_keys = catalog.tier_one_keys().unwrap();
    let repository = PostgresAccounts::new(connect_database(&url, 2).await.unwrap());
    let accounts = Accounts::new(repository.clone());
    let players = PostgresPlayers::new(&repository, catalog.clone()).unwrap();
    let admin: i64 = sqlx::query_scalar("INSERT INTO accounts.accounts(username, display_name, password_hash, role) VALUES ($1, 'Trace test admin', 'unused', 'admin') RETURNING id")
        .bind(format!("trace_admin_{}@example.test", std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()))
        .fetch_one(&repository.connection_pool()).await.unwrap();
    let secret = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let digest = Sha256::digest(secret.as_bytes());
    assert!(
        accounts_fixtures::player_access(players.clone())
            .open_web_session(admin, digest.as_ref(), 60)
            .await
            .unwrap()
    );
    let cookie = format!("wot_admin_session={secret}");
    let (grants, mut queued) = grant_channel();
    let service = TowerToHyperService::new(router(
        accounts_fixtures::player_access(players),
        accounts_fixtures::game_accounts(accounts.clone()),
        accounts_fixtures::garage_queries(catalog),
        grants,
        None,
        DashboardConfig {
            secure_cookies: true,
            battles: None,
            battle_library: wot_player_administration::postgres::battle_library(
                repository.connection_pool(),
            ),
            trusted_proxies: vec!["192.0.2.10".parse().unwrap()],
        },
    ));

    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("admin-http-test")));
    // This test uses the current-thread runtime, including the spawned creation task.
    let subscriber_guard = tracing::subscriber::set_default(subscriber);
    let mut administrator = dashboard_user("Administrator", &service, &cookie);
    administrator.ability_mut().through_proxy = true;
    let mut outsider = dashboard_user(
        "Unauthenticated visitor",
        &service,
        "wot_admin_session=unauthorized-secret",
    );
    outsider.ability_mut().through_proxy = true;
    const PLAYER: &str = r#"{"username":"private-login@example.test","display_name":"Private_Display","password":"test-password-secret\n"}"#;
    const PASSWORD: &str = "Test-valid-password-7!";
    let username = format!(
        "admin_test_{}@example.test",
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    {
        for (method, uri, authenticated, body, status) in [
            ("GET", "/players?page=2&per_page=7", true, "", 200),
            ("GET", "/players?page=3", true, "", 200),
            ("GET", "/players?page=query-secret", true, "", 400),
            ("GET", "/players?page=9", false, "", 401),
            ("POST", "/players", true, PLAYER, 422),
            (
                "POST",
                "/players",
                true,
                r#"{"password":"malformed-body-secret"}"#,
                422,
            ),
            ("GET", "/players/0/garage", true, "", 404),
        ] {
            let client = if authenticated {
                &mut administrator
            } else {
                &mut outsider
            };
            assert_eq!(
                client
                    .attempts_to_async(submit(method, uri, body))
                    .await
                    .status(),
                status
            );
        }
        for body in [
            r#"{"kind":"currency","currency":"gold","amount":42}"#,
            r#"{"kind":"vehicle","vehicle":123}"#,
            r#"{"kind":"attachment","id":2033,"count":1}"#,
        ] {
            let response = administrator.attempts_to_async(post("/players/17/grants", body));
            let (response, ()) = tokio::join!(response, async {
                let request =
                    tokio::time::timeout(std::time::Duration::from_secs(5), queued.recv())
                        .await
                        .expect("grant route must reach the queue")
                        .unwrap();
                assert!(request.reply.send(Err(GrantRequestError::NotFound)).is_ok());
            });
            assert_eq!(response.status(), 404);
        }
    }
    let body = serde_json::json!({
        "username": username,
        "display_name": "DashboardPlayer",
        "password": PASSWORD,
    })
    .to_string();
    let response = administrator
        .attempts_to_async(post("/players", &body))
        .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let created: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 8 * 1024).await.unwrap()).unwrap();

    let response = outsider.asks_async(get("/attachments")).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = administrator.asks_async(get("/attachments")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let attachments: Vec<serde_json::Value> =
        serde_json::from_slice(&to_bytes(response.into_body(), 256 * 1024).await.unwrap()).unwrap();
    assert_eq!(attachments.len(), attachment_count);
    if has_attachments {
        let boat = attachments
            .iter()
            .find(|entry| entry["id"] == 2033)
            .unwrap();
        assert!(boat["name"].as_str().is_some_and(|name| !name.is_empty()));
        assert!(boat.get("max_owned").is_some());
        assert!(!attachments.iter().any(|entry| entry["id"] == 0));
    }
    let garage_path = format!("/players/{}/garage", created["id"].as_str().unwrap());
    let response = administrator.asks_async(get(garage_path.as_str())).await;
    assert_eq!(response.status(), StatusCode::OK);
    let garage: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 32 * 1024).await.unwrap()).unwrap();
    assert_eq!(garage["attachments"], serde_json::json!({}));

    let response = administrator.asks_async(get("/stat-trackers")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let trackers: Vec<serde_json::Value> =
        serde_json::from_slice(&to_bytes(response.into_body(), 32 * 1024).await.unwrap()).unwrap();
    assert_eq!(trackers.len(), tracker_count);
    if tracker_count > 0 {
        assert!(
            trackers.iter().any(|item| item["id"] == 1
                && item["name"].as_str().is_some_and(|name| !name.is_empty()))
        );
    }
    let response = administrator.attempts_to_async(post(
        "/players/17/grants",
        r#"{"kind":"stat_tracker","vehicle":43,"id":1,"count":1}"#,
    ));
    let (response, ()) = tokio::join!(response, async {
        let request = tokio::time::timeout(std::time::Duration::from_secs(5), queued.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            request.grant,
            wot_accounts::contract::PlayerGrant::StatTracker {
                vehicle: 43,
                id: 1,
                count: 1
            }
        ));
        assert!(request.reply.send(Err(GrantRequestError::NotFound)).is_ok());
    });
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let duplicate_body = serde_json::json!({
        "username": username.to_ascii_uppercase(),
        "display_name": "AnotherDashboardName",
        "password": PASSWORD,
    })
    .to_string();
    let duplicate = administrator
        .attempts_to_async(post("/players", &duplicate_body))
        .await;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);

    let spans = exporter.get_finished_spans().unwrap();
    drop(subscriber_guard);
    let snapshot = accounts
        .authenticate(&username, PASSWORD.into())
        .await
        .unwrap();
    sqlx::query("DELETE FROM accounts.accounts WHERE username = $1")
        .bind(&username)
        .execute(&repository.connection_pool())
        .await
        .unwrap();
    sqlx::query("DELETE FROM accounts.accounts WHERE id = $1")
        .bind(admin)
        .execute(&repository.connection_pool())
        .await
        .unwrap();
    let snapshot = snapshot.expect("dashboard player can log in");
    assert_eq!(
        created["id"].as_str(),
        Some(snapshot.id.to_string().as_str())
    );
    assert_eq!(snapshot.display_name, "DashboardPlayer");
    assert_eq!(snapshot.balances.credits, 200_000);
    assert_eq!(snapshot.balances.gold, 500);
    assert_eq!(snapshot.balances.bonds, 0);
    assert_eq!(snapshot.balances.free_xp, 0);
    let mut owned_keys: Vec<_> = snapshot
        .vehicles
        .iter()
        .map(|vehicle| vehicle.catalog_key.clone())
        .collect();
    owned_keys.sort_unstable();
    assert_eq!(owned_keys, starter_keys);
    assert!(!snapshot.settings.is_empty());
    let crew = snapshot.crew.as_ref().expect("starter crew persisted");
    for vehicle in &snapshot.vehicles {
        assert!(vehicle.has_crew);
        assert!(crew.members.values().any(|member| {
            member
                .seat
                .is_some_and(|seat| seat.vehicle == vehicle.inventory_id)
        }));
        assert!(
            snapshot
                .progression
                .installed
                .contains_key(&vehicle.inventory_id)
        );
        assert!(
            vehicle.ammunition.as_ref().is_some_and(|ammunition| {
                ammunition.loaded.iter().any(|&(_, count)| count > 0)
            })
        );
    }

    let roots: Vec<_> = spans
        .iter()
        .filter(|span| span.name == "admin.http.request")
        .collect();
    assert_eq!(roots.len(), 17);
    for (root, expected) in roots.iter().zip([
        &[
            ("http.response.status_code", "200"),
            ("input.page", "2"),
            ("input.per_page", "7"),
            ("http.route", "/api/admin/players"),
        ][..],
        &[("http.response.status_code", "200"), ("input.page", "3")],
        &[
            ("http.response.status_code", "400"),
            ("input.query.bytes", "17"),
        ],
        &[("http.response.status_code", "401")],
        &[
            ("http.response.status_code", "422"),
            ("input.username.bytes", "26"),
            ("input.email.bytes", "26"),
            ("input.display_name.bytes", "15"),
        ],
        &[("http.response.status_code", "422")],
        &[("http.response.status_code", "404")],
        &[
            ("http.response.status_code", "404"),
            ("input.account_id", "17"),
            ("input.grant.kind", "currency"),
            ("input.grant.currency", "gold"),
            ("input.amount", "42"),
            ("http.route", "/api/admin/players/{id}/grants"),
        ],
        &[
            ("http.response.status_code", "404"),
            ("input.grant.kind", "vehicle"),
            ("input.vehicle_type", "123"),
        ],
        &[
            ("http.response.status_code", "404"),
            ("input.grant.kind", "attachment"),
            ("input.attachment_id", "2033"),
            ("input.amount", "1"),
        ],
        &[("http.response.status_code", "201")],
        &[
            ("http.response.status_code", "401"),
            ("http.route", "/api/admin/attachments"),
        ],
        &[
            ("http.response.status_code", "200"),
            ("http.route", "/api/admin/attachments"),
        ],
        &[
            ("http.response.status_code", "200"),
            ("http.route", "/api/admin/players/{id}/garage"),
        ],
        &[
            ("http.response.status_code", "200"),
            ("http.route", "/api/admin/stat-trackers"),
        ],
        &[
            ("http.response.status_code", "404"),
            ("input.grant.kind", "stat_tracker"),
            ("input.inventory_id", "43"),
            ("input.stat_tracker_id", "1"),
            ("input.amount", "1"),
        ],
        &[("http.response.status_code", "409")],
    ]) {
        assert_eq!(root.parent_span_id, SpanId::INVALID);
        assert_eq!(
            attribute(root, "ddd.bounded_context.name").as_deref(),
            Some("player_administration")
        );
        for (key, value) in expected {
            assert_eq!(attribute(root, key).as_deref(), Some(*value), "{key}");
        }
    }
    for root in &roots {
        assert_eq!(
            attribute(root, "client.address").as_deref(),
            Some("198.51.100.7")
        );
        assert_eq!(
            attribute(root, "network.peer.address").as_deref(),
            Some("192.0.2.10")
        );
        assert_eq!(
            attribute(root, "network.peer.port").as_deref(),
            Some("2345")
        );
        assert_eq!(attribute(root, "client.port"), None);
    }
    assert_eq!(attribute(roots[1], "input.per_page"), None);
    for root in &roots[2..4] {
        assert_eq!(attribute(root, "input.page"), None);
    }
    assert_eq!(attribute(roots[5], "input.username.bytes"), None);
    assert_eq!(attribute(roots[6], "input.account_id"), None);
    assert_eq!(
        attribute(roots[4], "input.content_length"),
        Some(PLAYER.len().to_string())
    );
    let contains_operation = |root: &SpanData, operation: &str| {
        spans
            .iter()
            .filter(|span| span.name == operation)
            .any(|span| {
                if span.span_context.trace_id() != root.span_context.trace_id() {
                    return false;
                }
                let mut parent = span.parent_span_id;
                for _ in 0..spans.len() {
                    if parent == root.span_context.span_id() {
                        return true;
                    }
                    let Some(ancestor) = spans
                        .iter()
                        .find(|span| span.span_context.span_id() == parent)
                    else {
                        break;
                    };
                    parent = ancestor.parent_span_id;
                }
                false
            })
    };
    assert!(contains_operation(roots[0], "admin.players.list"));
    assert!(contains_operation(roots[0], "postgresql.query"));
    let rejection = spans
        .iter()
        .find(|span| {
            span.name == "admin.players.create"
                && span.parent_span_id == roots[4].span_context.span_id()
        })
        .unwrap();
    assert_eq!(
        attribute(rejection, "output.outcome").as_deref(),
        Some("invalid_password")
    );
    assert!(contains_operation(
        roots[4],
        "accounts.registration.validate"
    ));
    assert!(!contains_operation(roots[4], "accounts.players.provision"));
    assert!(contains_operation(roots[7], "admin.garage.grant"));
    assert!(contains_operation(roots[7], "player_sessions.grants.grant"));
    assert!(contains_operation(roots[9], "player_sessions.grants.grant"));
    for (root, outcome, transaction_end) in [
        (roots[10], "created", "COMMIT"),
        (roots[16], "duplicate_login", "ROLLBACK"),
    ] {
        assert!(contains_operation(root, "accounts.players.provision"));
        let operation = spans
            .iter()
            .find(|span| {
                span.name == "admin.players.create"
                    && span.parent_span_id == root.span_context.span_id()
            })
            .unwrap();
        assert_eq!(
            attribute(operation, "output.outcome").as_deref(),
            Some(outcome)
        );
        assert!(
            spans
                .iter()
                .any(|span| span.name == "accounts.registration.validate"
                    && span.parent_span_id == operation.span_context.span_id()
                    && attribute(span, "input.email.bytes") == Some(username.len().to_string()))
        );
        let provision = spans
            .iter()
            .find(|span| {
                span.name == "accounts.players.provision"
                    && span.span_context.trace_id() == root.span_context.trace_id()
            })
            .unwrap();
        assert_eq!(
            attribute(provision, "input.starter.credits").as_deref(),
            Some("200000")
        );
        assert_eq!(
            attribute(provision, "input.starter.gold").as_deref(),
            Some("500")
        );
        assert_eq!(
            attribute(provision, "output.outcome").as_deref(),
            Some(outcome)
        );
        let mut queries = spans.iter().filter(|span| {
            span.name == "postgresql.query"
                && span.parent_span_id == provision.span_context.span_id()
        });
        assert!(queries.clone().any(|span| {
            attribute(span, "db.query.text").is_some_and(|statement| {
                if outcome == "created" {
                    statement.starts_with("INSERT INTO accounts.accounts(")
                        && statement.contains("credits, gold) SELECT $1, $2, $3, $4, $5, $6")
                } else {
                    statement.contains("lower(username) = lower($1)")
                }
            })
        }));
        assert!(
            queries
                .any(|span| attribute(span, "db.query.text").as_deref() == Some(transaction_end))
        );
    }
    assert!(contains_operation(
        roots[10],
        "accounts.players.persist_starter_garage"
    ));
    assert!(!contains_operation(
        roots[16],
        "accounts.players.persist_starter_garage"
    ));
    let auth_span = spans
        .iter()
        .find(|span| {
            span.name == "admin.authenticate"
                && span.parent_span_id == roots[12].span_context.span_id()
        })
        .unwrap();
    assert_eq!(
        attribute(auth_span, "output.outcome").as_deref(),
        Some("authorized")
    );
    let attachments_span = spans
        .iter()
        .find(|span| {
            span.name == "admin.garage.catalog"
                && span.parent_span_id == roots[12].span_context.span_id()
        })
        .unwrap();
    assert_eq!(
        attribute(attachments_span, "input.collection").as_deref(),
        Some("attachments")
    );
    assert_eq!(
        attribute(attachments_span, "output.items.count"),
        Some(attachment_count.to_string())
    );
    assert!(!contains_operation(roots[11], "admin.garage.catalog"));
    assert!(contains_operation(roots[14], "admin.garage.catalog"));
    assert!(spans.iter().any(|span| span.name == "admin.garage.catalog"
        && span.span_context.trace_id() == roots[14].span_context.trace_id()
        && attribute(span, "input.collection").as_deref() == Some("stat_trackers")
        && attribute(span, "output.items.count") == Some(tracker_count.to_string())));
    assert!(contains_operation(
        roots[15],
        "player_sessions.grants.grant"
    ));
    let exported = format!("{spans:?}");
    for excluded in [
        secret,
        "unauthorized-secret",
        "test-password-secret",
        PASSWORD,
        "private-login@example.test",
        "Private_Display",
        "query-secret",
        "malformed-body-secret",
    ] {
        assert!(!exported.contains(excluded), "exported {excluded}");
    }
}

#[tokio::test]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR"]
async fn exports_admin_http_access_lifecycle() {
    let url = std::env::var("WOT_TEST_DATABASE_URL").unwrap();
    let directory = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
    let resources = wot_resources::ResourceBundle::open(Path::new(&directory)).unwrap();
    let catalog = Arc::new(
        GarageCatalog::load_with_store_terms(
            resources.clone(),
            &[],
            wot_store::contract::CATALOG_TERMS,
        )
        .unwrap(),
    );
    let root_pool = sqlx::PgPool::connect(&url).await.unwrap();
    let database = format!(
        "admin_access_{}",
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    sqlx::query(&format!("CREATE DATABASE {database}"))
        .execute(&root_pool)
        .await
        .unwrap();
    let options = url
        .parse::<sqlx::postgres::PgConnectOptions>()
        .unwrap()
        .database(&database);
    let scoped_url = sqlx::ConnectOptions::to_url_lossy(&options).to_string();
    let repository = PostgresAccounts::new(connect_database(&scoped_url, 4).await.unwrap());
    let mut gateway = wot_player_sessions::Gateway::bind(
        wot_battles::mercury::bind,
        wot_player_sessions::GatewayConfig {
            training_room_visible: false,
            periphery_id: 250,
            login_bind: "127.0.0.1:0".parse().unwrap(),
            base_bind: "127.0.0.1:0".parse().unwrap(),
            advertised_base: None,
            private_key: None,
            max_clients: 2,
            max_pending: 4,
        },
        &resources,
        GatewayAccounts {
            accounts: accounts_fixtures::game_accounts(Accounts::new(repository.clone())),
            catalog: accounts_fixtures::garage_queries(catalog.clone()),
            garage: accounts_fixtures::garage_commands(
                Accounts::new(repository.clone()),
                catalog.clone(),
            ),
        },
        wot_social::postgres::service(
            repository.connection_pool(),
            accounts_fixtures::directory(repository.connection_pool()),
        ),
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    let store = gateway
        .configure_store("http://127.0.0.1:8081".to_owned())
        .unwrap();
    let store = wot_store::contract::Store::new(
        accounts_fixtures::game_accounts(Accounts::new(repository.clone())),
        accounts_fixtures::garage_queries(catalog.clone()),
        store,
    );
    let grants = gateway.player_grants();
    let build_router = |repository: &PostgresAccounts| {
        TowerToHyperService::new(router(
            accounts_fixtures::player_access(
                PostgresPlayers::new(repository, catalog.clone()).unwrap(),
            ),
            accounts_fixtures::game_accounts(Accounts::new(repository.clone())),
            accounts_fixtures::garage_queries(catalog.clone()),
            grants.clone(),
            Some(store.clone()),
            DashboardConfig {
                secure_cookies: true,
                battles: None,
                battle_library: wot_player_administration::postgres::battle_library(
                    repository.connection_pool(),
                ),
                trusted_proxies: vec![],
            },
        ))
    };
    let service = build_router(&repository);
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("admin-access-test")));
    tracing::subscriber::set_global_default(subscriber).unwrap();

    struct StopGateway(Arc<AtomicBool>);

    impl Drop for StopGateway {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    let stop = StopGateway(Arc::new(AtomicBool::new(false)));
    let worker_stop = stop.0.clone();
    let worker = tokio::task::spawn_blocking(move || gateway.run(worker_stop));
    let mut visitor = dashboard_user("Visitor", &service, "");
    let mut competitor = dashboard_user("Concurrent visitor", &service, "");
    // The losing setup candidate is later created through the managed player endpoint.
    const OWNER: &str = r#"{"username":"owner@example.test","display_name":"Owner_One","password":"First-admin-password1!"}"#;
    const OWNER_LOGIN: &str =
        r#"{"email":"owner@example.test","password":"First-admin-password1!"}"#;
    const SECOND: &str = r#"{"username":"recruit@example.test","display_name":"Recruit","password":"Other-player-password2!"}"#;
    const SECOND_LOGIN: &str =
        r#"{"email":"recruit@example.test","password":"Other-player-password2!"}"#;
    assert_eq!(
        json(visitor.asks_async(get("/session")).await).await["status"],
        "setup_required"
    );
    assert_eq!(visitor.asks_async(get("/players")).await.status(), 401);
    assert_eq!(visitor.asks_async(get("/me/garage")).await.status(), 401);
    const REGISTRATION: &str = r#"{"email":"signup@example.test","username":"NewCadet","password":"Tank123!","confirm_password":"Tank123!"}"#;
    assert_eq!(
        visitor
            .attempts_to_async(post("/registration", REGISTRATION))
            .await
            .status(),
        409
    );
    assert_eq!(
        visitor
            .attempts_to_async(post("/registration/username", r#"{"username":"NewCadet"}"#))
            .await
            .status(),
        409
    );

    let setup_rejections = [
        ("owner@example.test", "owner@localhost", "username"),
        ("Owner_One", " Owner_One", "display_name"),
        ("First-admin-password1!", "weak-setup-password", "password"),
    ];
    for (valid, invalid, field) in setup_rejections {
        let response = visitor
            .attempts_to_async(post("/setup", &OWNER.replace(valid, invalid)))
            .await;
        assert_eq!(response.status(), 422);
        assert!(json(response).await["errors"][field].is_string());
    }

    let (first, second) = tokio::join!(
        visitor.attempts_to_async(post("/setup", OWNER)),
        competitor.attempts_to_async(post("/setup", SECOND))
    );
    let (created, conflict, first_login, second_account, second_login) = if first.status() == 201 {
        (first, second, OWNER_LOGIN, SECOND, SECOND_LOGIN)
    } else {
        (second, first, SECOND_LOGIN, OWNER, OWNER_LOGIN)
    };
    assert_eq!(created.status(), 201);
    assert_eq!(conflict.status(), 409);
    assert!(!created.headers().contains_key(header::SET_COOKIE));
    let owner = json(created).await;
    assert_eq!(owner["role"], "admin");
    let wrong_login =
        serde_json::json!({"email": owner["username"], "password": "wrong-password"}).to_string();
    assert_eq!(
        json(visitor.asks_async(get("/session")).await).await["status"],
        "signed_out"
    );
    assert_eq!(
        visitor
            .attempts_to_async(post("/session", &wrong_login))
            .await
            .status(),
        401
    );
    let session_cookie = |response: Response| {
        assert_eq!(response.status(), 204);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        for attribute in [
            "Secure",
            "HttpOnly",
            "SameSite=Strict",
            "Path=/api/admin",
            "Max-Age=5184000",
        ] {
            assert!(
                cookie.split("; ").any(|part| part == attribute),
                "{attribute}"
            );
        }
        cookie.split(';').next().unwrap().to_owned()
    };
    let owner_cookie = session_cookie(
        visitor
            .attempts_to_async(post("/session", first_login))
            .await,
    );
    let mut admin = dashboard_user("Owner", &service, &owner_cookie);
    let restarted = PostgresAccounts::new(connect_database(&scoped_url, 2).await.unwrap());
    let persisted = build_router(&restarted)
        .call(request("GET", "/session", &owner_cookie, ""))
        .await
        .unwrap();
    assert_eq!(json(persisted).await["player"], owner);
    let remaining: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM expires_at - now())::float8 FROM accounts.web_sessions",
    )
    .fetch_one(&repository.connection_pool())
    .await
    .unwrap();
    assert!((5_183_900.0..=5_184_000.0).contains(&remaining));

    for (body, field) in [
        (
            REGISTRATION.replace("signup@example.test", "signup@example"),
            "email",
        ),
        (
            REGISTRATION.replacen("Tank123!", "Different123!", 1),
            "confirm_password",
        ),
    ]
    .into_iter()
    .chain(
        ["Tank1!", "TankTest!", "tank123!", "TANK123!", "Tank1234"]
            .map(|password| (REGISTRATION.replace("Tank123!", password), "password")),
    ) {
        let response = visitor
            .attempts_to_async(post("/registration", &body))
            .await;
        assert_eq!(response.status(), 422);
        assert!(json(response).await["errors"][field].is_string());
    }
    for invalid_name in [
        "New Cadet",
        "New-Cadet",
        "Éclair",
        "ab",
        "a".repeat(25).as_str(),
    ] {
        for (path, cookie, body, field) in [
            (
                "/registration/username",
                "",
                serde_json::json!({"username": invalid_name}),
                "username",
            ),
            (
                "/registration",
                "",
                serde_json::json!({
                    "email": "signup@example.test",
                    "username": invalid_name,
                    "password": "Tank123!",
                    "confirm_password": "Tank123!",
                }),
                "username",
            ),
            (
                "/players",
                owner_cookie.as_str(),
                serde_json::json!({
                    "username": "signup@example.test",
                    "display_name": invalid_name,
                    "password": "Tank123!",
                }),
                "display_name",
            ),
        ] {
            let mut client = dashboard_user("Registration applicant", &service, cookie);
            let response = client
                .attempts_to_async(post(path, &body.to_string()))
                .await;
            assert_eq!(response.status(), 422);
            assert!(json(response).await["errors"][field].is_string());
        }
    }
    let availability = r#"{"username":"newcadet"}"#;
    assert_eq!(
        json(
            visitor
                .attempts_to_async(post("/registration/username", availability))
                .await
        )
        .await["available"],
        true
    );
    let rival = REGISTRATION
        .replace("signup@example.test", "rival@example.test")
        .replace("NewCadet", "newcadet");
    let (registered, rival) = tokio::join!(
        visitor.attempts_to_async(post("/registration", REGISTRATION)),
        competitor.attempts_to_async(post("/registration", &rival))
    );
    let (first, second) = (registered, rival);
    let (registered, conflict) = if first.status() == 201 {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(registered.status(), 201);
    assert!(!registered.headers().contains_key(header::SET_COOKIE));
    assert_eq!(conflict.status(), 409);
    assert!(json(conflict).await["errors"]["username"].is_string());
    let registered = json(registered).await;
    assert_eq!(registered["role"], "player");
    let claimed_email = registered["username"].as_str().unwrap();
    let duplicate_email = REGISTRATION
        .replace("signup@example.test", &claimed_email.to_ascii_uppercase())
        .replace("NewCadet", "AnotherCadet");
    let conflict = visitor
        .attempts_to_async(post("/registration", &duplicate_email))
        .await;
    assert_eq!(conflict.status(), 409);
    assert!(json(conflict).await["errors"]["email"].is_string());
    assert_eq!(
        json(
            visitor
                .attempts_to_async(post("/registration/username", availability))
                .await
        )
        .await["available"],
        false
    );
    let player_login =
        serde_json::json!({"email": claimed_email, "password": "Tank123!"}).to_string();
    let player_cookie = session_cookie(
        visitor
            .attempts_to_async(post("/session", &player_login))
            .await,
    );
    let mut player = dashboard_user("Registered player", &service, &player_cookie);
    assert_eq!(
        json(player.asks_async(get("/session")).await).await["player"],
        registered
    );
    let own_garage = json(player.asks_async(get("/me/garage")).await).await;
    assert_eq!(own_garage["display_name"], registered["display_name"]);
    assert_eq!(own_garage["bonds"], "0");
    assert_eq!(own_garage["free_xp"], "0");
    assert!(!own_garage["vehicles"].as_array().unwrap().is_empty());
    let player_id: i64 = registered["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(own_garage["gold"], "500");
    const CATALOG: &str = "/me/shop/catalog";
    const ORDERS: &str = "/me/shop/orders";
    assert_eq!(visitor.asks_async(get(CATALOG)).await.status(), 401);
    assert_eq!(
        visitor.attempts_to_async(post(ORDERS, "{}")).await.status(),
        401
    );
    let session = json(player.asks_async(get("/session")).await).await;
    assert_eq!(session["store_enabled"], true);
    let listing = player.asks_async(get(CATALOG)).await;
    assert_eq!(listing.status(), 200);
    assert_eq!(listing.headers()[header::CACHE_CONTROL], "no-store");
    let listing = json(listing).await;
    assert!(listing["premium_expires_at"].is_null());
    let mut payload = serde_json::json!({
        "item": -1,
        "revision": listing["revision"],
        "price": {"currency": "gold", "amount": 250}
    });
    let order = payload.to_string();
    let mut unprotected = request("POST", ORDERS, &player_cookie, &order);
    unprotected.headers_mut().remove("x-wot-admin");
    assert_eq!(service.call(unprotected).await.unwrap().status(), 403);
    payload["account_id"] = owner["id"].clone();
    assert_eq!(
        player
            .attempts_to_async(post(ORDERS, &payload.to_string()))
            .await
            .status(),
        400
    );
    let purchased = player.attempts_to_async(post(ORDERS, &order)).await;
    assert_eq!(purchased.status(), 200);
    let purchased = json(purchased).await;
    assert!(purchased["premium_expires_at"].is_u64());
    assert_ne!(purchased["revision"], listing["revision"]);
    assert_eq!(
        player
            .attempts_to_async(post(ORDERS, &order))
            .await
            .status(),
        409
    );
    let updated_garage = json(player.asks_async(get("/me/garage")).await).await;
    assert_eq!(updated_garage["gold"], "250");

    let mut depot_ids = Vec::new();
    for (path, label) in [
        ("/crew-books", "Universal Guide"),
        ("/experimental-equipment", "Fire-Control System T3"),
        ("/bounty-equipment", " · Upgraded"),
        ("/improved-equipment", "Improved Compressor"),
    ] {
        assert_eq!(visitor.asks_async(get(path)).await.status(), 401);
        assert_eq!(player.asks_async(get(path)).await.status(), 401);
        let response = admin.asks_async(get(path)).await;
        assert_eq!(response.status(), 200);
        let items = json(response).await;
        let item = items
            .as_array()
            .unwrap()
            .iter()
            .find(|item| {
                item["name"]
                    .as_str()
                    .is_some_and(|name| name.ends_with(label))
            })
            .unwrap();
        depot_ids.push(item["id"].as_i64().unwrap());
    }
    let [book, equipment, bounty, improved] = depot_ids[..] else {
        panic!("Expected each depot catalog selection");
    };
    let mut cosmetics = Vec::new();
    for (path, name) in [
        ("/styles-2d", "Veteran (Carro da Combattimento 45 t)"),
        ("/styles-3d", "Proserpina ("),
        ("/crew-skins", "Birthday Skill4ltu"),
    ] {
        assert_eq!(player.asks_async(get(path)).await.status(), 401);
        let response = admin.asks_async(get(path)).await;
        assert_eq!(response.status(), 200);
        let entries = json(response).await;
        let item = entries
            .as_array()
            .unwrap()
            .iter()
            .find(|item| {
                item["name"]
                    .as_str()
                    .is_some_and(|value| value.starts_with(name))
            })
            .unwrap_or_else(|| panic!("Missing {name} in {path}"));
        if path == "/styles-2d" || path == "/styles-3d" {
            let names = entries
                .as_array()
                .unwrap()
                .iter()
                .map(|style| style["name"].as_str().unwrap())
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(
                names.len(),
                entries.as_array().unwrap().len(),
                "style picker labels are unique"
            );
            if path == "/styles-2d" {
                assert!(names.contains("Black Widow (France)"));
                assert!(names.contains("Black Widow (Germany)"));
                assert_eq!(
                    names
                        .iter()
                        .filter(|name| name.starts_with("Black Widow ("))
                        .count(),
                    11
                );
                assert!(names.contains("Hunt · Red (France)"));
            }
        }
        if path == "/styles-3d" {
            assert_eq!(item["name"], "Proserpina (Carro da Combattimento 45 t)");
            assert!(entries.as_array().unwrap().iter().any(|style| {
                style["name"]
                    .as_str()
                    .is_some_and(|name| name.ends_with("(M4A3E8 Sherman, outfit locked)"))
            }));
        }
        cosmetics.push(item["id"].as_i64().unwrap());
    }
    let [style_2d, style, skin] = cosmetics[..] else {
        panic!("Expected new cosmetic grant catalogs");
    };
    let path = "/special-recruits";
    assert_eq!(player.asks_async(get(path)).await.status(), 401);
    let response = admin.asks_async(get(path)).await;
    assert_eq!(response.status(), 200);
    let entries = json(response).await;
    let nation_group = |nation: &str, group| {
        let index = wot_resources::NATIONS
            .iter()
            .position(|&code| code == nation)
            .unwrap();
        (i64::try_from(index).unwrap() << 16) | group
    };
    let country_options = |id| {
        let mut matching = entries
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["countries"].as_array().unwrap())
            .filter(|countries| countries.iter().any(|country| country["id"] == id));
        let countries = matching.next().expect("Recruit country is in the catalog");
        assert!(matching.next().is_none());
        countries
    };
    let birthday = country_options(nation_group("france", 218));
    assert!(birthday.iter().any(|country| country["name"] == "France"));
    assert!(
        birthday
            .iter()
            .any(|country| country["id"] == nation_group("germany", 218))
    );
    let recruit = nation_group("germany", 74);
    let miho = country_options(recruit);
    assert_eq!(miho.len(), 1);
    assert_eq!(miho[0]["name"], "Germany");
    let grant_path = format!("/players/{player_id}/grants");
    let components = r#"{"kind":"currency","currency":"equipment_components","amount":71}"#;
    assert_eq!(
        player
            .attempts_to_async(post(&grant_path, components))
            .await
            .status(),
        401
    );
    for (body, status, expected) in [
        (
            serde_json::from_str(components).unwrap(),
            200,
            serde_json::json!({"equipment_components": "71"}),
        ),
        (
            serde_json::json!({"kind": "crew_book", "id": book, "count": 3}),
            200,
            serde_json::json!({"depot": {book.to_string(): 3}}),
        ),
        (
            serde_json::json!({"kind": "experimental_equipment", "id": equipment, "count": 2}),
            200,
            serde_json::json!({"depot": {book.to_string(): 3, equipment.to_string(): 2}}),
        ),
        (
            serde_json::json!({"kind": "bounty_equipment", "id": bounty, "count": 1}),
            200,
            serde_json::json!({"depot": {book.to_string(): 3, equipment.to_string(): 2, bounty.to_string(): 1}}),
        ),
        (
            serde_json::json!({"kind": "improved_equipment", "id": improved, "count": 1}),
            200,
            serde_json::json!({"depot": {book.to_string(): 3, equipment.to_string(): 2, bounty.to_string(): 1, improved.to_string(): 1}}),
        ),
        (
            serde_json::json!({"kind": "improved_equipment", "id": equipment, "count": 1}),
            422,
            serde_json::json!({"message": "Select Improved Equipment from the installed catalog."}),
        ),
        (
            serde_json::json!({"kind": "experimental_equipment", "id": book, "count": 1}),
            422,
            serde_json::json!({"message": "Select Experimental Equipment from the installed catalog."}),
        ),
        (
            serde_json::json!({"kind": "bounty_equipment", "id": equipment, "count": 1}),
            422,
            serde_json::json!({"message": "Select Bounty Equipment from the installed catalog."}),
        ),
        (
            serde_json::json!({"kind": "style2d", "id": style_2d, "count": 1}),
            200,
            serde_json::json!({"styles_2d": {style_2d.to_string(): 1}, "styles_3d": {}}),
        ),
        (
            serde_json::json!({"kind": "style2d", "id": style, "count": 1}),
            422,
            serde_json::json!({"message": "Select a style of the requested type from the installed catalog."}),
        ),
        (
            serde_json::json!({"kind": "style3d", "id": style, "count": 1}),
            200,
            serde_json::json!({"styles_3d": {style.to_string(): 1}}),
        ),
        (
            serde_json::json!({"kind": "style3d", "id": style, "count": 1}),
            422,
            serde_json::json!({"message": "The grant would exceed the style ownership limit."}),
        ),
        (
            serde_json::json!({"kind": "crew_skin", "id": skin, "count": 1}),
            200,
            serde_json::json!({"crew_skins": {skin.to_string(): 1}}),
        ),
        (
            serde_json::json!({"kind": "special_recruit", "id": recruit}),
            200,
            serde_json::json!({"special_recruits": {recruit.to_string(): 1}}),
        ),
        (
            serde_json::json!({"kind": "special_recruit", "id": recruit}),
            409,
            serde_json::json!({"message": "The player already has this special recruit."}),
        ),
    ] {
        let response = admin
            .attempts_to_async(post(&grant_path, &body.to_string()))
            .await;
        assert_eq!(response.status(), status);
        let response = json(response).await;
        if status == 200 {
            assert_eq!(response["delivery"], "on_next_sync");
            for (key, value) in expected.as_object().unwrap() {
                assert_eq!(response["garage"][key], *value);
            }
        } else {
            assert_eq!(response, expected);
        }
    }
    let garage = json(
        admin
            .asks_async(get(&format!("/players/{player_id}/garage")))
            .await,
    )
    .await;
    assert_eq!(garage["equipment_components"], "71");
    assert_eq!(
        garage["depot"],
        serde_json::json!({book.to_string(): 3, equipment.to_string(): 2, bounty.to_string(): 1, improved.to_string(): 1})
    );

    verify_grant_retries(
        &service,
        &Accounts::new(repository.clone()),
        player_id,
        components,
        |body| request("POST", &grant_path, &owner_cookie, body),
    )
    .await;

    let game_account = Accounts::new(repository.clone())
        .authenticate(claimed_email, "Tank123!".into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        game_account.display_name,
        registered["display_name"].as_str().unwrap()
    );
    let other_garage = format!("/players/{}/garage", owner["id"].as_str().unwrap());
    let other_grants = format!("/players/{}/grants", owner["id"].as_str().unwrap());
    assert_eq!(player.asks_async(get("/players")).await.status(), 401);
    assert_eq!(player.asks_async(get("/battles/saved")).await.status(), 401);
    assert_eq!(
        player.asks_async(get("/battles/history")).await.status(),
        401
    );
    assert_eq!(
        player
            .attempts_to_async(post("/battles/saved", "{}"))
            .await
            .status(),
        401
    );
    assert_eq!(player.asks_async(get(&other_garage)).await.status(), 401);
    assert_eq!(
        player
            .attempts_to_async(post(
                &other_grants,
                r#"{"kind":"currency","currency":"gold","amount":1}"#
            ))
            .await
            .status(),
        401,
    );
    let player_role = format!("/players/{}/role", registered["id"].as_str().unwrap());
    assert_eq!(
        admin
            .attempts_to_async(post(&player_role, r#"{"role":"admin"}"#))
            .await
            .status(),
        204
    );
    assert_eq!(player.asks_async(get("/players")).await.status(), 401);
    assert_eq!(player.asks_async(get("/me/garage")).await.status(), 401);
    assert_eq!(
        admin
            .attempts_to_async(post(&player_role, r#"{"role":"player"}"#))
            .await
            .status(),
        204
    );

    let owner_role = format!("/players/{}/role", owner["id"].as_str().unwrap());
    assert_eq!(
        admin
            .attempts_to_async(post(&owner_role, r#"{"role":"player"}"#))
            .await
            .status(),
        403
    );

    let created = admin
        .attempts_to_async(post("/players", second_account))
        .await;
    assert_eq!(created.status(), 201);
    let second = json(created).await;
    assert_eq!(second["role"], "player");
    assert_eq!(
        visitor
            .attempts_to_async(post("/session", second_login))
            .await
            .status(),
        204
    );
    let second_admin_id = second["id"].as_str().unwrap();
    let second_role = format!("/players/{second_admin_id}/role");
    let mut without_header = request("POST", &second_role, &owner_cookie, r#"{"role":"admin"}"#);
    without_header.headers_mut().remove("x-wot-admin");
    assert_eq!(service.call(without_header).await.unwrap().status(), 403);
    assert_eq!(
        admin
            .attempts_to_async(post(&second_role, r#"{"role":"admin"}"#))
            .await
            .status(),
        204
    );
    let second_cookie = session_cookie(
        visitor
            .attempts_to_async(post("/session", second_login))
            .await,
    );
    let mut second_admin = dashboard_user("Second administrator", &service, &second_cookie);
    let restored_service = build_router(&restarted);
    let mut restored_admin = dashboard_user("Returning owner", &restored_service, &owner_cookie);
    let setup_id =
        battle_library::exercise(&mut admin, &mut restored_admin, &mut second_admin).await;

    let (first, second) = tokio::join!(
        admin.attempts_to_async(post(&second_role, r#"{"role":"player"}"#)),
        second_admin.attempts_to_async(post(&owner_role, r#"{"role":"player"}"#)),
    );
    let (first, second) = (first.status(), second.status());
    let (active_cookie, revoked_cookie, revoked_role, revoked_login) =
        match (first.as_u16(), second.as_u16()) {
            (204, 401) => (&owner_cookie, &second_cookie, &second_role, second_login),
            (401, 204) => (&second_cookie, &owner_cookie, &owner_role, first_login),
            result => panic!("unexpected concurrent demotion results: {result:?}"),
        };
    let mut active = dashboard_user("Remaining administrator", &service, active_cookie);
    let revoked = dashboard_user("Demoted administrator", &service, revoked_cookie);
    assert_eq!(revoked.asks_async(get("/players")).await.status(), 401);
    assert_eq!(
        visitor
            .attempts_to_async(post("/session", revoked_login))
            .await
            .status(),
        204
    );
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM accounts.accounts WHERE role = 'admin'")
            .fetch_one(&repository.connection_pool())
            .await
            .unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        active
            .attempts_to_async(post(revoked_role, r#"{"role":"admin"}"#))
            .await
            .status(),
        204
    );
    assert_eq!(revoked.asks_async(get("/players")).await.status(), 401);

    let logout = active.attempts_to_async(post("/logout", "{}")).await;
    assert_eq!(logout.status(), 204);
    assert!(
        logout.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(active.asks_async(get("/players")).await.status(), 401);
    assert_eq!(
        json(active.asks_async(get("/session")).await).await["status"],
        "signed_out"
    );
    let expired_cookie = session_cookie(
        visitor
            .attempts_to_async(post("/session", first_login))
            .await,
    );
    let expired = dashboard_user("Expired session", &service, &expired_cookie);
    sqlx::query("UPDATE accounts.web_sessions SET expires_at = now() - interval '1 second'")
        .execute(&repository.connection_pool())
        .await
        .unwrap();
    assert_eq!(expired.asks_async(get("/players")).await.status(), 401);

    assert_eq!(expired.asks_async(get(CATALOG)).await.status(), 401);

    let mut wrong_case: serde_json::Value = serde_json::from_str(first_login).unwrap();
    wrong_case["email"] = owner["username"]
        .as_str()
        .unwrap()
        .to_ascii_uppercase()
        .into();
    let wrong_case = wrong_case.to_string();
    assert_eq!(
        visitor
            .attempts_to_async(post("/session", &wrong_case))
            .await
            .status(),
        401
    );
    sqlx::query("UPDATE accounts.accounts SET role = 'player'")
        .execute(&repository.connection_pool())
        .await
        .unwrap();
    assert_eq!(
        json(visitor.asks_async(get("/session")).await).await["status"],
        "signed_out"
    );
    assert_eq!(
        visitor
            .attempts_to_async(post("/setup", OWNER))
            .await
            .status(),
        409
    );

    drop(stop);
    worker.await.unwrap().unwrap();
    let spans = exporter.get_finished_spans().unwrap();
    let child = |parent: &SpanData, name| {
        spans
            .iter()
            .find(|span| span.parent_span_id == parent.span_context.span_id() && span.name == name)
            .unwrap_or_else(|| panic!("Missing {name} under {}", parent.name))
    };
    verify_grant_retry_traces(&spans, child);
    battle_library::verify_traces(
        &spans,
        owner["id"].as_str().unwrap(),
        second_admin_id,
        &setup_id,
    );
    let sign_out = spans
        .iter()
        .find(|span| span.name == "admin.sign_out")
        .unwrap();
    assert_eq!(
        attribute(sign_out, "input.session.present").as_deref(),
        Some("true")
    );
    let sign_out_root = spans
        .iter()
        .find(|span| span.span_context.span_id() == sign_out.parent_span_id)
        .unwrap();
    assert_eq!(sign_out_root.name, "admin.http.request");
    assert_eq!(
        sign_out_root.parent_span_id,
        SpanId::from_hex("1234567890abcdef").unwrap()
    );
    assert_eq!(
        attribute(sign_out_root, "http.response.status_code").as_deref(),
        Some("204")
    );
    assert_eq!(
        sign_out_root.span_context.trace_id(),
        sign_out.span_context.trace_id()
    );
    let revoke = child(sign_out, "accounts.web.close_session");
    assert_eq!(
        attribute(revoke, "output.session_count").as_deref(),
        Some("1")
    );
    let query = child(revoke, "postgresql.query");
    assert!(
        attribute(query, "db.query.text")
            .unwrap()
            .contains("secret_hash = $1")
    );
    for (outcome, status, email_bytes, display_name_bytes) in [
        (
            "invalid_email",
            "422",
            "owner@localhost".len(),
            "Owner_One".len(),
        ),
        (
            "invalid_display_name",
            "422",
            "owner@example.test".len(),
            " Owner_One".len(),
        ),
        (
            "invalid_password",
            "422",
            "owner@example.test".len(),
            "Owner_One".len(),
        ),
        (
            "created",
            "201",
            owner["username"].as_str().unwrap().len(),
            owner["display_name"].as_str().unwrap().len(),
        ),
    ] {
        let handler = spans
            .iter()
            .find(|span| {
                span.name == "admin.players.bootstrap"
                    && attribute(span, "output.outcome").as_deref() == Some(outcome)
            })
            .unwrap();
        let root = spans
            .iter()
            .find(|span| {
                span.name == "admin.http.request"
                    && span.span_context.span_id() == handler.parent_span_id
            })
            .unwrap();
        assert_eq!(
            handler.span_context.trace_id(),
            root.span_context.trace_id()
        );
        assert_eq!(
            root.parent_span_id,
            SpanId::from_hex("1234567890abcdef").unwrap()
        );
        assert_eq!(
            attribute(root, "http.response.status_code").as_deref(),
            Some(status)
        );
        let validation = child(handler, "accounts.bootstrap.validate");
        assert_eq!(
            validation.span_context.trace_id(),
            root.span_context.trace_id()
        );
        assert_eq!(
            attribute(validation, "ddd.bounded_context.name").as_deref(),
            Some("accounts")
        );
        for span in [root, handler, validation] {
            assert_eq!(
                attribute(span, "input.email.bytes"),
                Some(email_bytes.to_string())
            );
            assert_eq!(
                attribute(span, "input.display_name.bytes"),
                Some(display_name_bytes.to_string())
            );
        }
        let provisioned = spans.iter().any(|span| {
            span.parent_span_id == handler.span_context.span_id()
                && span.name == "accounts.players.bootstrap_admin"
        });
        assert_eq!(provisioned, outcome == "created");
    }
    for (kind, item, count, status) in [
        ("currency", None, "71", "200"),
        ("crew_book", Some(book), "3", "200"),
        ("experimental_equipment", Some(equipment), "2", "200"),
        ("experimental_equipment", Some(book), "1", "422"),
        ("bounty_equipment", Some(bounty), "1", "200"),
        ("bounty_equipment", Some(equipment), "1", "422"),
        ("improved_equipment", Some(improved), "1", "200"),
        ("improved_equipment", Some(equipment), "1", "422"),
        ("style2d", Some(style_2d), "1", "200"),
        ("style2d", Some(style), "1", "422"),
        ("style3d", Some(style), "1", "200"),
        ("style3d", Some(style), "1", "422"),
        ("crew_skin", Some(skin), "1", "200"),
        ("special_recruit", Some(recruit), "", "200"),
        ("special_recruit", Some(recruit), "", "409"),
    ] {
        let root = spans
            .iter()
            .find(|span| {
                span.name == "admin.http.request"
                    && attribute(span, "input.grant.kind").as_deref() == Some(kind)
                    && attribute(span, "http.response.status_code").as_deref() == Some(status)
            })
            .unwrap();
        assert_eq!(
            root.parent_span_id,
            SpanId::from_hex("1234567890abcdef").unwrap()
        );
        assert_eq!(
            attribute(root, "input.account_id"),
            Some(player_id.to_string())
        );
        if let Some(item) = item {
            assert_eq!(attribute(root, "input.item"), Some(item.to_string()));
            assert_eq!(
                attribute(root, "input.count").as_deref(),
                (!count.is_empty()).then_some(count)
            );
        } else {
            assert_eq!(
                attribute(root, "input.grant.currency").as_deref(),
                Some("equipment_components")
            );
            assert_eq!(attribute(root, "input.amount").as_deref(), Some(count));
        }
        assert_eq!(
            attribute(child(root, "admin.authenticate"), "output.outcome").as_deref(),
            Some("authorized")
        );
        let handler = child(root, "admin.garage.grant");
        let request = child(handler, "player_sessions.grants.grant");
        let gateway = child(request, "player_sessions.gateway.grant");
        let plan = child(gateway, "accounts.grants.plan_grant");
        let reply = child(gateway, "player_sessions.gateway.grant_response");
        if status == "200" {
            assert_eq!(
                attribute(handler, "output.delivery").as_deref(),
                Some("on_next_sync")
            );
            let commit = child(gateway, "accounts.garage.commit_progression");
            let save = child(
                child(commit, "accounts.save_progression"),
                "accounts.postgres.save_progression",
            );
            assert!(spans.iter().any(|span| {
                span.parent_span_id == save.span_context.span_id()
                    && attribute(span, "db.operation.name").as_deref() == Some("UPDATE")
                    && attribute(span, "db.query.text").is_some()
            }));
            child(reply, "player_sessions.publish_account_change");
        } else {
            assert!(matches!(
                plan.status,
                opentelemetry::trace::Status::Error { .. }
            ));
            assert!(!spans.iter().any(|span| {
                span.parent_span_id == gateway.span_context.span_id()
                    && span.name == "accounts.garage.commit_progression"
            }));
        }
    }

    for (handler, outcome, status) in [
        ("store.catalog_request", "success", "200"),
        ("store.purchase_request", "success", "200"),
        ("store.purchase_request", "stale", "409"),
    ] {
        let operation = spans
            .iter()
            .find(|span| {
                span.name == handler
                    && attribute(span, "input.channel").as_deref() == Some("dashboard")
                    && attribute(span, "output.outcome").as_deref() == Some(outcome)
            })
            .unwrap();
        assert_eq!(attribute(operation, "user.id"), Some(player_id.to_string()));
        assert_eq!(
            attribute(operation, "ddd.bounded_context.name").as_deref(),
            Some("store")
        );
        let root = spans
            .iter()
            .find(|span| span.span_context.span_id() == operation.parent_span_id)
            .unwrap();
        assert_eq!(root.name, "admin.http.request");
        assert_eq!(
            root.parent_span_id,
            SpanId::from_hex("1234567890abcdef").unwrap()
        );
        assert_eq!(
            root.span_context.trace_id(),
            operation.span_context.trace_id()
        );
        assert_eq!(
            attribute(root, "http.response.status_code").as_deref(),
            Some(status)
        );
        let auth = child(root, "admin.authenticate");
        assert_eq!(
            attribute(auth, "output.outcome").as_deref(),
            Some("authorized")
        );
        if handler.ends_with("catalog_request") {
            let load = child(operation, "store.dashboard_account");
            let snapshot = child(load, "accounts.snapshot");
            let repository = child(snapshot, "accounts.postgres.snapshot");
            let read = child(repository, "accounts.postgres.read_snapshot");
            assert!(attribute(child(read, "postgresql.query"), "db.query.text").is_some());
        } else {
            let quote = child(operation, "store.resolve_quote");
            assert_eq!(
                attribute(quote, "output.outcome").as_deref(),
                Some("quoted")
            );
            let purchase = child(operation, "player_sessions.store.purchase");
            child(purchase, "accounts.store.plan_purchase");
            let completion = child(purchase, "player_sessions.store.complete_purchase");
            if outcome == "success" {
                let commit = child(purchase, "accounts.garage.commit_progression");
                let save = child(
                    child(commit, "accounts.save_progression"),
                    "accounts.postgres.save_progression",
                );
                assert!(attribute(child(save, "postgresql.query"), "db.query.text").is_some());
                let published = child(completion, "player_sessions.publish_account_change");
                assert_eq!(
                    attribute(published, "output.delivery").as_deref(),
                    Some("next_sync")
                );
            } else {
                assert_eq!(
                    attribute(completion, "output.success").as_deref(),
                    Some("false")
                );
            }
        }
    }

    for (name, key, outcome, status) in [
        ("admin.sign_in", "output.outcome", "authorized", "204"),
        ("admin.sign_in", "output.outcome", "rejected", "401"),
        (
            "admin.players.change_role",
            "output.outcome",
            "updated",
            "204",
        ),
        (
            "admin.players.change_role",
            "output.outcome",
            "own_role",
            "403",
        ),
        (
            "web_panel.registration.create",
            "output.outcome",
            "created",
            "201",
        ),
        (
            "web_panel.registration.create",
            "output.outcome",
            "duplicate_username",
            "409",
        ),
        (
            "web_panel.registration.create",
            "output.outcome",
            "duplicate_login",
            "409",
        ),
        (
            "web_panel.registration.create",
            "output.outcome",
            "invalid_email",
            "422",
        ),
        (
            "web_panel.registration.create",
            "output.outcome",
            "invalid_password",
            "422",
        ),
        (
            "web_panel.registration.check_username",
            "output.username.available",
            "false",
            "200",
        ),
        (
            "web_panel.garage.show_own",
            "user.id",
            registered["id"].as_str().unwrap(),
            "200",
        ),
    ] {
        let span = spans
            .iter()
            .find(|span| span.name == name && attribute(span, key).as_deref() == Some(outcome))
            .unwrap();
        let root = spans
            .iter()
            .find(|root| {
                root.name == "admin.http.request"
                    && root.span_context.span_id() == span.parent_span_id
            })
            .unwrap();
        assert_eq!(
            root.parent_span_id,
            SpanId::from_hex("1234567890abcdef").unwrap()
        );
        assert_eq!(
            attribute(root, "http.response.status_code").as_deref(),
            Some(status)
        );
        assert!(
            spans
                .iter()
                .filter(|child| child.name == "postgresql.query")
                .any(|child| {
                    let mut parent = child.parent_span_id;
                    while let Some(ancestor) = spans
                        .iter()
                        .find(|candidate| candidate.span_context.span_id() == parent)
                    {
                        if parent == span.span_context.span_id() {
                            return true;
                        }
                        parent = ancestor.parent_span_id;
                    }
                    false
                }),
            "{name}: no SQL descendant"
        );
    }
    let exported = format!("{spans:?}");
    for excluded in [
        "owner@example.test",
        "recruit@example.test",
        "First-admin-password1!",
        "Other-player-password2!",
        "weak-setup-password",
        "owner@localhost",
        "wrong-password",
        "signup@example.test",
        "rival@example.test",
        "Tank123!",
        "TankTest!",
        "Different123!",
        "NewCadet",
        "newcadet",
        "Private draft",
        "private DRAFT",
        "Absent host",
        "Saved driver",
        player_cookie.split_once('=').unwrap().1,
        owner_cookie.split_once('=').unwrap().1,
        second_cookie.split_once('=').unwrap().1,
    ] {
        assert!(!exported.contains(excluded));
    }
    sqlx::query(&format!("DROP DATABASE {database} WITH (FORCE)"))
        .execute(&root_pool)
        .await
        .unwrap();
}

async fn json(response: Response) -> serde_json::Value {
    serde_json::from_slice::<serde_json::Value>(
        &to_bytes(response.into_body(), 1024 * 1024).await.unwrap(),
    )
    .unwrap()
}

async fn verify_grant_retries(
    service: &TowerToHyperService<axum::Router>,
    accounts: &Accounts,
    player_id: i64,
    components: &str,
    request: impl Fn(&str) -> Request,
) {
    let send_keyed = |key: &'static str, body: &str| {
        let mut grant = request(body);
        grant
            .headers_mut()
            .insert("idempotency-key", key.parse().unwrap());
        grant.headers_mut().insert(
            "traceparent",
            "00-abcdef0123456789abcdef0123456789-2234567890abcdef-01"
                .parse()
                .unwrap(),
        );
        service.call(grant)
    };
    const FIRST_GRANT: &str = "00000000-0000-4000-8000-000000000001";
    const SECOND_GRANT: &str = "00000000-0000-4000-8000-000000000002";
    let before = accounts.snapshot(player_id).await.unwrap();
    let original_revision = before.revision;
    let initial_balance = before.balances.equipment_components;
    for keys in [&["bad key"][..], &[FIRST_GRANT, SECOND_GRANT][..]] {
        let mut invalid = request(components);
        for key in keys {
            invalid
                .headers_mut()
                .append("idempotency-key", key.parse().unwrap());
        }
        assert_eq!(
            service.call(invalid).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    let response = send_keyed(FIRST_GRANT, components).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    drop(response); // The caller lost the first reply after the commit.
    let retry = send_keyed(FIRST_GRANT, components).await.unwrap();
    assert_eq!(retry.status(), StatusCode::OK);
    let retry = json(retry).await;
    assert_eq!(retry["delivery"], "already_applied");
    assert_eq!(
        retry["garage"]["equipment_components"],
        (initial_balance + 71).to_string()
    );
    assert_eq!(
        retry["committed_revision"],
        (original_revision + 1).to_string()
    );

    let separate = send_keyed(SECOND_GRANT, components).await.unwrap();
    assert_eq!(separate.status(), StatusCode::OK);
    let separate = json(separate).await;
    assert_eq!(
        separate["garage"]["equipment_components"],
        (initial_balance + 142).to_string()
    );
    assert_eq!(
        separate["committed_revision"],
        (original_revision + 2).to_string()
    );
    let replay = json(send_keyed(FIRST_GRANT, components).await.unwrap()).await;
    assert_eq!(replay["garage"], separate["garage"]);
    assert_eq!(replay["committed_revision"], retry["committed_revision"]);
    let changed = r#"{"kind":"currency","currency":"equipment_components","amount":2}"#;
    assert_eq!(
        send_keyed(FIRST_GRANT, changed).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let snapshot = accounts.snapshot(player_id).await.unwrap();
    assert_eq!(snapshot.revision, original_revision + 2);
    assert_eq!(
        snapshot.balances.equipment_components,
        initial_balance + 142
    );
}

fn verify_grant_retry_traces<'a>(
    spans: &'a [SpanData],
    child: impl Fn(&SpanData, &'static str) -> &'a SpanData,
) {
    let keyed_parent = SpanId::from_hex("2234567890abcdef").unwrap();
    let mut keyed_outcomes = Vec::new();
    for root in spans
        .iter()
        .filter(|span| span.parent_span_id == keyed_parent)
    {
        let handler = child(root, "admin.garage.grant");
        let request = child(handler, "player_sessions.grants.grant");
        let gateway = child(request, "player_sessions.gateway.grant");
        let response = child(gateway, "player_sessions.gateway.grant_response");
        let outcome = attribute(response, "output.outcome").unwrap();
        let lookup = child(gateway, "accounts.grants.find_receipt");
        let lookup_sql = child(lookup, "postgresql.query");
        assert!(
            attribute(lookup_sql, "db.query.text")
                .unwrap()
                .contains("FROM accounts.grant_receipts")
        );
        let save = spans.iter().find(|span| {
            span.parent_span_id == gateway.span_context.span_id()
                && span.name == "accounts.postgres.save_grant"
        });
        if outcome == "committed" {
            let save = save.expect("A fresh grant commits its receipt and balance together");
            let statements: Vec<_> = spans
                .iter()
                .filter(|span| span.parent_span_id == save.span_context.span_id())
                .filter_map(|span| attribute(span, "db.query.text"))
                .collect();
            assert!(
                statements
                    .iter()
                    .any(|sql| sql.starts_with("INSERT INTO accounts.grant_receipts"))
            );
            assert!(
                statements
                    .iter()
                    .any(|sql| sql.starts_with("UPDATE accounts.accounts"))
            );
            assert!(statements.iter().any(|sql| sql == "COMMIT"));
        } else {
            assert!(save.is_none());
            assert_eq!(
                attribute(lookup, "output.outcome").as_deref(),
                Some(outcome.as_str())
            );
        }
        let published = spans.iter().any(|span| {
            span.parent_span_id == response.span_context.span_id()
                && span.name == "player_sessions.publish_account_change"
        });
        assert_eq!(published, outcome == "committed");
        keyed_outcomes.push(outcome);
    }
    keyed_outcomes.sort();
    assert_eq!(
        keyed_outcomes,
        [
            "committed",
            "committed",
            "operation_conflict",
            "replayed",
            "replayed"
        ]
    );
}
