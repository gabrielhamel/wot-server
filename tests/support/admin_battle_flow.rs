use super::{Peer, ScriptDispatch, Value, equipment_flow, player_fixture, telemetry_capture};
use axum::{
    body::{Body, to_bytes},
    extract::Request,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hyper::service::Service;
use hyper_util::service::TowerToHyperService;
use opentelemetry::trace::SpanId;
use opentelemetry_sdk::trace::{InMemorySpanExporter, SpanData};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio_stream::wrappers::ReceiverStream;
use wot_accounts::test_support::{
    self as accounts, Accounts, CosmeticState, GarageCatalog, OutfitSeason, PostgresPlayers,
    VehicleAmmunition, VehicleOutfit,
};
use wot_bot_protocol::{
    self as bot_api, bot_connector_client::BotConnectorClient, client_message,
    server_message::Message as GrpcEvent,
};
use wot_platform::mercury::script::StringValue;
use wot_player_administration::contract::{DashboardConfig, router};
use wot_player_sessions::{Gateway, GatewayConfig};

#[path = "quickybaby_trace.rs"]
mod quickybaby_trace;
use super::training_room_flow::gun_markers;
use quickybaby_trace::{TracedConnector, verify_connector_traces};

use super::player_actions::{enter_garage, player, sync_garage};
use wot_screenplay::Actor;

struct BattleDashboard<'a> {
    api: &'a TowerToHyperService<axum::Router>,
    runtime: &'a tokio::runtime::Handle,
    cookie: &'a str,
}

impl BattleDashboard<'_> {
    fn request(&self, method: &str, path: &str, body: Json) -> (u16, Json) {
        let req = Request::builder()
            .method(method)
            .uri(format!("/api/admin{path}"))
            .header("cookie", self.cookie)
            .header("content-type", "application/json")
            .header("x-wot-admin", "1")
            .header(
                "traceparent",
                "00-29c2a78c107b11efaef448210f071ee0-2a70f170c9056666-01",
            )
            .body(Body::from(body.to_string()))
            .unwrap();
        self.runtime.block_on(async {
            let response =
                tokio::time::timeout(std::time::Duration::from_secs(45), self.api.call(req))
                    .await
                    .expect("dashboard request timed out")
                    .unwrap();
            let status = response.status().as_u16();
            let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            (status, serde_json::from_slice::<Json>(&body).unwrap())
        })
    }
}

fn battle_options(dashboard: &BattleDashboard<'_>) -> (u16, Json) {
    dashboard.request("GET", "/battles", Json::Null)
}

fn bot_connectors(dashboard: &BattleDashboard<'_>) -> (u16, Json) {
    dashboard.request("GET", "/battles/bot-connectors", Json::Null)
}

fn loadout_for(path: &str) -> impl FnOnce(&BattleDashboard<'_>) -> (u16, Json) {
    move |dashboard| dashboard.request("GET", path, Json::Null)
}

fn launch_battle(settings: Json) -> impl FnOnce(&mut BattleDashboard<'_>) -> (u16, Json) {
    move |dashboard| dashboard.request("POST", "/battles", settings)
}

fn latest_battle(dashboard: &BattleDashboard<'_>) -> (Json, Json) {
    let (status, page) = dashboard.request("GET", "/battles/history", Json::Null);
    assert_eq!(status, 200, "{page}");
    let latest = &page["data"][0];
    assert_eq!(latest.get("name"), Some(&Json::Null));
    assert!(latest["created_at"].is_u64());
    assert!(latest.get("setup").is_none());
    let id = latest["id"].as_str().unwrap();
    let (status, setup) = dashboard.request("GET", &format!("/battles/history/{id}"), Json::Null);
    assert_eq!(status, 200, "{setup}");
    assert_eq!(
        latest["player_count"],
        setup["players"].as_array().unwrap().len()
    );
    assert_eq!(latest["bot_count"], setup["bots"].as_array().unwrap().len());
    assert!(!setup.to_string().contains("connector_id"));
    (page, setup)
}

fn exercise_bot_only_battle(
    admin: &mut Actor<BattleDashboard<'_>>,
    script: &ScriptDispatch,
    bot_address: std::net::SocketAddr,
    metrics: &telemetry_capture::GatewayMetrics,
    arena: i32,
    vehicle: i64,
) -> u64 {
    let setup = |bots: Json| {
        launch_battle(json!({
            "arena_type": arena, "duration_seconds": 300, "players": [], "bots": bots,
            "parameters": {"countdown_seconds": 1, "results_seconds": 0}
        }))
    };
    let stationary = json!({"team": 2, "loadout": {"vehicle": vehicle}});
    for roster in [json!([]), json!([stationary])] {
        assert_eq!(admin.attempts_to(setup(roster)).0, 400);
    }

    let runtime = admin.ability().runtime;
    let (reports, stream, connector) = connect_bot(runtime, bot_address, "Solo driver", None);
    let roster_with_driver = json!([
        {"team": 1, "behavior": "connector", "connector_id": connector.session_id,
         "loadout": {"vehicle": vehicle}},
        stationary
    ]);
    let failed = decline_invitation(runtime, reports.clone(), stream, |invite| {
        let mut peer = Peer::new(None);
        let super::LoginResponse::Success(ticket) = peer.authenticate(
            invite.login_address.parse().unwrap(),
            &invite.username,
            &invite.password,
        ) else {
            panic!("expected temporary admission");
        };
        (peer, ticket)
    });
    let (status, error) = admin.attempts_to(setup(roster_with_driver.clone()));
    assert_eq!(status, 409, "{error}");
    assert_eq!(
        error["message"],
        "Bot 1 could not join the battle. Check its game server connection and try again."
    );
    let (stream, (mut rejected, ticket)) = runtime.block_on(failed).unwrap();
    rejected.assert_handoff_rejected(&ticket);
    metrics.assert_sessions(0, 0, 0, false);

    let assigned = assigned_peer(runtime, stream);
    let (status, receipt) = admin.attempts_to(setup(roster_with_driver));
    assert_eq!(status, 200, "{receipt}");
    assert_eq!(receipt["players_handed_off"], 0);
    assert_eq!(receipt["history_saved"], true);
    let id = receipt["battle_id"].as_u64().unwrap();
    let (mut driver, _, _stream) = runtime.block_on(assigned).unwrap();
    driver.until(script, |p| p.vehicles_info.is_some() && p.cell.is_some());
    assert_eq!(driver.entered_arena.unwrap().1, arena);
    assert_eq!(u64::from(driver.cell.as_ref().unwrap().space_id), id);
    assert!(!driver.created && !driver.shown);
    let vehicles = roster(script, &driver);
    assert_names(&vehicles, &[("Solo driver 1", 1), ("Stationary 2", 2)]);
    assert_eq!(driver.avatar_name.as_deref(), Some("Solo driver 1"));
    driver.command(script, "setClientReady", vec![]);
    driver.until(script, |p| {
        super::battle_chat_flow::active(p, 0) && p.arena_tick.is_some()
    });
    metrics.assert_sessions(0, 2, 1, true);
    driver.command(script, "leaveArena", vec![]);
    driver.until(script, |p| p.resets == 1);
    metrics.assert_sessions(0, 0, 0, true);
    let (history, setup) = admin.asks(latest_battle);
    assert_eq!(history["total"], 1);
    assert_eq!(setup["arena_type"], arena);
    assert_eq!(setup["duration_seconds"], 300);
    assert_eq!(setup["players"], json!([]));
    assert_eq!(setup["bots"][0]["connector_name"], "Solo driver");
    assert_eq!(setup["bots"][1]["behavior"], "stationary");
    assert_eq!(setup["bots"][1]["loadout"]["vehicle"], vehicle);
    assert_eq!(setup["parameters"]["countdown_seconds"].as_f64(), Some(1.0));
    id
}

fn get(span: &SpanData, field: &str) -> Option<String> {
    span.attributes
        .iter()
        .find(|attr| attr.key.as_str() == field)
        .map(|attr| attr.value.to_string())
}

fn assert_season_confirmation(spans: &[SpanData], battle: u64) {
    let child_of = |child: &SpanData, parent: &SpanData| {
        child.parent_span_id == parent.span_context.span_id()
            && child.span_context.trace_id() == parent.span_context.trace_id()
    };
    for (request, season, outcome, code) in [
        ("7268", "1", "wrong_season", "-2"),
        ("7269", "2", "confirmed", "0"),
    ] {
        let command = spans
            .iter()
            .find(|s| {
                s.name == "game.command"
                    && get(s, "rpc.method").as_deref() == Some("doCmdInt2")
                    && get(s, "input.command_id").as_deref() == Some("121")
                    && get(s, "input.request_id").as_deref() == Some(request)
            })
            .expect("season command reached the Avatar");
        assert_eq!(get(command, "output.outcome").as_deref(), Some(outcome));
        let decision = spans
            .iter()
            .find(|s| s.name == "battles.avatar_command" && child_of(s, command))
            .expect("arena verified the active vehicle and season");
        assert_eq!(get(decision, "input.battle.id"), Some(battle.to_string()));
        assert_eq!(get(decision, "input.season").as_deref(), Some(season));
        assert_eq!(get(decision, "output.outcome").as_deref(), Some(outcome));
        assert_eq!(get(decision, "output.response_code").as_deref(), Some(code));
        assert_eq!(get(decision, "output.delivery").as_deref(), Some("queued"));
        assert!(spans.iter().any(|s| {
            s.name == "mercury.response"
                && child_of(s, decision)
                && get(s, "rpc.method").as_deref() == Some("onCmdResponse")
                && get(s, "output.delivery").as_deref() == Some("sent")
        }));
    }
}

