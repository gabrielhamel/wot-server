use super::{Peer, ScriptDispatch, Value};
use std::collections::BTreeMap;
use wot_platform::mercury::script::StringValue;

pub type Args = BTreeMap<std::sync::Arc<str>, Value>;
const SERVER_METHOD: &str = "messenger_onActionByServer_chat2";

pub fn send_action<const N: usize>(
    peer: &mut Peer,
    script: &ScriptDispatch,
    action: i16,
    request: u16,
    fields: [(&str, Value); N],
) {
    let empty = Value::String(StringValue::String(String::new()));
    let mut args = Args::from([
        ("int32Arg1".into(), Value::Int32(0)),
        ("int64Arg1".into(), Value::Int64(0)),
        ("floatArg1".into(), Value::Float64(0.0)),
        ("strArg1".into(), empty.clone()),
        ("strArg2".into(), empty),
        ("int8Arg1".into(), Value::Int8(0)),
    ]);
    args.extend(fields.into_iter().map(|(key, value)| (key.into(), value)));
    peer.command(
        script,
        "messenger_onActionByClient_chat2",
        vec![
            Value::Int16(action),
            Value::UInt16(request),
            Value::Dict(args),
        ],
    );
}

pub fn wait_action<'a>(
    peer: &'a mut Peer,
    script: &ScriptDispatch,
    since: usize,
    id: i16,
    request: u16,
) -> &'a Args {
    peer.until_with_diagnostics(
        script,
        |peer| action(peer, since, id, request).is_some(),
        |peer| {
            format!(
                " waiting for messenger action {id} request {request}, received {:?}",
                peer.methods[since..]
                    .iter()
                    .filter(|(name, _)| name == SERVER_METHOD)
                    .map(|(_, args)| &args[..2])
                    .collect::<Vec<_>>()
            )
        },
    );
    action(peer, since, id, request).unwrap()
}

pub fn action(peer: &Peer, since: usize, id: i16, request: u16) -> Option<&Args> {
    peer.methods[since..]
        .iter()
        .find_map(|(method, args)| match args.as_slice() {
            [
                Value::Int16(action),
                Value::UInt16(correlation),
                Value::Dict(data),
            ] if method == SERVER_METHOD && *action == id && *correlation == request => Some(data),
            _ => None,
        })
}
