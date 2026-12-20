use super::{Dashboard, attribute, get, json, post, request};
use axum::http::header;
use hyper::service::Service;
use opentelemetry::trace::SpanId;
use opentelemetry_sdk::trace::SpanData;
use serde_json::json;
use wot_screenplay::Actor;

const SAVED: &str = "/battles/saved";
const HISTORY: &str = "/battles/history";

pub(super) async fn exercise(
    owner: &mut Actor<Dashboard<'_>>,
    returning_owner: &mut Actor<Dashboard<'_>>,
    other: &mut Actor<Dashboard<'_>>,
) -> String {
    let setup = json!({
        "arena_type": 65541,
        "duration_seconds": 900,
        "parameters": {"countdown_seconds": 7},
        "players": [{
            "account_id": 42, "team": 1, "name": "Absent host",
            "inventory_id": null, "unselected": true, "tactical_unit": 2
        }],
        "bots": [{
            "team": 2, "behavior": "connector", "connector_name": "Saved driver",
            "loadout": {"vehicle": 1, "ammunition": [[123, 6]]}
        }]
    });
    let save = |name: &str| json!({"name": name, "map_name": "Training grounds", "setup": setup});
    let draft = save("  Private draft  ").to_string();
    let mut unprotected = request("POST", SAVED, owner.ability().cookie, &draft);
    unprotected.headers_mut().remove("x-wot-admin");
    let denied = owner.ability().service.call(unprotected).await.unwrap();
    assert_eq!(denied.status(), 403);
    assert_eq!(
        owner
            .attempts_to_async(post(HISTORY, &draft))
            .await
            .status(),
        405
    );
    let mut forged = save("Forged");
    forged["admin_id"] = json!(2);
    assert_eq!(
        owner
            .attempts_to_async(post(SAVED, &forged.to_string()))
            .await
            .status(),
        422
    );
    let mut oversized = save("Too many entrants");
    oversized["setup"]["bots"] = json!(vec![&setup["bots"][0]; 30]);
    let mut invalid_duration = save("Invalid duration");
    invalid_duration["setup"]["duration_seconds"] = json!(1);
    let mut invalid_parameters = save("Invalid parameters");
    invalid_parameters["setup"]["parameters"]["countdown_seconds"] = json!(-1);
    let mut missing_connector = save("Missing connector");
    missing_connector["setup"]["bots"][0]["connector_name"] = json!(null);
    let mut invalid_bot = save("Invalid bot edits");
    invalid_bot["setup"]["bots"][0]["loadout"]["crew_perk_efficiency"] = json!([101]);
    let mut invalid_tank = save("Invalid tank edits");
    invalid_tank["setup"]["players"][0]["unselected"] = json!(false);
    invalid_tank["setup"]["players"][0]["inventory_id"] = json!(5);
    invalid_tank["setup"]["players"][0]["owned_overrides"] = json!({"vehicle": 2, "hit_points": 0});
    let mut repeated_player = save("Repeated player");
    repeated_player["setup"]["players"] = json!(vec![&setup["players"][0]; 2]);
    for rejected in [
        save(" "),
        save(&"a".repeat(129)),
        oversized,
        invalid_duration,
        invalid_parameters,
        missing_connector,
        invalid_bot,
        invalid_tank,
        repeated_player,
    ] {
        let response = owner
            .attempts_to_async(post(SAVED, &rejected.to_string()))
            .await;
        assert_eq!(response.status(), 400);
    }
    for path in ["/battles/saved?page=0", "/battles/history?page=invalid"] {
        assert_eq!(owner.asks_async(get(path)).await.status(), 400);
    }
    let duplicate = save("private DRAFT").to_string();
    let (a, b) = tokio::join!(
        owner.attempts_to_async(post(SAVED, &draft)),
        returning_owner.attempts_to_async(post(SAVED, &duplicate)),
    );
    let (created, conflict, name) = if a.status() == 201 {
        (a, b, "Private draft")
    } else {
        (b, a, "private DRAFT")
    };
    assert_eq!(created.status(), 201);
    assert_eq!(conflict.status(), 409);
    let id = json(created).await["id"].as_str().unwrap().to_owned();
    let path = format!("{SAVED}/{id}");
    let empty = json!({"data": [], "total": 0});
    assert_eq!(json(other.asks_async(get(SAVED)).await).await, empty);
    assert_eq!(other.asks_async(get(&path)).await.status(), 404);
    assert_eq!(
        other.attempts_to_async(post(SAVED, &draft)).await.status(),
        201
    );
    assert_eq!(json(owner.asks_async(get(HISTORY)).await).await, empty);
    assert_eq!(
        owner
            .asks_async(get(&format!("{HISTORY}/{id}")))
            .await
            .status(),
        404
    );
    for index in 1..=30 {
        let body = save(&format!("Setup {index}")).to_string();
        assert_eq!(
            owner.attempts_to_async(post(SAVED, &body)).await.status(),
            201
        );
    }
    let first = json(returning_owner.asks_async(get(SAVED)).await).await;
    assert_eq!(first["total"], 31);
    assert_eq!(first["data"].as_array().unwrap().len(), 30);
    assert_eq!(first["data"][0]["name"], "Setup 30");
    assert_eq!(first["data"][29]["name"], "Setup 1");
    let last = json(
        returning_owner
            .asks_async(get("/battles/saved?page=2"))
            .await,
    )
    .await;
    let timestamp = last["data"][0]["created_at"].as_u64().unwrap();
    assert!((1_000_000_000_000..10_000_000_000_000).contains(&timestamp));
    assert_eq!(
        last,
        json!({
            "data": [{"id": id, "name": name, "map_name": "Training grounds",
                      "player_count": 1, "bot_count": 1, "created_at": timestamp}],
            "total": 31
        })
    );
    let loaded = returning_owner.asks_async(get(&path)).await;
    assert_eq!(loaded.status(), 200);
    assert_eq!(loaded.headers()[header::CACHE_CONTROL], "no-store");
    let loaded = json(loaded).await;
    assert_eq!(loaded["players"], setup["players"]);
    assert_eq!(loaded["bots"][0]["connector_name"], "Saved driver");
    assert_eq!(
        loaded["bots"][0]["loadout"]["ammunition"],
        json!([[123, 6]])
    );
    assert_eq!(
        loaded["parameters"]["countdown_seconds"].as_f64(),
        Some(7.0)
    );
    assert!(loaded["parameters"]["load_timeout_seconds"].is_number());
    id
}

