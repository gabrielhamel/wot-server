use super::{
    Peer, Pickle, ScriptDispatch, Value, ammunition_flow::pickle_value, dict,
    player_actions::refresh_cache,
};
use opentelemetry_sdk::trace::SpanData;
use std::{collections::BTreeSet, time::Duration};
use wot_platform::mercury::script::StringValue;
use wot_resources::script::{BattleResultLayout, ResultRow};
use wot_screenplay::Actor;

const HISTORY_REQUEST: i64 = (1 << 40) + 42;
const REPEAT_HISTORY: i64 = HISTORY_REQUEST + 1;

pub fn request_notifications(peer: &mut Peer, script: &ScriptDispatch, request: i64, channel: i32) {
    peer.command(
        script,
        "chatCommandFromClient",
        vec![
            Value::Int64(request),
            Value::UInt8(22),
            Value::Int32(channel),
            Value::Int64(0),
            Value::Int16(0),
            Value::String(StringValue::String(String::new())),
            Value::String(StringValue::String(String::new())),
        ],
    );
}

fn inflate(value: &Pickle) -> Pickle {
    let Pickle::Bytes(bytes) = value else {
        panic!("expected compressed result")
    };
    wot_platform::client_formats::pickle::from_reader(flate2::read::ZlibDecoder::new(
        bytes.as_slice(),
    ))
    .unwrap()
}

fn field<'a>(row: &'a Pickle, definition: &ResultRow, name: &str) -> &'a Pickle {
    let Pickle::List(fields) = row else {
        panic!("expected compact row")
    };
    assert_eq!(fields[0], Pickle::I64(i64::from(definition.checksum)));
    assert_eq!(fields.len(), definition.fields.len() + 1);
    let index = definition.fields.iter().position(|f| f == name).unwrap();
    &fields[index + 1]
}

fn integer(row: &Pickle, definition: &ResultRow, name: &str) -> i64 {
    let &Pickle::I64(value) = field(row, definition, name) else {
        panic!("non-integer {name}")
    };
    value
}

fn verify(
    report: &Pickle,
    arena: u64,
    layout: &BattleResultLayout,
    count: usize,
) -> (i64, i64, i64) {
    let Pickle::Tuple(compact) = report else {
        panic!("expected battle results tuple")
    };
    let [id, avatar, vehicle, shared] = compact.as_slice() else {
        panic!("expected four result fields")
    };
    assert_eq!(id, &Pickle::I64(arena as i64));
    let Pickle::Tuple(shared) = inflate(shared) else {
        panic!("expected shared results")
    };
    let [
        common,
        Pickle::Dict(players),
        Pickle::Dict(vehicles),
        Pickle::Dict(avatars),
    ] = shared.as_slice()
    else {
        panic!("missing public roster");
    };
    assert_eq!(players.len(), count);
    assert_eq!(vehicles.len(), count);
    assert_eq!(avatars.len(), count);
    assert_eq!(integer(common, &layout.common, "finishReason"), 1);
    assert_eq!(
        integer(common, &layout.common, "arenaCreateTime"),
        i64::from(arena as u32)
    );
    let random = count == 30;
    assert_eq!(
        integer(common, &layout.common, "bonusType"),
        if random { 1 } else { 2 }
    );
    if random {
        let view_ids: BTreeSet<_> = players
            .keys()
            .map(|id| {
                let Pickle::I64(id) = id else {
                    panic!("expected numeric player ID")
                };
                (*id as f64).to_bits()
            })
            .collect();
        assert_eq!(
            view_ids.len(),
            count,
            "roster IDs must stay distinct in Gameface"
        );
        let names: BTreeSet<_> = players
            .values()
            .map(|p| field(p, &layout.player, "name").clone())
            .collect();
        let mut expected = BTreeSet::from([
            Pickle::from("Matched Driver"),
            Pickle::from("Matched Opponent"),
        ]);
        expected
            .extend((1..=28).map(|id| Pickle::from(format!("Fixture Controller {id}").as_str())));
        assert_eq!(names, expected);
        for team in [1, 2] {
            assert_eq!(
                players
                    .values()
                    .filter(|row| integer(row, &layout.player, "team") == team)
                    .count(),
                15
            );
        }
    }
    let definition = if random {
        &layout.random.personal
    } else {
        &layout.training.personal
    };
    let own = inflate(avatar);
    let account = integer(&own, definition, "accountDBID");
    let team = integer(&own, definition, "team");
    assert_eq!(
        integer(&players[&Pickle::I64(account)], &layout.player, "team"),
        team
    );
    let Pickle::Dict(garage) = inflate(vehicle) else {
        panic!("missing private vehicle")
    };
    assert_eq!(garage.len(), 1);
    let own_vehicle = garage.values().next().unwrap();
    assert_eq!(
        integer(own_vehicle, &layout.personal_vehicle, "accountDBID"),
        account
    );
    let xp = integer(&own, definition, "xp");
    let credits = integer(&own, definition, "credits");
    assert_eq!(integer(own_vehicle, &layout.personal_vehicle, "xp"), xp);
    assert_eq!(
        integer(own_vehicle, &layout.personal_vehicle, "credits"),
        credits
    );
    if random {
        assert_eq!(
            integer(common, &layout.common, "winnerTeam") == team,
            xp > 0
        );
    }
    (account, xp, credits)
}