async fn finished_launch_traces(
    exporter: &InMemorySpanExporter,
    account: i64,
    battle: u64,
) -> Vec<SpanData> {
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(5);
    let account = account.to_string();
    let battle = battle.to_string();
    loop {
        let spans = exporter.get_finished_spans().unwrap();
        let launch = spans.iter().find(|span| {
            span.name == "admin.start_battle"
                && get(span, "user.id").as_ref() == Some(&account)
                && get(span, "output.battle.id").as_ref() == Some(&battle)
        });
        if let Some(launch) = launch
            && spans.iter().any(|http| {
                http.name == "admin.http.request"
                    && http.span_context.span_id() == launch.parent_span_id
                    && http.span_context.trace_id() == launch.span_context.trace_id()
            })
        {
            return spans;
        }
        assert!(
            Instant::now() < deadline,
            "Missing {} for account {account}, battle {battle}",
            if launch.is_some() {
                "admin.http.request"
            } else {
                "admin.start_battle"
            }
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn assert_battle_history_traces(spans: &[SpanData], account: i64, observer_battle: u64) {
    let mut recorded = 0;
    let mut failures = Vec::new();
    for launch in spans
        .iter()
        .filter(|span| span.name == "admin.start_battle")
    {
        let mut writes = spans.iter().filter(|span| {
            span.name == "admin.record_battle_start"
                && span.parent_span_id == launch.span_context.span_id()
        });
        if !matches!(
            get(launch, "output.outcome").as_deref(),
            Some("launched" | "launched_partial")
        ) {
            assert!(writes.next().is_none());
            continue;
        }
        let write = writes
            .next()
            .expect("launched battle has a history operation");
        assert!(writes.next().is_none());
        let http = spans
            .iter()
            .find(|span| {
                span.name == "admin.http.request"
                    && span.span_context.span_id() == launch.parent_span_id
            })
            .unwrap();
        assert_eq!(
            http.parent_span_id,
            SpanId::from_hex("2a70f170c9056666").unwrap()
        );
        assert_eq!(
            get(http, "http.response.status_code").as_deref(),
            Some("200")
        );
        assert_eq!(get(write, "user.id"), Some(account.to_string()));
        assert_eq!(
            get(write, "input.battle.id"),
            get(launch, "output.battle.id")
        );
        let failed = matches!(write.status, opentelemetry::trace::Status::Error { .. });
        assert_eq!(
            get(launch, "output.history_saved"),
            Some((!failed).to_string())
        );
        if failed {
            failures.push(get(write, "input.battle.id").unwrap());
            assert_eq!(get(write, "output.outcome").as_deref(), Some("failed"));
            assert!(!write.events.is_empty());
        } else {
            recorded += 1;
            assert_eq!(get(write, "output.outcome").as_deref(), Some("recorded"));
        }
        let queries = spans
            .iter()
            .filter(|span| {
                span.name == "postgresql.query"
                    && span.parent_span_id == write.span_context.span_id()
            })
            .collect::<Vec<_>>();
        assert_eq!(queries.len(), if failed { 2 } else { 1 });
        for span in [launch, write].into_iter().chain(queries.iter().copied()) {
            assert_eq!(span.span_context.trace_id(), http.span_context.trace_id());
            assert_eq!(
                get(span, "ddd.bounded_context.name").as_deref(),
                Some("player_administration")
            );
        }
        for query in queries {
            assert_eq!(get(query, "db.operation.name").as_deref(), Some("INSERT"));
            let sql = get(query, "db.query.text").unwrap();
            assert!(sql.contains("player_administration.") && sql.contains("$1"));
            assert_eq!(
                matches!(query.status, opentelemetry::trace::Status::Error { .. }),
                failed
            );
        }
    }
    assert!(recorded > 0);
    assert_eq!(failures, [observer_battle.to_string()]);
}

fn parent_span<'a>(spans: &'a [SpanData], child: &SpanData) -> &'a SpanData {
    spans
        .iter()
        .find(|span| {
            span.span_context.span_id() == child.parent_span_id
                && span.span_context.trace_id() == child.span_context.trace_id()
        })
        .unwrap_or_else(|| panic!("Missing parent of {}", child.name))
}

fn assert_bot_only_launch_traces(spans: &[SpanData], battle_id: u64) {
    let launch = |bots: &str, outcome: &str, status: &str| {
        let gateway = spans
            .iter()
            .find(|span| {
                span.name == "player_sessions.start_admin_battle"
                    && get(span, "input.players.count").as_deref() == Some("0")
                    && get(span, "input.bots.count").as_deref() == Some(bots)
                    && get(span, "output.outcome").as_deref() == Some(outcome)
            })
            .expect("bot-only launch");
        let handler = parent_span(spans, gateway);
        assert_eq!(handler.name, "admin.start_battle");
        assert_eq!(get(handler, "input.players.count").as_deref(), Some("0"));
        assert_eq!(get(handler, "input.bots.count").as_deref(), Some(bots));
        assert_eq!(get(handler, "output.outcome").as_deref(), Some(outcome));
        let http = parent_span(spans, handler);
        assert_eq!(http.name, "admin.http.request");
        assert_eq!(
            http.parent_span_id,
            SpanId::from_hex("2a70f170c9056666").unwrap()
        );
        assert_eq!(
            get(http, "http.response.status_code").as_deref(),
            Some(status)
        );
        (gateway, handler)
    };
    for bots in ["0", "1"] {
        let (rejected, _) = launch(bots, "invalid_setup", "400");
        assert!(!spans.iter().any(
            |span| span.parent_span_id == rejected.span_context.span_id()
                && matches!(
                    span.name.as_ref(),
                    "player_sessions.bot.assign" | "battles.prepare" | "battles.activate"
                )
        ));
    }
    let (failed, _) = launch("2", "bot_admission_failed", "409");
    let rejected = spans
        .iter()
        .find(|span| {
            span.name == "player_sessions.bot.assign"
                && span.parent_span_id == failed.span_context.span_id()
                && get(span, "input.remote").as_deref() == Some("true")
        })
        .unwrap();
    assert_eq!(get(rejected, "input.bot.slot").as_deref(), Some("1"));
    assert_eq!(get(rejected, "output.stage").as_deref(), Some("base_app"));
    assert_eq!(
        get(rejected, "output.outcome").as_deref(),
        Some("admission_failed")
    );
    for span in [rejected, failed] {
        assert!(matches!(
            span.status,
            opentelemetry::trace::Status::Error { .. }
        ));
        assert!(!span.events.is_empty());
    }
    assert!(!spans.iter().any(|span| span.name == "battles.activate"
        && span.parent_span_id == failed.span_context.span_id()));
    let (gateway, handler) = launch("2", "launched", "200");
    for span in [gateway, handler] {
        assert_eq!(get(span, "output.battle.id"), Some(battle_id.to_string()));
        assert_eq!(
            get(span, "input.bots.connector_count").as_deref(),
            Some("1")
        );
        assert_eq!(
            get(span, "output.players.handoff_count").as_deref(),
            Some("0")
        );
    }
    let children = || {
        spans
            .iter()
            .filter(|s| s.parent_span_id == gateway.span_context.span_id())
    };
    assert!(!children().any(|s| s.name == "player_sessions.handoff_to_arena"));
    for (slot, remote) in [("1", "true"), ("2", "false")] {
        let assignment = children()
            .find(|s| {
                s.name == "player_sessions.bot.assign"
                    && get(s, "input.remote").as_deref() == Some(remote)
            })
            .unwrap();
        assert_eq!(get(assignment, "input.bot.slot").as_deref(), Some(slot));
        assert_eq!(get(assignment, "output.stage").as_deref(), Some("ready"));
        for (name, field, value) in [
            ("game.authenticate", "outcome", "temporary_admission"),
            (
                "player_sessions.bot.accept_ticket",
                "output.outcome",
                "accepted",
            ),
            ("player_sessions.enable", "output.outcome", "awaiting_arena"),
        ] {
            assert!(
                spans.iter().any(|s| s.name == name
                    && s.parent_span_id == assignment.span_context.span_id()
                    && s.span_context.trace_id() == assignment.span_context.trace_id()
                    && get(s, field).as_deref() == Some(value)),
                "missing {name} for remote={remote}"
            );
        }
    }
    for name in ["battles.prepare", "battles.activate"] {
        let stage = children().find(|s| s.name == name).unwrap();
        assert_eq!(get(stage, "input.players.count").as_deref(), Some("2"));
    }
    let period = |phase: &str| {
        spans
            .iter()
            .find(|s| {
                s.name == "battles.period"
                    && get(s, "input.battle.id") == Some(battle_id.to_string())
                    && get(s, "output.phase").as_deref() == Some(phase)
            })
            .unwrap_or_else(|| panic!("missing {phase} phase for bot-only battle {battle_id}"))
    };
    assert_eq!(
        get(period("countdown"), "input.players.count").as_deref(),
        Some("2")
    );
    let result = period("finished");
    assert_eq!(
        get(result, "output.battle.winner_team").as_deref(),
        Some("2")
    );
    assert_eq!(
        get(result, "output.battle.finish_reason").as_deref(),
        Some("1")
    );
}

#[tokio::test]
async fn client_trace_identifies_an_unanswered_baseapp_handshake() {
    use std::{
        net::UdpSocket,
        time::{Duration, Instant},
    };
    use wot_platform::mercury::app::login;

    let exporter = telemetry_capture::exporter();
    let mut login = login::App::new("127.0.0.1:0".parse().unwrap()).unwrap();
    let address = login.addr().unwrap();
    let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
    let std::net::SocketAddr::V4(base) = silent.local_addr().unwrap() else {
        unreachable!()
    };
    let server = tokio::task::spawn_blocking(move || {
        let login::Event::Login(request) =
            login.poll_until(Instant::now() + Duration::from_secs(5))
        else {
            panic!("missing login request")
        };
        login
            .answer_login_success(request.addr, base, 42, String::new())
            .unwrap();
        assert!(matches!(
            login.poll_until(Instant::now()),
            login::Event::Timeout
        ));
    });
    let driver = Actor::named("Bot").who_can(wot_client::Client::new(Arc::new(
        ScriptDispatch::new(Default::default()),
    )));
    let (_stop, cancel) = tokio::sync::watch::channel(false);
    let invite = wot_client::Login {
        address,
        username: "test participant".into(),
        password: "test secret".into(),
        public_key: None,
    };
    driver
        .ability()
        .stationary(invite, cancel)
        .await
        .unwrap_err();
    server.await.unwrap();
    let spans = exporter.get_finished_spans().unwrap();
    let timeout = spans
        .iter()
        .find(|s| {
            s.name == "client.handshake"
                && get(s, "server.port") == Some(base.port().to_string())
                && get(s, "input.stage").as_deref() == Some("base_app")
        })
        .unwrap();
    assert_eq!(get(timeout, "output.outcome").as_deref(), Some("timeout"));
    assert_eq!(get(timeout, "output.attempts").as_deref(), Some("5"));
    assert!(matches!(
        timeout.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    assert!(!timeout.events.is_empty());
    assert!(spans.iter().any(|s| s.name == "client.session"
        && s.span_context.span_id() == timeout.parent_span_id
        && s.span_context.trace_id() == timeout.span_context.trace_id()
        && get(s, "output.outcome").as_deref() == Some("failed")));
    assert!(spans.iter().any(|s| s.name == "client.handshake"
        && s.parent_span_id == timeout.parent_span_id
        && s.span_context.trace_id() == timeout.span_context.trace_id()
        && get(s, "input.stage").as_deref() == Some("login_app")
        && get(s, "output.response_code").as_deref() == Some("1")
        && get(s, "output.outcome").as_deref() == Some("accepted")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires WOT_TEST_DATABASE_URL and WOT_RESOURCE_DIR with Training terrain"]
async fn dashboard_launches_player_and_bots_with_health_settings() {
    let exporter = telemetry_capture::exporter();
    let server = player_fixture::TestServer::from_environment();
    let resources = server.resources();
    let repository = server.repository(8).await;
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

    let mut crew = Accounts::new(repository.clone())
        .snapshot(account)
        .await
        .unwrap()
        .crew;
    crew.members
        .retain(|_, member| member.seat.is_none_or(|seat| seat.vehicle != 2));
    sqlx::query("UPDATE accounts.accounts SET crew_roster = $2 WHERE id = $1")
        .bind(account)
        .bind(sqlx::types::Json(crew))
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
            advertised_base: Some("198.51.100.1:30017".parse().unwrap()),
            private_key: None,
            max_clients: 32,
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
    let registry = gateway.bot_connectors();
    let bot_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bot_address = bot_listener.local_addr().unwrap();
    let (bot_stop, bot_shutdown) = tokio::sync::watch::channel(false);
    let bot_server = tokio::spawn(registry.serve(bot_listener, bot_shutdown));
    let (login, _) = gateway.addresses().unwrap();
    let history_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&server.database_url)
        .await
        .unwrap();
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
            battle_library: wot_player_administration::postgres::battle_library(
                history_pool.clone(),
            ),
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
    let (transition_battle, host_avatar, teammate_avatar, connector_spans, expected_launch_speed, controlled_seat, parameter_count, bot_only_id, observer_id) = tokio::task::spawn_blocking(move || {
        let script = ScriptDispatch::new(wot_platform::mercury::script::load(&resources).unwrap());
        let connect_driver = |name, username: &str| {
            let mut driver = player(name);
            driver.attempts_to(enter_garage(&script, login, username, "password"));
            driver.attempts_to(sync_garage(&script));
            driver.into_ability()
        };
        let cookie = format!("wot_admin_session={secret}");
        let mut admin = Actor::named("Battle administrator").who_can(BattleDashboard {
            api: &api, runtime: &runtime, cookie: &cookie,
        });
        let visitor = Actor::named("Visitor").who_can(BattleDashboard {
            api: &api, runtime: &runtime, cookie: "",
        });
        assert_eq!(visitor.asks(battle_options).0, 401);
        let (status, options) = admin.asks(battle_options);
        assert_eq!(status, 200, "{options}");
        assert_eq!(options["players"], json!([]));
        let arena = (1 << 16) | 5;
        let bot = options["custom_vehicles"].as_array().unwrap().iter()
            .find(|entry| entry["key"] == tank).unwrap()["id"].as_i64().unwrap();
        let bot_only_id = exercise_bot_only_battle(&mut admin, &script, bot_address, &metrics, arena, bot);

        let mut peer = connect_driver("Host", &login_name);
        let (status, options) = admin.asks(battle_options);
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
        let maps = options["maps"].as_array().unwrap();
        assert!(maps.iter().any(|map| map["id"] == arena && map["name"].as_str().unwrap().contains("Encounter")));
        let (status, loadout) = admin.asks(loadout_for(&format!("/battles/vehicles/{bot}")));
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
        assert_eq!(admin.attempts_to(launch_battle(battle.clone())).0, 400);
        assert_eq!(peer.resets, 0);
        battle["bots"][0]["behavior"] = json!("stationary");
        let mut invalid_behavior = battle.clone();
        invalid_behavior["bots"][0]["behavior"] = json!("unknown");
        assert_eq!(admin.attempts_to(launch_battle(invalid_behavior)).0, 422);
        battle["bots"][0]["loadout"]["equipment"] = json!([hardening]);
        battle["bots"][0]["loadout"]["consumables"] = json!([consumable]);
        battle["bots"][0]["loadout"]["crew_perks"] = json!([[9]]);
        let mut off_step = battle.clone();
        off_step["duration_seconds"] = json!(301);
        assert_eq!(admin.attempts_to(launch_battle(off_step)).0, 400);
        let mut over_limit = battle.clone();
        over_limit["bots"].as_array_mut().unwrap().resize(30, battle["bots"][1].clone());
        assert_eq!(admin.attempts_to(launch_battle(over_limit)).0, 400);
        for (field, value) in [
            ("crew_perk_efficiency", json!([101])),
            ("hit_points", json!(0)),
            ("ammunition", json!([[shell, capacity + 1]])),
            ("ammunition", json!([[shell, 1], [shell, 1]])),
            ("ammunition", json!([[0, 1]])),
        ] {
            let mut invalid = battle.clone();
            invalid["bots"][1]["loadout"][field] = value;
            assert_eq!(admin.attempts_to(launch_battle(invalid)).0, 400, "{field}");
        }
        let (bot_modules, bot_shell, _) = alternative_gun(&garage, &loadout, bot);
        let mut wrong_module = battle.clone();
        wrong_module["bots"][1]["loadout"]["modules"] = json!({"Engine": loadout["stock_modules"]["Gun"]});
        assert_eq!(admin.attempts_to(launch_battle(wrong_module)).0, 400);
        battle["bots"][1]["loadout"]["modules"] = bot_modules;
        battle["bots"][1]["loadout"]["hit_points"] = json!(71);
        let mut invalid_ramming = battle.clone();
        invalid_ramming["bots"][1]["loadout"]["ramming_dealt_multiplier"] = json!(-0.25);
        assert_eq!(admin.attempts_to(launch_battle(invalid_ramming)).0, 400);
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
            let (status, rejection) = admin.attempts_to(launch_battle(invalid));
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
        let (status, rejected) = admin.attempts_to(launch_battle(unready));
        assert_eq!(status, 409);
        assert!(rejected["message"].as_str().unwrap().contains("Crew incomplete"));

        let custom_tank = options["custom_vehicles"].as_array().unwrap().iter()
            .find(|vehicle| vehicle["key"] == "usa:A01_T1_Cunningham").unwrap()["id"].as_i64().unwrap();
        let (status, custom_options) =
            admin.asks(loadout_for(&format!("/battles/vehicles/{custom_tank}")));
        assert_eq!(status, 200, "{custom_options}");
        let (custom_modules, custom_shell, _) = alternative_gun(&garage, &custom_options, custom_tank);
        let custom_loadout = json!({
            "vehicle": custom_tank, "modules": custom_modules, "hit_points": 987, "ammunition": [[custom_shell, 5]],
        });
        let mut ambiguous = battle.clone();
        ambiguous["players"][0]["loadout"] = custom_loadout.clone();
        assert_eq!(admin.attempts_to(launch_battle(ambiguous)).0, 400);
        for loadout in [Json::Null, custom_loadout.clone()] {
            let mut invalid = battle.clone();
            invalid["players"][0]["inventory_id"] = Json::Null;
            invalid["players"][0]["loadout"] = loadout;
            invalid["players"][0]["owned_overrides"] = custom_loadout.clone();
            let (status, error) = admin.attempts_to(launch_battle(invalid));
            assert_eq!(status, 400);
            assert!(error["message"].as_str().unwrap().contains("Observer"));
        }
        battle["players"][0]["inventory_id"] = Json::Null;
        battle["players"][0]["loadout"] = custom_loadout.clone();
        let mut invalid = battle.clone();
        invalid["players"][0]["loadout"]["hit_points"] = json!(0);
        assert_eq!(admin.attempts_to(launch_battle(invalid)).0, 400);
        let custom: wot_accounts::contract::CustomBattleLoadout =
            serde_json::from_value(custom_loadout).unwrap();
        let descriptor = garage.custom_battle_vehicle(&custom, None).unwrap().unwrap().descriptor;

        let (scripted_stream, assignments, registered) = connect_bot(&runtime, bot_address, "Scripted driver", None);
        let scripted = assigned_peer(&runtime, assignments);
        let (opposition_stream, assignments, opposition) = connect_bot(&runtime, bot_address, "Opposing driver", None);
        let native_client = wot_client::Client::load(&resources).unwrap();
        let (after_exit, proceed) = tokio::sync::oneshot::channel();
        let opposing_driver = runtime.spawn(native_opponent(native_client, assignments, proceed));
        let mut first_battle = battle.clone();
        first_battle["parameters"]["results_seconds"]=json!(0);
        first_battle["bots"][0]["behavior"] = json!("connector");
        first_battle["bots"][0]["connector_id"] = json!(registered.session_id);
        first_battle["bots"][2]["behavior"] = json!("connector");
        first_battle["bots"][2]["connector_id"] = json!(opposition.session_id);
        let requested_parameters = first_battle["parameters"].clone();
        let parameter_count = requested_parameters.as_object().unwrap().len();
        let (status, launched) = admin.attempts_to(launch_battle(first_battle));
        assert_eq!(status, 200, "{launched}");
        assert_eq!(launched["players_handed_off"], 1);
        assert_eq!(launched["history_saved"], true);
        let battle_id = launched["battle_id"].as_u64().unwrap();
        assert_eq!(admin.attempts_to(launch_battle(battle.clone())).0, 409);
        let (status, busy) = admin.asks(battle_options);
        assert_eq!(status, 200);
        assert_eq!(busy["players"][0]["unavailable_reason"], "In battle");

        peer.until(&script, |p| p.resets == 1);
        assert!(peer.methods.iter().any(|(name, _)| name == "onArenaCreated"));
        peer.enable_entities();
        peer.until(&script, |p| p.arena_roster.is_some());
        assert_eq!(peer.entered_arena.unwrap().1, arena);
        assert_eq!(u64::from(peer.cell.as_ref().unwrap().space_id), battle_id);
        assert_eq!(peer.friendly_fire, Some(true));
        assert_eq!(peer.global_chat_enabled, Some(false));
        assert_eq!(peer.auto_flip, Some(false));
        let (vehicle_type, schema) = script.entity_from_name("Vehicle").unwrap();
        peer.until(&script, |p| p.arena_entities.iter()
            .filter(|entity| entity.type_id == vehicle_type).count() == 4);
        use wot_platform::mercury::net::codec::Codec;
        let own = peer.cell.as_ref().unwrap().vehicle_id;
        let participants = roster(&script, &peer);
        assert_names(&participants, &[
            ("Battle Commander", 1), ("Scripted driver 1", 1),
            ("Stationary 2", 1), ("Opposing driver 3", 2),
        ]);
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
                            let seat = participants.iter().find(|seat| seat.id == entity.entity_id).unwrap();
                            assert_eq!(info["name"], Value::String(StringValue::String(seat.name.clone())));
                            max_health = info["maxHealth"].as_i64();
                            if entity.entity_id == own {
                                assert_eq!(
                                    info["compDescr"],
                                    Value::String(StringValue::Raw(descriptor.clone())),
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
        let (mut driver, invite, stream) = runtime.block_on(scripted).unwrap();
        driver.until(&script, |p| p.vehicles_info.is_some() && p.cell.is_some());
        assert_eq!(driver.entered_arena, peer.entered_arena);
        assert!(!driver.created && !driver.shown, "temporary client went through garage");
        let controlled = driver.cell.as_ref().unwrap().vehicle_id;
        let driver_avatar = driver.player_entity_id;
        let player_avatar = peer.player_entity_id;
        assert!(bots.contains(&controlled));
        assert_eq!(driver.avatar_name.as_deref(), Some("Scripted driver 1"));
        assert_eq!(roster(&script, &driver), participants);
        driver.command(&script,"setClientReady",vec![]);
        drop((stream, scripted_stream));
        assert!(matches!(Peer::login(login, &invite.username, &invite.password, None),
                         super::LoginResponse::Error(_, _)), "invitation was reusable");
        peer.command(&script, "setClientReady", vec![]);
        peer.until(&script, |p| p.methods.iter().any(|(name, args)| {
            if name != "updateArena" || args[0].as_i64() != Some(3) { return false; }
            let Value::String(StringValue::Raw(data)) = &args[1] else { return false; };
            matches!(wot_platform::client_formats::pickle::from_reader(flate2::read::ZlibDecoder::new(data.as_slice())),
                Ok(super::Pickle::Tuple(fields)) if fields.first() == Some(&super::Pickle::I64(2))
                    && fields.get(2) == Some(&super::Pickle::I64(2)))
        }));
        peer.until(&script, |p| p.methods.iter().any(|(name, args)| {
            if name != "updateArena" || args[0].as_i64() != Some(3) { return false; }
            let Value::String(StringValue::Raw(data)) = &args[1] else { return false; };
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
        driver.until(&script, |p| p.positions.contains_key(&controlled) && p.positions.contains_key(&own));
        let fitted = serde_json::from_value(battle["bots"][0]["loadout"].clone()).unwrap();
        let vehicle = garage.custom_battle_vehicle(&fitted, None).unwrap().unwrap();
        let selected = vehicle.ammunition.iter().find(|(_,count)| *count>0).unwrap().0;
        let stock_speed = vehicle.performance.gun.shell_ballistics[&selected].speed;
        let velocity_multiplier = battle["parameters"]["shell_velocity_multiplier"].as_f64().unwrap() as f32;
        let expected_launch_speed = stock_speed * velocity_multiplier;
        let start = driver.positions[&controlled];
        driver.cell_command(&script,"vehicle_moveWith", vec![Value::UInt8(1)]);
        driver.cell_command(&script,"vehicle_trackWorldPointWithGun",vec![Value::Vector3(glam::Vec3::splat(f32::NAN))]);
        driver.cell_command(&script,"vehicle_stopTrackingWithGun",vec![Value::Float32(0.05),Value::Float32(-0.01)]);
        peer.until(&script, |p| p.positions[&controlled].distance(start) > 0.2);
        driver.until(&script, |p| p.positions[&controlled].distance(start)>0.2);
        driver.cell_command(&script,"vehicle_moveWith",vec![Value::UInt8(0)]);
        driver.cell_command(&script, "vehicle_shoot",vec![]);
        for view in [&mut driver, &mut peer] {
            view.until(&script, |p| p.vehicle_methods.iter().any(|(entity,name,_)| {
                *entity == controlled && name == "showShooting"
            }));
            view.until(&script, |p| p.methods.iter().any(|(name,args)| {
                name == "showTracer" && args[0].as_i64()==Some(i64::from(controlled))
            }));
        }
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
        driver.cell_command(&script, "setServerMarker", vec![Value::UInt8(1)]);
        driver.until(&script, |p| !gun_markers(p, &script).is_empty());
        assert_eq!(driver.resets, 0);
        assert!(!driver.methods.iter().any(|(name, _)| name == "onRoundFinished"));
        let result_start = driver.methods.len();
        let _ = after_exit.send(());
        let opponent = runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(15), opposing_driver)
                .await.expect("native opponent did not finish").unwrap()
        });
        drop(opposition_stream);
        assert_eq!(u64::from(opponent.battle_id), battle_id);
        assert!(participants.iter().any(|seat| seat.id == opponent.bot_id && seat.team == 2));
        assert_team_one_victory(&mut driver, &script, result_start);
        assert!(super::messenger_flow::action(&driver, result_start, 23, 0).is_none());
        peer.enable_entities();
        peer.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut peer, &script);
        let (status, back_in_garage) = admin.asks(battle_options);
        assert_eq!(status, 200);
        assert!(back_in_garage["players"][0]["unavailable_reason"].is_null());
        assert_eq!(back_in_garage["players"][0]["vehicles"], options["players"][0]["vehicles"]);
        let (history, restored) = admin.asks(latest_battle);
        assert_eq!(history["total"], 2);
        let map = options["maps"].as_array().unwrap().iter().find(|map| map["id"] == arena).unwrap();
        assert_eq!(history["data"][0]["map_name"], map["name"]);
        assert_ne!(history["data"][0]["id"], history["data"][1]["id"]);
        assert_eq!(restored["players"][0]["name"], "Battle Commander");
        assert_eq!(restored["players"][0]["account_id"], account);
        assert_eq!(restored["players"][0]["loadout"]["ammunition"], json!([[custom_shell, 5]]));
        assert_eq!(restored["bots"][0]["connector_name"], "Scripted driver");
        assert_eq!(restored["bots"][2]["connector_name"], "Opposing driver");
        let definitions = options["parameters"].as_array().unwrap();
        assert_eq!(restored["parameters"].as_object().unwrap().len(), definitions.len());
        for definition in definitions {
            let key = definition["key"].as_str().unwrap();
            let expected = requested_parameters.get(key).unwrap_or(&definition["default"]);
            assert_eq!(restored["parameters"][key].as_f64(), expected.as_f64(), "{key}");
        }
        let owned_path = format!("/battles/players/{account}/vehicles/3");
        assert_eq!(visitor.asks(loadout_for(&owned_path)).0, 401);
        let (status, owned) = admin.asks(loadout_for(&owned_path));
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
        assert_eq!(admin.attempts_to(launch_battle(invalid)).0, 400);
        battle["parameters"].as_object_mut().unwrap().remove("spotting_system");
        battle["parameters"]["max_hp"] = json!(1);
        assert_eq!(visitor.asks(bot_connectors).0, 401);
        assert_eq!(admin.asks(bot_connectors).1, json!([]));
        battle["bots"][1]["behavior"] = json!("connector");
        battle["bots"][1]["connector_id"] = json!("invalid connector");
        assert_eq!(admin.attempts_to(launch_battle(battle.clone())).0, 400);
        battle["bots"][1]["connector_id"] = json!("0123456789abcdef0123456789abcdef");
        let (status, stale_connector) = admin.attempts_to(launch_battle(battle.clone()));
        assert_eq!(status, 409, "{stale_connector}");
        assert!(stale_connector["message"].as_str().unwrap().contains("Bot 2's connector is disconnected or at capacity"));
        let (grpc_commands, grpc, registration) = connect_bot(&runtime, bot_address, "QuickyBaby", None);

        assert_eq!(admin.asks(bot_connectors).1, json!([
            {"id": registration.session_id, "name": "QuickyBaby"},
        ]));
        battle["bots"][1]["connector_id"] = json!(registration.session_id);
        let stress_loadout = battle["bots"][0]["loadout"].clone();
        let declined = decline_invitation(&runtime, grpc_commands.clone(), grpc, std::convert::identity);
        let (status, error) = admin.attempts_to(launch_battle(battle.clone()));
        assert_eq!(status, 409, "{error}");
        assert!(error["message"].as_str().unwrap().contains("Bot 2 could not join the battle"));
        let (grpc, expired) = runtime.block_on(declined).unwrap();
        assert!(matches!(Peer::login(login, &expired.username, &expired.password, None),
                         super::LoginResponse::Error(_, _)), "cancelled credential was accepted");
        let remote = assigned_peer(&runtime, grpc);
        battle["parameters"]["results_seconds"]=json!(0);
        let mut rival = connect_driver("Opposing player", &interrupted_login);
        battle["bots"].as_array_mut().unwrap().pop();
        battle["players"].as_array_mut().unwrap().push(json!({
            "account_id": interrupted_account, "team": 2, "inventory_id": 1,
        }));
        let (status, owned_battle) = admin.attempts_to(launch_battle(battle));
        assert_eq!(status, 200, "{owned_battle}");
        rival.until(&script, |p| p.resets == 1);
        rival.enable_entities();
        rival.until(&script, |p| p.vehicles_info.is_some());
        rival.command(&script, "setClientReady", vec![]);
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
        assert_eq!(public["compDescr"], Value::String(StringValue::Raw(styled_descriptor)));
        let Value::String(StringValue::String(outfit)) = &public["outfit"] else {
            panic!("expected the saved style descriptor");
        };
        assert_eq!(outfit.as_bytes(), &[4, 16, 111]);
        assert_eq!(public["maxHealth"].as_i64(), Some(i64::from(i16::MAX)));
        assert_eq!(health, Some(i64::from(i16::MAX)));
        peer.until(&script, |p| p.arena_tick.is_some() && p.vehicle_position_frames.len() == 3);
        let (mut ally, _, management) = runtime.block_on(remote).unwrap();
        ally.until(&script, |p| p.vehicles_info.is_some());
        assert_eq!(ally.entered_arena,peer.entered_arena);
        assert_eq!(u64::from(ally.cell.as_ref().unwrap().space_id),owned_battle["battle_id"].as_u64().unwrap());
        ally.command(&script,"setClientReady",vec![]);
        peer.command(&script,"setClientReady",vec![]);
        ally.cell_command(&script,"setServerMarker",vec![Value::UInt8(1)]);
        ally.until(&script, |p| !gun_markers(p,&script).is_empty() && p.vehicle_position_frames.len()==3);
        assert_eq!(ally.vehicle_position_frames.keys().collect::<Vec<_>>(), peer.vehicle_position_frames.keys().collect::<Vec<_>>());
        let participants = roster(&script, &ally);
        assert_names(&participants, &[
            ("Battle Commander", 1), ("Interrupted Driver", 2),
            ("Stationary 1", 1), ("QuickyBaby 2", 1),
        ]);
        assert_eq!(roster(&script, &peer), participants);
        assert_eq!(roster(&script, &rival), participants);
        let hidden = participants.iter().find(|seat| seat.team == 2).unwrap().id;
        assert!(!ally.positions.contains_key(&hidden));
        let counts = peer.observe_consecutive_arena_ticks(&script, 5).vehicles;
        assert_eq!(counts.len(), 3);
        for (id, count) in counts {
            assert_eq!(peer.vehicle_position_frames[&id] - count, 5);
        }
        let mut guest = connect_driver("Guest", &guest_login);
        let (stall_commands, stalled, stall_registration) = connect_bot(&runtime, bot_address, "Slow reader", Some(1024));
        let stalled=assigned_peer(&runtime,stalled);
        let (status, parallel) = admin.attempts_to(launch_battle(json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [{"account_id": guest_account, "team": 1, "inventory_id": 1}],
            "parameters": {"results_seconds": 0},
            "bots": [{"team": 2, "behavior": "connector", "connector_id": stall_registration.session_id,
                      "loadout": stress_loadout}],
        })));
        assert_eq!(status, 200, "{parallel}");
        let (mut stalled,_,slow_management)=runtime.block_on(stalled).unwrap();
        stalled.until(&script, |p|p.vehicles_info.is_some());
        assert_ne!(stalled.entered_arena,peer.entered_arena);
        stalled.command(&script,"setClientReady",vec![]);
        guest.until(&script, |p| p.resets == 1);
        guest.enable_entities();
        guest.until(&script, |p| p.arena_roster.is_some());
        assert_eq!(guest.friendly_fire, Some(false));
        assert_eq!(guest.global_chat_enabled, Some(true));
        assert_eq!(guest.auto_flip, Some(true));
        guest.command(&script,"setClientReady",vec![]);
        metrics.assert_sessions(3, 3, 2, true);

        let observe_updates = |peer: &mut Peer, frames| {
            let baseline = peer.vehicle_position_frames[&styled_vehicle];
            let start = std::time::Instant::now();
            peer.until(&script, |peer| peer.vehicle_position_frames[&styled_vehicle] >= baseline + frames);
            start.elapsed()
        };
        let drain = std::time::Instant::now();
        peer.until(&script, |_| drain.elapsed() >= std::time::Duration::from_millis(300));
        let metrics_start = metrics.battle_tick_totals();
        let normal_updates = observe_updates(&mut peer, 20);
        let metrics_normal = metrics.battle_tick_totals();
        let flood_script=ScriptDispatch::new(wot_platform::mercury::script::load(&resources).unwrap());
        let flood = runtime.spawn_blocking(move || {
            for _ in 0..85 {
                for _ in 0..12 {
                    stalled.cell_command(&flood_script, "vehicle_stopTrackingWithGun",vec![Value::Float32(0.2), Value::Float32(-0.05)]);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            stalled.disconnect();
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
        runtime.block_on(flood).unwrap();
        drop((stall_commands,slow_management));
        guest.command(&script, "leaveArena", vec![]);
        guest.until(&script, |p| p.resets == 2);
        guest.enable_entities();
        guest.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut guest, &script);
        peer.command(&script, "leaveArena", vec![]);
        peer.until(&script, |p| p.resets == 4);
        let ally_vehicle = ally.cell.as_ref().unwrap().vehicle_id;
        let parked_at = ally.positions[&ally_vehicle];
        ally.cell_command(&script, "vehicle_moveWith", vec![Value::UInt8(1)]);
        ally.until(&script, |p| p.positions.get(&ally_vehicle).is_some_and(|pos| pos.distance(parked_at) > 0.2));
        assert_eq!(ally.resets, 0);
        let result_start = ally.methods.len();
        rival.command(&script, "leaveArena", vec![]);
        rival.until(&script, |p| p.resets == 2);
        rival.disconnect();
        assert_team_one_victory(&mut ally, &script, result_start);
        drop((grpc_commands,management));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while admin.asks(bot_connectors).1 != json!([]) {
            assert!(std::time::Instant::now() < deadline, "connector remained listed");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        peer.enable_entities();
        peer.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut peer, &script);
        let (status, unchanged) = admin.asks(loadout_for(&owned_path));
        assert_eq!(status, 200, "{unchanged}");
        assert_eq!(unchanged["current"], owned["current"]);
        peer.command(&script, "doCmdIntArr", vec![
            Value::Int16(683),
            Value::Int16(105),
            Value::Seq([1, -1, -1, 0, 1].into_iter().map(Value::Int32).collect()),
        ]);
        peer.until(&script, |p| p.responses.contains(&(683, 0)));
        let (status, after_crew_change) = admin.asks(battle_options);
        assert_eq!(status, 200);
        let vehicles = after_crew_change["players"][0]["vehicles"].as_array().unwrap();
        assert_eq!(vehicles.iter().find(|vehicle| vehicle["id"] == 1).unwrap()["unavailable_reason"], "Crew incomplete");
        metrics.assert_snapshot(2, 0, true);

        let mut teammate = connect_driver("Teammate", &teammate_login);
        let chat_starts = [peer.methods.len(), teammate.methods.len(), guest.methods.len()];
        let (status, launched) = admin.attempts_to(launch_battle(json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [
                {"account_id": account, "team": 1, "tactical_unit": 1, "inventory_id": 3},
                {"account_id": guest_account, "team": 2, "tactical_unit": 1, "inventory_id": 1},
                {"account_id": teammate_account, "team": 1, "tactical_unit": 1, "inventory_id": 1},
            ],
            "bots": [],
            "parameters": {"results_seconds": 0, "countdown_seconds": 0, "global_chat_enabled": 0},
        })));
        assert_eq!(status, 200, "{launched}");
        assert_eq!(launched["players_handed_off"], 3);
        for (client, reset) in [(&mut peer, 5), (&mut guest, 3), (&mut teammate, 1)] {
            client.until(&script, |p| p.resets == reset);
            client.enable_entities();
            client.until(&script, |p| p.arena_roster.is_some());
        }
        let host_avatar = peer.player_entity_id;
        let teammate_avatar = teammate.player_entity_id;
        let results_arena = peer.entered_arena.unwrap().0;
        peer.clear_resource(100);
        teammate.clear_resource(100);
        super::battle_chat_flow::allied_and_unit(
            &mut peer, &mut teammate, &mut guest, &script, teammate_account, chat_starts,
        );
        guest.command(&script, "leaveArena", vec![]);
        guest.until(&script, |p| p.resets == 4);
        peer.until(&script, |p| p.resets == 6);
        teammate.until(&script, |p| p.resets == 2);
        super::battle_results_flow::admin_training_reports(&peer, &teammate, results_arena, account, teammate_account);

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
            let (_, choices) = admin.asks(bot_connectors);
            if let Some(choice) = choices.as_array().unwrap().iter().find(|choice| choice["name"] == "QuickyBaby") {
                break choice["id"].clone();
            }
            assert!(std::time::Instant::now() < deadline && connector.running(), "QuickyBaby failed to register");
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        let mut traced_peer = connect_driver("Traced player", &traced_login);
        let (status, traced) = admin.attempts_to(launch_battle(json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [{"account_id": traced_player, "team": 1, "inventory_id": 1}],
            "bots": [
                {"team": 1, "behavior": "connector", "connector_id": connector_id, "loadout": {"vehicle": bot}},
                {"team": 1, "behavior": "connector", "connector_id": connector_id, "loadout": {"vehicle": bot}},
                {"team": 2, "behavior": "connector", "connector_id": connector_id, "loadout": {"vehicle": bot}}
            ],
            "parameters": {"countdown_seconds": 0, "results_seconds": 0},
        })));
        assert_eq!(status, 200, "{traced}");
        traced_peer.until(&script, |p| p.resets == 1);
        traced_peer.enable_entities();
        traced_peer.until(&script, |p| p.arena_roster.is_some());
        traced_peer.command(&script, "setClientReady", vec![]);
        let own = traced_peer.cell.as_ref().unwrap().vehicle_id;
        let mut seats = roster(&script, &traced_peer);
        assert_names(&seats, &[
            ("Traced Command Driver", 1), ("QuickyBaby 1", 1),
            ("QuickyBaby 2", 1), ("QuickyBaby 3", 2),
        ]);
        seats.retain(|seat| seat.id != own);
        let expected_peers: Vec<_> = seats.iter().map(|seat| {
            let peers = seats.iter().filter(|other| other.team == seat.team && other.id != seat.id).count();
            (seat.id, u32::try_from(peers).unwrap())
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
        let mut interrupted = connect_driver("Interrupted player", &interrupted_login);
        let pair_settings = || json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [
                {"account_id": interrupted_account, "team": 1, "inventory_id": 1},
                {"account_id": traced_player, "team": 1, "inventory_id": 1}
            ],
            "bots": [{"team": 2, "loadout": {"vehicle": bot}}],
            "parameters": {"countdown_seconds": 0, "results_seconds": 0},
        });
        let (projecting, resume) = telemetry_capture::pause_next_transition(
            "accounts.admin_battle_vehicle", Some(interrupted_account),
        );
        std::thread::scope(|scope| {
            let launch = scope.spawn(|| admin.attempts_to(launch_battle(pair_settings())));
            projecting.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            // The unrelated garage must finish a fresh request while projection is still paused.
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
        let updated = equipment_flow::full_cache(&mut interrupted, &script);
        assert_eq!(super::dict(&updated, "intUserSettings"), wot_platform::pickle!({12: 22}));
        let (preparing, resume) = telemetry_capture::pause_admin_preparation();
        std::thread::scope(|scope| {
            let launch = scope.spawn(|| admin.attempts_to(launch_battle(pair_settings())));
            if preparing.recv_timeout(std::time::Duration::from_secs(10)).is_err() {
                drop(resume);
                panic!("Launch did not reach arena preparation: {:?}", launch.join().unwrap());
            }
            let replacement = connect_driver("Replacement session", &interrupted_login);
            drop(resume);
            let (status, rejected) = launch.join().unwrap();
            assert_eq!(status, 409, "{rejected}");
            assert_eq!(replacement.resets, 0);
            interrupted = replacement;
        });
        handoff_disconnects.disconnect_next(interrupted_account);
        let (status, partial) = admin.attempts_to(launch_battle(pair_settings()));
        assert_eq!(status, 200, "{partial}");
        assert_eq!(partial["players_handed_off"], 1);
        assert_eq!(partial["history_saved"], true);
        traced_peer.until(&script, |p| p.resets == 3);
        traced_peer.enable_entities();
        traced_peer.until(&script, |p| p.arena_roster.is_some());
        assert_eq!(interrupted.resets, 0);
        traced_peer.command(&script, "leaveArena", vec![]);
        traced_peer.until(&script, |p| p.resets == 4);
        let mut recovered = connect_driver("Recovered player", &interrupted_login);
        let (_, restored) = admin.asks(latest_battle);
        assert_eq!(restored["players"].as_array().unwrap().len(), 2);
        assert_eq!(restored["players"][0]["name"], "Interrupted Driver");
        assert_eq!(restored["players"][1]["name"], "Traced Command Driver");

        runtime.block_on(history_pool.close());
        let (status, observer_battle) = admin.attempts_to(launch_battle(json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [{"account_id": interrupted_account, "team": 1, "inventory_id": null}],
            "bots": [
                {"team": 1, "loadout": {"vehicle": bot}},
                {"team": 1, "loadout": {"vehicle": bot}},
                {"team": 2, "loadout": {"vehicle": bot}}
            ],
            "parameters": {"countdown_seconds": 0}
        })));
        assert_eq!(status, 200, "{observer_battle}");
        assert_eq!(observer_battle["history_saved"], false);
        assert_eq!(observer_battle["players_handed_off"], 1);
        recovered.until(&script, |p| p.resets == 1);
        recovered.enable_entities();
        recovered.until(&script, |p| p.arena_roster.is_some());
        let observer_id = observer_battle["battle_id"].as_u64().unwrap();
        assert_eq!(recovered.entered_arena.unwrap().1, arena);
        assert_eq!(u64::from(recovered.cell.as_ref().unwrap().space_id), observer_id);
        let seats = roster(&script, &recovered);
        assert_names(&seats, &[
            ("Interrupted Driver", 1), ("Stationary 1", 1),
            ("Stationary 2", 1), ("Stationary 3", 2),
        ]);
        let allies: Vec<_> = seats.iter()
            .filter(|seat| seat.team == 1 && seat.id != recovered.cell.as_ref().unwrap().vehicle_id)
            .map(|seat| seat.id).collect();
        exercise_spectator_viewpoints(&mut recovered, &script, &allies);
        recovered.command(&script, "leaveArena", vec![]);
        recovered.until(&script, |p| p.resets == 2);
        recovered.enable_entities();
        recovered.until(&script, |p| p.created && p.shown);
        equipment_flow::full_cache(&mut recovered, &script);
        handoff_disconnects.disconnect_next(interrupted_account);
        let (status, failure) = admin.attempts_to(launch_battle(json!({
            "arena_type": arena, "duration_seconds": 300,
            "players": [{"account_id": interrupted_account, "team": 1, "inventory_id": 1}],
            "bots": [{"team": 2, "loadout": {"vehicle": bot}}],
        })));
        assert_eq!(status, 500, "{failure}");
        assert_eq!(failure["message"], "The arena could not be prepared.");

        let reconnect = |username: &str| connect_driver("Returning player", username);
        let _traced = reconnect(&traced_login);
        let _interrupted = reconnect(&interrupted_login);
        peer.disconnect();
        let mut host = reconnect(&guest_login);
        let mut guest = reconnect(&teammate_login);
        assert_stopped_worker_releases_launches(
            |method, body| admin.asks(|dashboard| dashboard.request(method, "/battles", body)),
            [traced_player, interrupted_account], arena, bot,
            |interrupt| super::training_room_flow::assert_worker_stop_releases_round(
                &mut host, &mut guest, &script, || interrupt.send(()).unwrap()
            ),
        );

        (launched["battle_id"].as_u64().unwrap(), host_avatar, teammate_avatar, connector_spans, expected_launch_speed, (battle_id, driver_avatar, player_avatar, opponent), parameter_count, bot_only_id, observer_id)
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
            .ammunition,
        styled_ammo
    );

    let spans = finished_launch_traces(exporter, account, observer_id).await;
    for (request, operation, outcome, deliveries) in [
        (7261, "battles.messenger", "broadcast", 3),
        (7262, "battles.messenger", "broadcast", 3),
        (7263, "battles.tactical_ping", "delivered", 3),
        (7264, "battles.tactical_ping", "delivered", 3),
        (7265, "battles.messenger", "global_chat_disabled", 1),
        (7266, "battles.messenger", "broadcast", 2),
    ] {
        super::battle_chat_flow::assert_trace(&spans, request, operation, outcome, deliveries);
    }
    assert_bot_only_launch_traces(&spans, bot_only_id);
    assert_battle_history_traces(&spans, account, observer_id);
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
    let failed_launch = parent_span(&spans, zero);
    assert_eq!(failed_launch.name, "admin.start_battle");
    assert_eq!(
        get(failed_launch, "output.outcome").as_deref(),
        Some("preparation_failed")
    );
    let failed_http = parent_span(&spans, failed_launch);
    assert_eq!(failed_http.name, "admin.http.request");
    assert_eq!(
        get(failed_http, "http.response.status_code").as_deref(),
        Some("500")
    );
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
        .find(|span| {
            span.name == "player_sessions.admin_battle_options"
                && span.span_context.trace_id()
                    == opentelemetry::trace::TraceId::from_hex("29c2a78c107b11efaef448210f071ee0")
                        .unwrap()
        })
        .expect("dashboard battle options trace");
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
    let (battle, driver_avatar, player_avatar, opponent) = controlled_seat;
    assert_season_confirmation(&spans, battle);
    let native_session = spans
        .iter()
        .find(|span| {
            span.name == "client.session"
                && get(span, "input.native_stream").as_deref() == Some("true")
                && get(span, "input.battle.id") == Some(battle.to_string())
                && get(span, "input.entity_id") == Some(opponent.bot_id.to_string())
        })
        .expect("native client session");
    assert_eq!(
        get(native_session, "output.outcome").as_deref(),
        Some("finished")
    );
    for stage in ["login_app", "base_app"] {
        let handshake = spans
            .iter()
            .find(|s| {
                s.name == "client.handshake"
                    && s.parent_span_id == native_session.span_context.span_id()
                    && s.span_context.trace_id() == native_session.span_context.trace_id()
                    && get(s, "input.stage").as_deref() == Some(stage)
            })
            .unwrap();
        assert_eq!(
            get(handshake, "output.outcome").as_deref(),
            Some("accepted")
        );
        assert_eq!(
            get(handshake, "server.address").as_deref(),
            Some("127.0.0.1")
        );
    }
    for (method, outcome, request) in [
        ("ackPhysicsCorrection", "sent", None),
        ("vehicle_changeSetting", "sent", None),
        ("setSendKillCamSimulationData", "sent", None),
        ("doCmdInt2", "sent", Some("7268")),
        ("doCmdInt2", "sent", Some("7269")),
        ("bundle", "sent", None),
        ("bundle", "payload_too_large", None),
        (
            "messenger_onActionByClient_chat2",
            "payload_too_large",
            Some("7267"),
        ),
        ("messenger_onActionByClient_chat2", "sent", Some("7266")),
        ("leaveArena", "sent", None),
    ] {
        let command = spans
            .iter()
            .find(|span| {
                span.name == "client.command"
                    && span.parent_span_id == native_session.parent_span_id
                    && span.span_context.trace_id() == native_session.span_context.trace_id()
                    && get(span, "input.method").as_deref() == Some(method)
                    && get(span, "output.outcome").as_deref() == Some(outcome)
                    && get(span, "input.request_id").as_deref() == request
                    && get(span, "input.entity_id") == Some(opponent.bot_id.to_string())
            })
            .unwrap_or_else(|| panic!("missing native command {method}"));
        assert_eq!(get(command, "output.outcome").as_deref(), Some(outcome));
        if method == "doCmdInt2" {
            assert_eq!(get(command, "input.command_id").as_deref(), Some("121"));
            assert_eq!(
                get(command, "input.season").as_deref(),
                Some(if request == Some("7268") { "1" } else { "2" })
            );
            assert!(get(command, "input.vehicle_type_id").is_some());
        }
        if method == "setSendKillCamSimulationData" {
            assert_eq!(
                get(command, "input.kill_cam.enabled").as_deref(),
                Some("true")
            );
        }
        if method == "messenger_onActionByClient_chat2" {
            assert_eq!(
                get(command, "input.messenger.action").as_deref(),
                Some("22")
            );
            assert!(
                command
                    .attributes
                    .iter()
                    .all(|a| !a.value.to_string().contains("Defending the base"))
            );
        }
        if method == "bundle" {
            assert_eq!(get(command, "input.command.count").as_deref(), Some("2"));
            let sent = outcome == "sent";
            assert_eq!(
                get(command, "input.reliable").as_deref(),
                Some(if sent { "true" } else { "false" })
            );
            let children = if sent {
                [("sendToCell", "encoded"), ("setServerMarker", "encoded")]
            } else {
                [
                    ("leaveArena", "encoded"),
                    ("nrlMsgToCell", "payload_too_large"),
                ]
            };
            for (index, (name, state)) in children.into_iter().enumerate() {
                assert!(
                    spans.iter().any(|child| {
                        child.name == "client.command.encode"
                            && child.parent_span_id == command.span_context.span_id()
                            && child.span_context.trace_id() == command.span_context.trace_id()
                            && get(child, "input.command.index") == Some(index.to_string())
                            && get(child, "input.method").as_deref() == Some(name)
                            && get(child, "output.outcome").as_deref() == Some(state)
                    }),
                    "missing bundle member {name}"
                );
            }
        }
        if method == "vehicle_changeSetting" {
            assert_eq!(get(command, "input.vehicle.setting").as_deref(), Some("2"));
        }
    }
    let player_shot_control = spans
        .iter()
        .find(|span| {
            span.name == "battles.control"
                && get(span, "input.battle.id") == Some(battle.to_string())
                && get(span, "input.entity_id") == Some(player_avatar.to_string())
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
    let control = |method: &str| {
        spans
            .iter()
            .find(|span| {
                span.name == "battles.control"
                    && get(span, "input.battle.id") == Some(battle.to_string())
                    && get(span, "input.entity_id") == Some(driver_avatar.to_string())
                    && get(span, "rpc.method").as_deref() == Some(method)
                    && spans.iter().any(|input| {
                        input.name == "game.cell_command"
                            && input.span_context.span_id() == span.parent_span_id
                    })
            })
            .unwrap_or_else(|| panic!("no native {method} for {driver_avatar}"))
    };
    let fire = control("vehicle_shoot");
    let shot = spans
        .iter()
        .find(|span| {
            span.name == "battles.shot" && span.parent_span_id == fire.span_context.span_id()
        })
        .unwrap();
    assert_eq!(
        get(shot, "input.shell.velocity_mps")
            .unwrap()
            .parse::<f32>()
            .unwrap(),
        expected_launch_speed
    );
    assert!(spans.iter().any(|span| span.name == "mercury.response"
        && span.parent_span_id == shot.span_context.span_id()
        && get(span, "rpc.method").as_deref() == Some("showTracer")
        && get(span, "output.delivery").as_deref() == Some("sent")));
    assert_eq!(
        get(control("vehicle_trackWorldPointWithGun"), "output.outcome").as_deref(),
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
            && get(span, "input.bots.connector_count").is_none()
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
    assert!(
        spans
            .iter()
            .any(|span| span.name == "player_sessions.bot.assign"
                && span.parent_span_id == owned_launch.span_context.span_id()
                && get(span, "input.bot.slot").as_deref() == Some("2")
                && get(span, "input.remote").as_deref() == Some("true")
                && get(span, "output.outcome").as_deref() == Some("invited"))
    );
    assert!(
        spans
            .iter()
            .any(|span| span.name == "player_sessions.bot.register"
                && span.parent_span_id == SpanId::from_hex("3a70f170c9056666").unwrap()
                && get(span, "output.outcome").as_deref() == Some("registered"))
    );
    assert!(spans.iter().any(|span| span.name == "game.authenticate"
        && get(span, "outcome").as_deref() == Some("temporary_admission")));
    assert!(
        spans
            .iter()
            .any(|span| span.name == "player_sessions.return_from_battle"
                && get(span, "output.outcome").as_deref() == Some("temporary_closed"))
    );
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

fn decline_invitation<T: Send + 'static>(
    runtime: &tokio::runtime::Handle,
    reports: tokio::sync::mpsc::Sender<bot_api::ClientMessage>,
    mut stream: tonic::Streaming<bot_api::ServerMessage>,
    before_failure: impl FnOnce(bot_api::Connect) -> T + Send + 'static,
) -> tokio::task::JoinHandle<(tonic::Streaming<bot_api::ServerMessage>, T)> {
    runtime.spawn(async move {
        let Some(GrpcEvent::Connect(invite)) = stream.message().await.unwrap().unwrap().message
        else {
            panic!("expected login invitation")
        };
        let assignment_id = invite.assignment_id.clone();
        let result = tokio::task::spawn_blocking(move || before_failure(invite))
            .await
            .unwrap();
        reports
            .send(bot_api::ClientMessage {
                message: Some(client_message::Message::ConnectFailed(
                    bot_api::ConnectFailed {
                        assignment_id: assignment_id.clone(),
                    },
                )),
            })
            .await
            .unwrap();
        let response = tokio::time::timeout(std::time::Duration::from_secs(5), stream.message())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Some(GrpcEvent::Cancel(cancel)) = response.message else {
            panic!("expected cancellation")
        };
        assert_eq!(cancel.assignment_id, assignment_id);
        (stream, result)
    })
}

#[tracing::instrument(target = "wot_client", name = "test.native_opponent", skip_all,
    fields(ddd.bounded_context.name = "bot_controller"))]
async fn native_opponent(
    client: wot_client::Client,
    mut stream: tonic::Streaming<bot_api::ServerMessage>,
    mut after_exit: tokio::sync::oneshot::Receiver<()>,
) -> wot_client::Seat {
    use wot_client::{
        Action, ArenaSeason, ChatChannel, EngineElement, Message, MethodCall, NativeElement,
        NrlChange,
    };
    let Some(GrpcEvent::Connect(invite)) = stream.message().await.unwrap().unwrap().message else {
        panic!("expected login invitation")
    };
    assert!(invite.public_key_der.is_empty());
    let login = wot_client::Login {
        address: invite.login_address.parse().unwrap(),
        username: invite.username,
        password: invite.password,
        public_key: None,
    };
    let (_stop, cancel) = tokio::sync::watch::channel(false);
    let (events, mut incoming) = tokio::sync::mpsc::channel(32);
    let (commands, actions) = tokio::sync::mpsc::channel(6);
    let session = client.run_native(login, cancel, events, actions);
    let pilot = async {
        const TEXT: &str = "Defending the base";
        let send = |action| {
            commands
                .try_send((tracing::Span::current(), action))
                .unwrap()
        };
        let mut started = None;
        let mut avatar = None;
        let mut preference_received = false;
        let mut season_replies = Vec::new();
        let mut avatar_cell = None;
        let mut info_received = false;
        let mut sent = false;
        let mut marker = false;
        let mut accepted = false;
        let mut echoed = false;
        let mut leaving = false;
        loop {
            let bundle = tokio::select! {
                result = &mut after_exit, if preference_received && season_replies.len() == 2 && !sent => {
                    result.unwrap();
                    assert_eq!(season_replies, [(7268, -2), (7269, 0)]);
                    assert!(info_received);
                    assert_eq!(avatar_cell, started.map(|seat: wot_client::Seat| seat.bot_id));
                    send(Action::Engine(EngineElement::AckPhysicsCorrection));
                    send(Action::bundle(vec![
                        Action::Leave,
                        Action::Engine(EngineElement::NrlMsgToCell(vec![0; 65536])),
                    ], false).unwrap());
                    send(Action::set_autorotation(true));
                    send(Action::bundle(vec![
                        Action::Engine(EngineElement::SendToCell),
                        Action::ServerMarker(true),
                    ], true).unwrap());
                    send(Action::chat(ChatChannel::Team, 7267, "x".repeat(2049)));
                    send(Action::chat(ChatChannel::Team, 7266, TEXT));
                    sent = true;
                    continue;
                }
                next = incoming.recv() => next?,
            };
            assert!(bundle.packets().any(|bytes| !bytes.is_empty()));
            for message in &bundle.observations {
                if let Message::BattleStarted(battle) = message {
                    let state = battle.state.as_ref().unwrap();
                    let vehicle_type_id = state
                        .roster
                        .iter()
                        .find(|row| row.vehicle == bundle.seat.bot_id && row.team == 2)
                        .and_then(|row| row.vehicle_type_id)
                        .expect("driver's native roster entry");
                    assert!(started.replace(bundle.seat).is_none());
                    send(Action::KillCamSimulationData(true));
                    for (request, season) in
                        [(7268, ArenaSeason::Winter), (7269, ArenaSeason::Summer)]
                    {
                        send(Action::ConfirmVehicleSeason {
                            request,
                            vehicle_type_id,
                            season,
                        });
                    }
                }
            }
            for event in &bundle.nrl {
                if let NrlChange::Property {
                    entity,
                    component,
                    name,
                    value: Value::Dict(data),
                    ..
                } = &event.change
                    && component.as_ref() == "GunMarkerComponent"
                    && name.as_ref() == "gunMarker"
                {
                    assert!(sent);
                    assert_eq!(*entity, bundle.seat.bot_id);
                    assert!(
                        matches!(data["shotVector"], Value::Vector3(v) if v.is_finite() && v.length() > 0.0)
                    );
                    assert!(matches!(
                        bundle.elements[event.element_index],
                        NativeElement::ApplyNrlUpdate
                    ));
                    marker = true;
                }
            }
            for element in &bundle.elements {
                match element {
                    NativeElement::CreateBasePlayer(base) => avatar = Some(base.entity_id),
                    NativeElement::EntityProperty {
                        entity_id,
                        property,
                    } if property.name.as_ref() == "shouldSendKillcamSimulationData" => {
                        assert_eq!(Some(*entity_id), avatar);
                        assert_eq!(property.value, Value::UInt8(1));
                        preference_received = true;
                    }
                    NativeElement::EntityMethod {
                        entity_id,
                        call: MethodCall::Known { name, args, .. },
                    } if name.as_ref() == "onCmdResponse" => {
                        assert_eq!(Some(*entity_id), avatar);
                        let [
                            Value::Int16(request),
                            Value::Int16(result),
                            Value::String(_),
                        ] = args.as_slice()
                        else {
                            panic!("unexpected Avatar.onCmdResponse arguments");
                        };
                        season_replies.push((*request, *result));
                    }
                    NativeElement::CreateCellPlayer {
                        player,
                        properties: Value::Dict(fields),
                        ..
                    } => {
                        assert_eq!(fields["team"], Value::UInt8(2));
                        assert_eq!(
                            fields["playerVehicleID"].as_i64(),
                            Some(i64::from(player.vehicle_id))
                        );
                        avatar_cell = Some(player.vehicle_id);
                    }
                    NativeElement::CreateArenaEntity { properties, .. }
                        if properties.len() == 1 && properties[0].name.as_ref() == "avatarID" =>
                    {
                        info_received = true;
                    }
                    NativeElement::EntityMethod {
                        call: MethodCall::Known { name, args, .. },
                        ..
                    } if name.as_ref() == "messenger_onActionByServer_chat2" => {
                        match args.as_slice() {
                            [Value::Int16(0), Value::UInt16(7266), _] => accepted = true,
                            [Value::Int16(23), Value::UInt16(0), Value::Dict(data)] => {
                                assert_eq!(
                                    data["int64Arg1"],
                                    Value::Int64(i64::from(bundle.seat.bot_id))
                                );
                                assert_eq!(
                                    data["strArg1"],
                                    Value::String(StringValue::String(TEXT.into()))
                                );
                                echoed = true;
                            }
                            _ => {}
                        }
                    }
                    NativeElement::ResetEntities(reset) => {
                        assert!(leaving && !reset.keep_player_on_base);
                        return started;
                    }
                    _ => {}
                }
            }
            if marker && accepted && echoed && !leaving {
                send(Action::Leave);
                leaving = true;
            }
        }
    };
    let (result, seat) = tokio::join!(session, pilot);
    result.unwrap();
    seat.expect("native client closed without a reset")
}

fn assert_team_one_victory(peer: &mut Peer, script: &ScriptDispatch, since: usize) {
    peer.until(script, |p| p.resets == 1);
    let mut messages = peer.methods[since..].iter();
    let (_, outcome) = messages
        .find(|(name, _)| name == "onRoundFinished")
        .expect("surviving driver must receive the result before the arena reset");
    assert_eq!(outcome, &[Value::Int8(1), Value::UInt8(1)]);
    assert!(messages.any(|(name, args)| {
        let [Value::UInt8(3), Value::String(StringValue::Raw(data))] = &args[..] else {
            return false;
        };
        name == "updateArena"
            && matches!(
                wot_platform::client_formats::pickle::from_reader(flate2::read::ZlibDecoder::new(data.as_slice())),
                Ok(super::Pickle::Tuple(fields)) if fields.first() == Some(&super::Pickle::I64(4))
                    && fields.last() == Some(&wot_platform::pickle!((1, 1)))
            )
    }), "result must be followed by the finished arena period");
}

fn assigned_peer(
    runtime: &tokio::runtime::Handle,
    mut stream: tonic::Streaming<bot_api::ServerMessage>,
) -> tokio::task::JoinHandle<(
    Peer,
    bot_api::Connect,
    tonic::Streaming<bot_api::ServerMessage>,
)> {
    runtime.spawn(async move {
        let Some(GrpcEvent::Connect(invite)) = stream.message().await.unwrap().unwrap().message
        else {
            panic!("expected login invitation")
        };
        let peer = tokio::task::spawn_blocking(move || {
            let mut peer = Peer::new(None);
            let super::LoginResponse::Success(success) = peer.authenticate(
                invite.login_address.parse().unwrap(),
                &invite.username,
                &invite.password,
            ) else {
                panic!("temporary login failed")
            };
            peer.handoff(success);
            (peer, invite)
        })
        .await
        .unwrap();
        (peer.0, peer.1, stream)
    })
}

#[derive(Debug, PartialEq)]
struct RosterSeat {
    id: u32,
    team: u8,
    name: String,
}

fn assert_names(seats: &[RosterSeat], expected: &[(&str, u8)]) {
    let names = seats
        .iter()
        .map(|seat| (seat.name.as_str(), seat.team))
        .collect::<Vec<_>>();
    assert_eq!(names, expected);
}

fn roster(script: &ScriptDispatch, peer: &Peer) -> Vec<RosterSeat> {
    use wot_platform::mercury::net::codec::Codec;
    let schema = script.entity_from_name("AvatarVehiclesInfo").unwrap().1;
    let children = schema.properties.len() + schema.client_methods.len() + 1;
    let node = peer.vehicles_info.as_ref().unwrap();
    let mut properties = &node[19 + children + children.div_ceil(8)..];
    let ty = &schema
        .properties
        .iter()
        .find(|p| p.name.as_ref() == "vehiclesInfo")
        .unwrap()
        .ty;
    let Value::Seq(rows) = Value::read(&mut properties, ty).unwrap() else {
        panic!("expected roster")
    };
    let mut ids = std::collections::BTreeSet::new();
    let seats = rows
        .into_iter()
        .map(|row| {
            let Value::Dict(row) = row else {
                panic!("expected vehicle")
            };
            let id = row["accountDBID"].as_i64().unwrap();
            assert!(id > 0 && ids.insert(id));
            assert_eq!(row["fakeName"], row["name"]);
            let Value::String(StringValue::String(name)) = &row["name"] else {
                panic!("expected roster name")
            };
            let Value::String(StringValue::String(value)) = &row["avatarSessionID"] else {
                panic!("missing session")
            };
            assert!(!value.is_empty());
            RosterSeat {
                id: u32::try_from(row["vehicleID"].as_i64().unwrap()).unwrap(),
                team: u8::try_from(row["team"].as_i64().unwrap()).unwrap(),
                name: name.clone(),
            }
        })
        .collect::<Vec<_>>();
    let own = peer.cell.as_ref().unwrap().vehicle_id;
    let seat = seats.iter().find(|seat| seat.id == own).unwrap();
    assert_eq!(peer.avatar_name.as_ref(), Some(&seat.name));
    seats
}

#[test]
fn wildcard_management_listener_registers_a_plain_http_connector() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let registry = wot_player_sessions::contract::BotConnectors::default();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("0.0.0.0:0"))
        .unwrap();
    let address =
        std::net::SocketAddr::from(([127, 0, 0, 1], listener.local_addr().unwrap().port()));
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    let server = runtime.spawn(registry.clone().serve(listener, shutdown));
    let (sender, stream, registered) = connect_bot(runtime.handle(), address, "HTTP driver", None);
    assert_eq!(registered.session_id.len(), 32);
    assert!(
        registry
            .choices()
            .iter()
            .any(|choice| choice.name == "HTTP driver")
    );
    drop((sender, stream));
    stop.send(true).unwrap();
    runtime.block_on(server).unwrap().unwrap();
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
    let Some(GrpcEvent::Registered(registered)) =
        runtime.block_on(grpc.message()).unwrap().unwrap().message
    else {
        panic!("expected registration")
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
