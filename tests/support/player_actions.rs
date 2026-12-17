use super::{Peer, Pickle, ScriptDispatch, Value, equipment_flow};
use std::net::SocketAddr;
use wot_platform::mercury::app::login::element::{LoginResponse, LoginSuccess};
use wot_screenplay::Actor;

pub fn player(name: &'static str) -> Actor<Peer> {
    Actor::named(name).who_can(Peer::new(None))
}

pub fn request_ticket(
    login: SocketAddr,
    username: &str,
    password: &str,
) -> impl FnOnce(&mut Peer) -> LoginSuccess {
    move |peer| {
        let LoginResponse::Success(ticket) = peer.authenticate(login, username, password) else {
            panic!("Expected a garage handoff ticket")
        };
        ticket
    }
}

pub fn enter_with(ticket: LoginSuccess, script: &ScriptDispatch) -> impl FnOnce(&mut Peer) {
    move |peer| {
        peer.handoff(ticket);
        peer.until(script, |session| session.created && session.shown);
    }
}

pub fn enter_garage(
    script: &ScriptDispatch,
    login: SocketAddr,
    username: &str,
    password: &str,
) -> impl FnOnce(&mut Peer) {
    move |peer| {
        let ticket = request_ticket(login, username, password)(peer);
        enter_with(ticket, script)(peer);
    }
}

pub fn sync_garage(script: &ScriptDispatch) -> impl FnOnce(&mut Peer) -> Pickle {
    move |peer| equipment_flow::full_cache(peer, script)
}

pub fn save_setting(
    script: &ScriptDispatch,
    request: i16,
    key: i32,
    value: i32,
) -> impl FnOnce(&mut Peer) {
    move |peer| {
        peer.command(
            script,
            "doCmdIntArr",
            vec![
                Value::Int16(request),
                Value::Int16(1600),
                Value::Seq(vec![Value::Int32(key), Value::Int32(value)]),
            ],
        )
    }
}

pub type GarageChange = fn(&mut Peer, &ScriptDispatch, &Pickle) -> Pickle;

pub fn update_garage(
    script: &ScriptDispatch,
    start: fn(&mut Peer, &ScriptDispatch) -> Pickle,
    changes: &[GarageChange],
) -> impl FnOnce(&mut Peer) -> Pickle {
    move |peer| {
        let mut cache = start(peer, script);
        for change in changes {
            cache = change(peer, script, &cache);
        }
        cache
    }
}

pub fn refresh_cache(script: &ScriptDispatch, request: u16) -> impl FnOnce(&mut Peer) -> Pickle {
    move |peer| equipment_flow::sync(peer, script, request)
}