pub(super) fn verify_traces(spans: &[SpanData], owner: &str, other: &str, id: &str) {
    let check =
        |operation: &str, actor: &str, outcome: &str, status: &str, fields: &[(&str, &str)]| {
            let handler = spans
                .iter()
                .find(|span| {
                    span.name == operation
                        && attribute(span, "user.id").as_deref() == Some(actor)
                        && attribute(span, "output.outcome").as_deref() == Some(outcome)
                        && fields
                            .iter()
                            .all(|(key, value)| attribute(span, key).as_deref() == Some(*value))
                })
                .unwrap_or_else(|| panic!("Missing {operation} {outcome} for {actor}"));
            let root = spans
                .iter()
                .find(|span| {
                    span.name == "admin.http.request"
                        && span.span_context.span_id() == handler.parent_span_id
                })
                .unwrap();
            assert_eq!(
                root.parent_span_id,
                SpanId::from_hex("1234567890abcdef").unwrap()
            );
            assert_eq!(
                root.span_context.trace_id(),
                handler.span_context.trace_id()
            );
            assert_eq!(
                attribute(root, "http.response.status_code").as_deref(),
                Some(status)
            );
            assert_eq!(
                attribute(handler, "ddd.bounded_context.name").as_deref(),
                Some("player_administration")
            );
            let mut queries = spans.iter().filter(|span| {
                span.name == "postgresql.query"
                    && span.parent_span_id == handler.span_context.span_id()
            });
            if outcome == "invalid_setup" {
                assert!(queries.next().is_none());
                return;
            }
            let sql = if operation == "admin.save_battle_setup" {
                "INSERT"
            } else {
                "SELECT"
            };
            assert!(
                queries.any(|span| {
                    span.span_context.trace_id() == handler.span_context.trace_id()
                        && attribute(span, "ddd.bounded_context.name").as_deref()
                            == Some("player_administration")
                        && attribute(span, "db.operation.name").as_deref() == Some(sql)
                        && attribute(span, "db.query.text").is_some_and(|text| {
                            text.contains("player_administration.") && text.contains("$1")
                        })
                }),
                "Missing {sql} under {operation} {outcome}"
            );
        };
    check(
        "admin.save_battle_setup",
        owner,
        "saved",
        "201",
        &[
            ("input.arena_type_id", "65541"),
            ("input.players.count", "1"),
            ("input.bots.count", "1"),
            ("output.setup.id", id),
        ],
    );
    check("admin.save_battle_setup", owner, "conflict", "409", &[]);
    check(
        "admin.save_battle_setup",
        owner,
        "invalid_setup",
        "400",
        &[],
    );
    check(
        "admin.list_battle_setups",
        owner,
        "listed",
        "200",
        &[
            ("input.collection", "saved"),
            ("input.page", "2"),
            ("output.setups.count", "1"),
        ],
    );
    check(
        "admin.list_battle_setups",
        owner,
        "listed",
        "200",
        &[
            ("input.collection", "history"),
            ("input.page", "1"),
            ("output.setups.count", "0"),
        ],
    );
    let entry = [("input.collection", "saved"), ("input.setup.id", id)];
    check("admin.load_battle_setup", owner, "loaded", "200", &entry);
    check("admin.load_battle_setup", other, "not_found", "404", &entry);
}