fn shared(report: &Pickle) -> &Pickle {
    let Pickle::Tuple(compact) = report else {
        panic!("missing compact report")
    };
    &compact[3]
}

pub fn admin_training_reports(host: &Peer, ally: &Peer, arena: u64, account: i64, teammate: i64) {
    let layout = super::player_fixture::server_operator()
        .asks(|server| server.resources().battle_result_layout().unwrap());
    let first = host.resource(100);
    let second = ally.resource(100);
    assert_eq!(shared(&first), shared(&second));
    assert_eq!(verify(&first, arena, &layout, 3), (account, 0, 0));
    assert_eq!(verify(&second, arena, &layout, 3), (teammate, 0, 0));
}

fn command(peer: &mut Peer, script: &ScriptDispatch, request: i16, command: i16, arena: i64) {
    peer.command(
        script,
        "doCmdInt3",
        vec![
            Value::Int16(request),
            Value::Int16(command),
            Value::Int64(arena),
            Value::Int64(0),
            Value::Int64(0),
        ],
    );
}

fn fetch(peer: &mut Peer, script: &ScriptDispatch, arena: u64) -> Pickle {
    command(peer, script, 6301, 1500, arena as i64);
    peer.until(script, |p| p.responses.iter().any(|&(id, _)| id == 6301));
    assert!(peer.responses.contains(&(6301, 1)));
    peer.until(script, |p| p.has_resource(6301));
    let report = peer.resource(6301);
    command(peer, script, 202, 1501, arena as i64);
    report
}

pub fn training_reports(
    script: &ScriptDispatch,
    host: &mut Peer,
    guest: &mut Peer,
    arena: u64,
    native: Pickle,
    visitor: i64,
) {
    let layout = super::player_fixture::server_operator()
        .asks(|server| server.resources().battle_result_layout().unwrap());
    assert_eq!(native, fetch(host, script, arena));
    let (host_id, xp, credits) = verify(&native, arena, &layout, 2);
    assert_eq!((xp, credits), (0, 0));
    let departed = fetch(guest, script, arena);
    assert_eq!(shared(&native), shared(&departed));
    let (guest_id, xp, credits) = verify(&departed, arena, &layout, 2);
    assert_ne!(guest_id, host_id);
    assert_ne!(visitor, guest_id);
    assert_eq!((xp, credits), (0, 0));
}

