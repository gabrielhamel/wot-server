use super::{
    Peer, Pickle, ScriptDispatch, Value,
    messenger_flow::{action, send_action, wait_action},
};
use opentelemetry_sdk::trace::SpanData;
use wot_platform::mercury::script::StringValue;

const INIT_BATTLE: i16 = 19;
const SEND_BATTLE: i16 = 22;
const BATTLE_MESSAGE: i16 = 23;
const HELP: i16 = 24;
const ATTENTION_TO_POSITION: i16 = 29;
const INIT_UNIT: i16 = 127;
const SEND_UNIT: i16 = 129;
const UNIT_MESSAGE: i16 = 130;

fn string(text: &str) -> Value {
    Value::String(StringValue::String(text.into()))
}

pub fn active(peer: &Peer, since: usize) -> bool {
    peer.methods[since..].iter().any(|(name, args)| {
        let [Value::UInt8(3), Value::String(StringValue::Raw(data))] = args.as_slice() else {
            return false;
        };
        name == "updateArena"
            && matches!(wot_platform::client_formats::pickle::from_reader(
            flate2::read::ZlibDecoder::new(data.as_slice())),
            Ok(Pickle::Tuple(fields)) if fields.first() == Some(&Pickle::I64(3)))
    })
}

pub fn training_global(host: &mut Peer, enemy: &mut Peer, script: &ScriptDispatch) {
    let (own, other) = (host.methods.len(), enemy.methods.len());
    let text = string("N. secteur, bonne partie à tous !");
    send_action(
        host,
        script,
        SEND_BATTLE,
        7251,
        [("int32Arg1", Value::Int32(1)), ("strArg1", text.clone())],
    );
    wait_action(host, script, own, 0, 7251);
    let vehicle = host.cell.as_ref().unwrap().vehicle_id;
    let sent = wait_action(host, script, own, BATTLE_MESSAGE, 0);
    let received = wait_action(enemy, script, other, BATTLE_MESSAGE, 0);
    assert_eq!(sent, received);
    assert_eq!(received["strArg1"], text);
    assert_eq!(received["int32Arg1"], Value::Int32(1));
    assert_eq!(received["int64Arg1"], Value::Int64(i64::from(vehicle)));
    send_action(
        enemy,
        script,
        SEND_UNIT,
        7252,
        [("strArg1", string("Private"))],
    );
    assert_eq!(
        wait_action(enemy, script, other, 1, 7252)["int32Arg1"],
        Value::Int32(7)
    );
}