pub fn finish_random(
    script: &ScriptDispatch,
    layout: &BattleResultLayout,
    winner: &mut Actor<Peer>,
    opponent: &mut Actor<Peer>,
    account: i64,
    other: i64,
) -> Pickle {
    let arena = winner.asks(|p| p.entered_arena.unwrap().0);
    let await_combat = |peer: &mut Peer| {
        peer.until_with_timeout(
            script,
            Duration::from_secs(50),
            |peer| super::battle_chat_flow::active(peer, 0),
            |_| " awaiting combat".into(),
        )
    };
    std::thread::scope(|scope| {
        scope.spawn(|| opponent.attempts_to(await_combat));
        winner.attempts_to(await_combat);
    });
    opponent.attempts_to(|p| p.command(script, "leaveArena", vec![]));
    let delivered = winner.attempts_to(|p| {
        p.until(script, |s| s.has_resource(100));
        assert_eq!(p.resets, 1);
        p.command(script, "confirmBattleResultsReceiving", vec![]);
        p.resource(100)
    });
    let (id, xp, credits) = verify(&delivered, arena, layout, 30);
    assert_eq!(id, account);
    assert!(xp > 0 && credits > 0);
    for driver in [&mut *opponent, &mut *winner] {
        driver.attempts_to(|p| {
            p.until(script, |s| s.resets == 2);
            p.enable_entities();
            p.until(script, |s| s.created && s.shown);
        });
    }
    let cache = winner.attempts_to(refresh_cache(script, 6300));
    let stats = dict(&cache, "stats");
    assert_eq!(dict(&stats, "credits"), Pickle::I64(100_000_000 + credits));
    assert!(matches!(dict(&stats, "freeXP"), Pickle::I64(amount) if amount > 0));
    winner.attempts_to(|p| {
        request_notifications(p, script, 41, 1);
        request_notifications(p, script, HISTORY_REQUEST, 0);
        p.until(script, |s| {
            s.methods.iter().any(|(name, _)| name == "onChatAction")
        });
        let (_, args) = p
            .methods
            .iter()
            .find(|(name, _)| name == "onChatAction")
            .unwrap();
        let Value::Dict(action) = &args[0] else {
            panic!("missing battle notification")
        };
        assert_eq!(action["requestID"], Value::Int64(HISTORY_REQUEST));
        assert_eq!(action["action"], Value::UInt8(22));
        assert_eq!(action["actionResponse"], Value::UInt8(0));
        assert_eq!(action["channel"], Value::Int32(0));
        let notification = pickle_value(&action["data"]);
        assert_eq!(dict(&notification, "user_id"), Pickle::I64(account));
        assert_eq!(dict(&notification, "type"), Pickle::I64(2));
        let result = dict(&notification, "data");
        assert_eq!(dict(&result, "arenaUniqueID"), Pickle::I64(arena as i64));
        assert_eq!(dict(&result, "xp"), Pickle::I64(xp));
        request_notifications(p, script, REPEAT_HISTORY, 0);
        wait_for_history_before_acknowledgement(REPEAT_HISTORY);
        command(p, script, 6302, 1500, 1);
        p.until(script, |s| s.responses.contains(&(6302, -1)));
        assert_eq!(
            p.methods
                .iter()
                .filter(|(name, _)| name == "onChatAction")
                .count(),
            1
        );
        assert_eq!(fetch(p, script, arena), delivered);
    });
    let left = opponent.attempts_to(|p| fetch(p, script, arena));
    assert_eq!(shared(&left), shared(&delivered));
    assert_eq!(verify(&left, arena, layout, 30), (other, 0, 0));
    let after = winner.attempts_to(refresh_cache(script, 6303));
    assert_eq!(dict(&cache, "rev"), dict(&after, "rev"));
    winner.attempts_to(Peer::disconnect);
    after
}

pub fn check_reconnect(driver: &mut Actor<Peer>, script: &ScriptDispatch, previous: &Pickle) {
    let current = driver.attempts_to(refresh_cache(script, 6304));
    for key in ["rev", "inventory", "stats"] {
        assert_eq!(
            dict(&current, key),
            dict(previous, key),
            "saved {key} after battle"
        );
    }
}

fn has(span: &SpanData, key: &str, value: &str) -> bool {
    span.attributes
        .iter()
        .any(|f| f.key.as_str() == key && f.value.to_string() == value)
}

fn wait_for_history_before_acknowledgement(request: i64) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let id = request.to_string();
    loop {
        let spans = super::telemetry_capture::exporter()
            .get_finished_spans()
            .unwrap();
        if spans.iter().any(|span| {
            span.name == "player_sessions.request_battle_report"
                && has(span, "input.request_id", &id)
        }) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "service history request {id} did not complete"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn assert_traces(spans: &[SpanData], account: i64) {
    let child = |parent: &SpanData, name: &str| {
        spans
            .iter()
            .find(|s| {
                s.name == name
                    && s.parent_span_id == parent.span_context.span_id()
                    && s.span_context.trace_id() == parent.span_context.trace_id()
            })
            .unwrap_or_else(|| panic!("missing {name} below {}", parent.name))
    };
    let prepare = spans
        .iter()
        .find(|s| {
            s.name == "player_sessions.prepare_battle_report"
                && has(s, "user.id", &account.to_string())
                && has(s, "output.outcome", "streamed")
        })
        .unwrap();
    let publish = spans
        .iter()
        .find(|s| {
            s.name == "battles.publish_results"
                && s.span_context.trace_id() == prepare.span_context.trace_id()
        })
        .unwrap();
    assert!(has(publish, "input.players.count", "30") && has(publish, "output.outcome", "queued"));
    let queue = child(publish, "player_sessions.queue_battle_results");
    assert_eq!(prepare.parent_span_id, queue.span_context.span_id());
    let settle = child(prepare, "accounts.battle.settle");
    assert!(has(settle, "output.outcome", "committed"));
    child(settle, "accounts.battle.apply");
    child(settle, "accounts.postgres.save_battle");
    child(settle, "player_sessions.encode_battle_results");
    child(prepare, "player_sessions.avatar_report");
    for (request, outcome) in [
        (40, "empty"),
        (41, "invalid_report_request"),
        (HISTORY_REQUEST, "notified"),
        (REPEAT_HISTORY, "unchanged"),
    ] {
        let id = request.to_string();
        let root = spans
            .iter()
            .find(|s| {
                s.name == "game.command"
                    && has(s, "user.id", &account.to_string())
                    && has(s, "rpc.method", "chatCommandFromClient")
                    && has(s, "input.command_id", "22")
                    && has(s, "input.request_id", &id)
            })
            .expect("missing service-channel command");
        let command = child(root, "player_sessions.commands.command");
        assert!(has(command, "input.command_id", "22") && has(command, "input.request_id", &id));
        if outcome == "invalid_report_request" {
            assert!(has(command, "output.outcome", outcome));
            assert!(
                !spans
                    .iter()
                    .any(|s| s.parent_span_id == command.span_context.span_id())
            );
            continue;
        }
        let read = child(command, "player_sessions.request_battle_report");
        let count = if outcome == "empty" { "0" } else { "1" };
        assert!(has(read, "input.request_id", &id) && has(read, "output.outcome", outcome));
        let sent = if outcome == "notified" { "1" } else { "0" };
        assert!(has(read, "output.notifications.count", sent));
        let unread = child(read, "accounts.battle.unread");
        assert!(has(unread, "user.id", &account.to_string()) && has(unread, "output.count", count));
        child(unread, "postgresql.query");
        if outcome == "unchanged" {
            let duplicate = child(read, "player_sessions.notify_battle_result");
            assert!(has(duplicate, "output.delivery", "duplicate"));
        }
        if sent == "0" {
            assert!(!spans.iter().any(|s| s.name == "mercury.response"
                && s.span_context.trace_id() == root.span_context.trace_id()));
            continue;
        }
        let notify = child(read, "player_sessions.notify_battle_result");
        assert!(has(notify, "input.request_id", &id) && has(notify, "output.delivery", "sent"));
        let response = child(notify, "mercury.response");
        assert!(has(response, "rpc.method", "onChatAction"));
        assert!(has(response, "input.request_id", &id) && has(response, "input.action", "22"));
        assert!(has(response, "output.delivery", "sent"));
    }
    for (request, outcome) in [("6301", "streamed"), ("6302", "missing")] {
        let root = spans
            .iter()
            .find(|s| {
                s.name == "game.command"
                    && has(s, "user.id", &account.to_string())
                    && has(s, "input.command_id", "1500")
                    && has(s, "input.request_id", request)
            })
            .unwrap();
        let read = child(
            child(root, "player_sessions.commands.command"),
            "player_sessions.request_battle_report",
        );
        assert!(has(read, "output.outcome", outcome));
        child(read, "accounts.battle.report");
        if outcome == "streamed" {
            child(read, "mercury.response.resource");
        } else {
            child(read, "mercury.response");
        }
    }
}