pub fn allied_and_unit(
    host: &mut Peer,
    ally: &mut Peer,
    enemy: &mut Peer,
    script: &ScriptDispatch,
    ally_account: i64,
    starts: [usize; 3],
) {
    for (peer, start) in [
        (&mut *host, starts[0]),
        (&mut *ally, starts[1]),
        (&mut *enemy, starts[2]),
    ] {
        wait_action(peer, script, start, INIT_BATTLE, 0);
        let unit = wait_action(peer, script, start, INIT_UNIT, 0);
        assert_eq!(unit["int32Arg1"], Value::Int32(1));
        assert_eq!(peer.global_chat_enabled, Some(false));
        peer.command(script, "setClientReady", vec![]);
    }
    for (peer, start) in [
        (&mut *host, starts[0]),
        (&mut *ally, starts[1]),
        (&mut *enemy, starts[2]),
    ] {
        peer.until(script, |peer| active(peer, start));
    }
    let own = host.methods.len();
    let teammate = ally.methods.len();
    let opponent = enemy.methods.len();
    let vehicle = i64::from(host.cell.as_ref().unwrap().vehicle_id);
    let team_text = string("À gauche, équipe !");
    send_action(
        host,
        script,
        SEND_BATTLE,
        7261,
        [
            ("strArg1", team_text.clone()),
            ("int64Arg1", Value::Int64(-9)),
        ],
    );
    wait_action(host, script, own, 0, 7261);
    let echo = wait_action(host, script, own, BATTLE_MESSAGE, 0);
    let received = wait_action(ally, script, teammate, BATTLE_MESSAGE, 0);
    assert_eq!(echo, received);
    assert_eq!(received["strArg1"], team_text);
    assert_eq!(received["int64Arg1"], Value::Int64(vehicle));
    assert_eq!(received["int32Arg1"], Value::Int32(0));

    let unit_text = string("Rendez-vous au pont");
    send_action(
        ally,
        script,
        SEND_UNIT,
        7262,
        [
            ("strArg1", unit_text.clone()),
            ("strArg2", string("Forged commander")),
            ("int64Arg1", Value::Int64(-1)),
        ],
    );
    wait_action(ally, script, teammate, 0, 7262);
    let echo = wait_action(ally, script, teammate, UNIT_MESSAGE, 0);
    let received = wait_action(host, script, own, UNIT_MESSAGE, 0);
    assert_eq!(echo, received);
    assert_eq!(received["int64Arg1"], Value::Int64(ally_account));
    assert_eq!(received["strArg1"], unit_text);
    assert_eq!(received["strArg2"], string("Battle Teammate"));

    let position: Vec<_> = [10.5_f32, 4.25, 30.75]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    send_action(
        host,
        script,
        ATTENTION_TO_POSITION,
        7263,
        [("strArg2", Value::String(StringValue::Raw(position.clone())))],
    );
    wait_action(host, script, own, 0, 7263);
    let echo = wait_action(host, script, own, ATTENTION_TO_POSITION, 0);
    let received = wait_action(ally, script, teammate, ATTENTION_TO_POSITION, 0);
    assert_eq!(echo, received);
    assert_eq!(received["int64Arg1"], Value::Int64(vehicle));
    assert!(matches!(received["int32Arg1"], Value::Int32(id) if id >= 0));
    // Mercury strings can decode as UTF-8 even when they carry packed coordinates.
    let position_bytes = match &received["strArg2"] {
        Value::String(StringValue::String(text)) => text.as_bytes(),
        Value::String(StringValue::Raw(bytes)) => bytes,
        _ => panic!("expected a packed marker position"),
    };
    assert_eq!(position_bytes, position);

    send_action(ally, script, HELP, 7264, []);
    wait_action(ally, script, teammate, 0, 7264);
    let ally_vehicle = ally.cell.as_ref().unwrap().vehicle_id;
    let echo = wait_action(ally, script, teammate, HELP, 0);
    let received = wait_action(host, script, own, HELP, 0);
    assert_eq!(echo, received);
    assert_eq!(received["int64Arg1"], Value::Int64(i64::from(ally_vehicle)));

    send_action(
        enemy,
        script,
        SEND_BATTLE,
        7265,
        [
            ("int32Arg1", Value::Int32(1)),
            ("strArg1", string("Anyone there?")),
        ],
    );
    assert_eq!(
        wait_action(enemy, script, opponent, 1, 7265)["int32Arg1"],
        Value::Int32(7)
    );
    for private_action in [BATTLE_MESSAGE, UNIT_MESSAGE, ATTENTION_TO_POSITION, HELP] {
        assert!(action(enemy, opponent, private_action, 0).is_none());
    }
}

pub fn assert_trace(
    spans: &[SpanData],
    request: u16,
    operation: &str,
    outcome: &str,
    deliveries: usize,
) {
    let has = |span: &SpanData, key: &str, value: &str| {
        span.attributes
            .iter()
            .any(|field| field.key.as_str() == key && field.value.to_string() == value)
    };
    let decision = spans
        .iter()
        .find(|span| span.name == operation && has(span, "input.request_id", &request.to_string()))
        .unwrap_or_else(|| panic!("missing {operation} for messenger request {request}"));
    assert!(has(decision, "ddd.bounded_context.name", "battles"));
    assert!(
        has(decision, "output.outcome", outcome),
        "{request}: {:?}",
        decision.attributes
    );
    let same_trace =
        |span: &SpanData| span.span_context.trace_id() == decision.span_context.trace_id();
    assert!(spans.iter().any(|span| span.name == "game.command"
        && same_trace(span)
        && has(span, "input.request_id", &request.to_string())
        && has(span, "rpc.method", "messenger_onActionByClient_chat2")));
    if deliveries > 1 {
        assert!(has(
            decision,
            "output.recipients.count",
            &(deliveries - 1).to_string()
        ));
    }
    let responses: Vec<_> = spans
        .iter()
        .filter(|span| {
            span.name == "mercury.response"
                && same_trace(span)
                && has(span, "rpc.method", "messenger_onActionByServer_chat2")
                && has(span, "output.delivery", "sent")
        })
        .collect();
    assert_eq!(responses.len(), deliveries, "{request}: {responses:?}");
    assert!(
        responses
            .iter()
            .any(|span| has(span, "input.request_id", &request.to_string()))
    );
    assert!(
        responses
            .iter()
            .all(|response| response.parent_span_id == decision.span_context.span_id())
    );
}
