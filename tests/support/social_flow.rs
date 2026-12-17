use crate::garage_peer::Peer;
use std::collections::BTreeMap;
use wot_platform::client_formats::pickle;
use wot_platform::mercury::app::dispatch::ScriptDispatch;
use wot_platform::mercury::script::{PythonValue, StringValue, Value};
use wot_screenplay::Actor;

use std::sync::{Arc, Mutex};
use wot_accounts::contract::{DirectoryLookup, PlayerDirectory};

pub struct RosterReadFailure {
    directory: Arc<dyn PlayerDirectory>,
    fail_next: Mutex<Option<Vec<i64>>>,
}

impl RosterReadFailure {
    pub fn fail_next_lookup(&self, ids: &[i64]) {
        *self.fail_next.lock().unwrap() = Some(ids.to_vec());
    }

    pub fn new(directory: Arc<dyn PlayerDirectory>) -> Arc<Self> {
        Arc::new(Self {
            directory,
            fail_next: Mutex::new(None),
        })
    }
}

impl PlayerDirectory for RosterReadFailure {
    fn find<'a>(&'a self, ids: &'a [i64]) -> DirectoryLookup<'a> {
        if self
            .fail_next
            .lock()
            .unwrap()
            .take_if(|pending| pending.as_slice() == ids)
            .is_some()
        {
            return Box::pin(async { anyhow::bail!("Injected roster directory failure") });
        }
        self.directory.find(ids)
    }

    fn search<'a>(&'a self, prefix: &'a str, ids: Option<&'a [i64]>) -> DirectoryLookup<'a> {
        self.directory.search(prefix, ids)
    }
}

fn text(s: &str) -> Value {
    Value::String(StringValue::String(s.into()))
}
fn chat(
    peer: &mut Peer,
    script: &ScriptDispatch,
    request: i64,
    command: u8,
    channel: u32,
    target: i64,
    message: &str,
) {
    peer.command(
        script,
        "chatCommandFromClient",
        vec![
            Value::Int64(request),
            Value::UInt8(command),
            Value::Int32(channel as i32),
            Value::Int64(target),
            Value::Int16(0),
            text(message),
            text(""),
        ],
    );
}
fn event(peer: &Peer, request: i64, action: i64) -> Option<&BTreeMap<std::sync::Arc<str>, Value>> {
    peer.methods
        .iter()
        .rev()
        .filter(|(name, _)| name.ends_with("onChatAction"))
        .find_map(|(_, args)| {
            let Value::Dict(data) = &args[0] else {
                return None;
            };
            (data["requestID"].as_i64() == Some(request) && data["action"].as_i64() == Some(action))
                .then_some(data)
        })
}
fn python(value: &Value) -> pickle::Value {
    match value {
        Value::Python(PythonValue::Decoded(v)) | Value::String(StringValue::Python(v)) => v.clone(),
        Value::Python(PythonValue::Raw(v)) | Value::String(StringValue::Raw(v)) => {
            pickle::from_bytes(v).unwrap()
        }
        _ => panic!("Expected Python value: {value:?}"),
    }
}
fn wait_event(peer: &mut Peer, script: &ScriptDispatch, request: i64, action: i64) {
    peer.until(script, |p| event(p, request, action).is_some());
    assert_eq!(
        event(peer, request, action).unwrap()["actionResponse"].as_i64(),
        Some(0),
        "request={request} action={action}"
    );
}
fn assert_no_room_events(peer: &mut Peer, script: &ScriptDispatch) {
    let stats = peer
        .methods
        .iter()
        .filter(|(name, _)| name.ends_with("receiveServerStats"))
        .count();
    peer.command(
        script,
        "doCmdInt3",
        vec![
            Value::Int16(2000),
            Value::Int16(501),
            Value::Int64(0),
            Value::Int64(0),
            Value::Int64(0),
        ],
    );
    peer.until(script, |p| {
        p.methods
            .iter()
            .filter(|(name, _)| name.ends_with("receiveServerStats"))
            .count()
            > stats
    });
    for (name, args) in &peer.methods {
        if !name.ends_with("onChatAction") {
            continue;
        }
        let Value::Dict(data) = &args[0] else {
            panic!()
        };
        assert!(
            !matches!(data["action"].as_i64(), Some(1 | 4 | 6 | 7 | 8)),
            "Unexpected remote room event: {data:?}"
        );
    }
}

fn pause() {
    std::thread::sleep(std::time::Duration::from_millis(120));
}

pub fn exercise(
    a: &mut Peer,
    b: &mut Peer,
    script: &ScriptDispatch,
    a_id: i64,
    b_id: i64,
    roster_failure: &RosterReadFailure,
) {
    for (peer, request) in [(&mut *a, 1001), (&mut *b, 1002)] {
        chat(peer, script, request, 9, 0, 0, "");
        wait_event(peer, script, request, 13);
    }
    pause();
    let search_args = Value::Dict(
        [
            ("int32Arg1".into(), Value::Int32(50)),
            ("int64Arg1".into(), Value::Int64(0)),
            ("floatArg1".into(), Value::Float64(0.0)),
            ("strArg1".into(), text("TestPlayerB")),
            ("strArg2".into(), text("")),
            ("int8Arg1".into(), Value::Int8(0)),
        ]
        .into(),
    );
    a.command(
        script,
        "messenger_onActionByClient_chat2",
        vec![Value::Int16(2), Value::UInt16(1003), search_args.clone()],
    );
    a.until(script, |p| {
        p.methods.iter().any(|(n, args)| {
            n.ends_with("messenger_onActionByServer_chat2") && args[1].as_i64() == Some(1003)
        })
    });
    let (_, args) = a
        .methods
        .iter()
        .find(|(n, args)| {
            n.ends_with("messenger_onActionByServer_chat2") && args[1].as_i64() == Some(1003)
        })
        .unwrap();
    assert_eq!(args[0].as_i64(), Some(0));
    let Value::Dict(data) = &args[2] else {
        panic!()
    };
    let pickle::Value::List(results) = python(&data["strArg1"]) else {
        panic!()
    };
    assert!(results.iter().any(|v| matches!(v,pickle::Value::Tuple(t) if t[0]==pickle::Value::Bytes(b"TestPlayerB".to_vec()) && t[1]==pickle::Value::I64(b_id))));
    a.command(
        script,
        "messenger_onActionByClient_chat2",
        vec![Value::Int16(32767), Value::UInt16(1901), search_args],
    );
    a.until(script, |p| {
        p.methods.iter().any(|(name, args)| {
            name.ends_with("messenger_onActionByServer_chat2")
                && args[0].as_i64() == Some(1)
                && args[1].as_i64() == Some(1901)
                && matches!(&args[2], Value::Dict(data) if data["int32Arg1"].as_i64() == Some(7))
        })
    });
    chat(a, script, 1902, 255, 0, 0, "");
    a.until(script, |p| event(p, 1902, 20).is_some());
    assert_eq!(
        event(a, 1902, 20).unwrap()["actionResponse"].as_i64(),
        Some(32)
    );
    pause();
    roster_failure.fail_next_lookup(&[b_id]);
    chat(a, script, 1004, 3, 0, b_id, "ForgedName");
    wait_event(a, script, 1004, 15);
    let pickle::Value::Tuple(contact) = python(&event(a, 1004, 15).unwrap()["data"]) else {
        panic!()
    };
    assert_eq!(
        contact,
        vec![
            pickle::Value::I64(b_id),
            pickle::Value::Bytes(b"TestPlayerB".to_vec()),
            pickle::Value::I64(1)
        ]
    );
    chat(a, script, 1199, 10, 0, b_id, "");
    wait_presence(a, script, b_id, true);
    pause();
    chat(b, script, 1005, 3, 0, a_id, "TestPlayerA");
    wait_event(b, script, 1005, 15);
    pause();
    chat(a, script, 1006, 7, 0, b_id, "");
    wait_event(a, script, 1006, 7);
    assert_no_room_events(b, script);
    let room = event(a, 1006, 7).unwrap()["channel"].as_i64().unwrap() as u32;
    chat(a, script, 1100, 38, room, 0, "");
    wait_event(a, script, 1100, 8);
    assert_no_room_events(b, script);
    chat(a, script, 1101, 7, 0, b_id, "");
    wait_event(a, script, 1101, 7);
    assert_no_room_events(b, script);
    let reopened_room = event(a, 1101, 7).unwrap()["channel"].as_i64().unwrap() as u32;
    assert_ne!(
        reopened_room, room,
        "Unsent, closed conversations reclaim their room"
    );
    let room = reopened_room;
    chat(a, script, 1007, 39, room, 0, "Hello, tank commander! é");
    wait_event(a, script, 1007, 1);
    wait_event(b, script, 1007, 1);
    assert!(
        event(b, -1, 7).is_some(),
        "First message initializes recipient's channel"
    );
    assert_eq!(
        event(b, 1007, 1).unwrap()["originator"].as_i64(),
        Some(a_id)
    );
    assert_eq!(
        python(&event(b, 1007, 1).unwrap()["data"]),
        pickle::Value::Bytes("Hello, tank commander! é".as_bytes().to_vec())
    );
    pause();
    chat(b, script, 1008, 39, room, 0, "Hello back");
    wait_event(a, script, 1008, 1);
    wait_event(b, script, 1008, 1);
    chat(a, script, 1009, 36, room, 0, "");
    wait_event(a, script, 1009, 3);
    chat(a, script, 1010, 39, u32::MAX, 0, "forged room");
    a.until(script, |p| event(p, 1010, 1).is_some());
    assert_ne!(
        event(a, 1010, 1).unwrap()["actionResponse"].as_i64(),
        Some(0)
    );
    pause();
    chat(b, script, 1020, 4, 0, a_id, "TestPlayerA");
    wait_event(b, script, 1020, 14);
    std::thread::sleep(std::time::Duration::from_millis(510));
    chat(a, script, 1021, 39, room, 0, "blocked message");
    a.until(script, |p| event(p, 1021, 1).is_some());
    assert_eq!(
        event(a, 1021, 1).unwrap()["actionResponse"].as_i64(),
        Some(19)
    );
    pause();
    chat(b, script, 1022, 5, 0, a_id, "");
    wait_event(b, script, 1022, 17);
    pause();
    chat(b, script, 1023, 9, 0, 0, "");
    wait_event(b, script, 1023, 13);
    let pickle::Value::List(contacts) = python(&event(b, 1023, 13).unwrap()["data"]) else {
        panic!()
    };
    assert!(matches!(&contacts[0], pickle::Value::Tuple(t) if t[2] == pickle::Value::I64(2)));
    pause();
    chat(b, script, 1024, 6, 0, a_id, "");
    wait_event(b, script, 1024, 16);
    pause();
    chat(b, script, 1025, 3, 0, a_id, "");
    wait_event(b, script, 1025, 15);
    chat(a, script, 1026, 39, room, 0, &"x".repeat(2049));
    a.until(script, |p| event(p, 1026, 1).is_some());
    assert_eq!(
        event(a, 1026, 1).unwrap()["actionResponse"].as_i64(),
        Some(34)
    );
    std::thread::sleep(std::time::Duration::from_millis(510));
    chat(a, script, 1027, 39, room, 0, "Still serving valid messages");
    wait_event(a, script, 1027, 1);
    wait_event(b, script, 1027, 1);
    chat(b, script, 1028, 7, 0, a_id, "");
    wait_event(b, script, 1028, 7);
    a.methods.clear();
    assert_no_room_events(a, script);
    assert_eq!(
        event(b, 1028, 7).unwrap()["channel"].as_i64(),
        Some(i64::from(room))
    );
    a.methods
        .retain(|(name, _)| !name.ends_with("onChatAction"));
    b.methods
        .retain(|(name, _)| !name.ends_with("onChatAction"));
    chat(a, script, 1011, 38, room, 0, "");
    wait_event(a, script, 1011, 8);
    assert_no_room_events(b, script);
    std::thread::sleep(std::time::Duration::from_millis(510));
    chat(b, script, 1029, 39, room, 0, "Still open on this side");
    wait_event(b, script, 1029, 1);
    wait_event(a, script, 1029, 1);
    assert!(
        event(a, -1, 7).is_some(),
        "Incoming message reopens closed recipient"
    );
    assert!(!b.methods.iter().any(|(_, args)| matches!(args.first(), Some(Value::Dict(data)) if data.get("action").and_then(Value::as_i64) == Some(4))));
    pause();
    chat(a, script, 1012, 9, 0, 0, "");
    wait_event(a, script, 1012, 13);
    let pickle::Value::List(roster) = python(&event(a, 1012, 13).unwrap()["data"]) else {
        panic!()
    };
    assert_eq!(roster.len(), 1);
    pause();
    chat(a, script, 1013, 5, 0, b_id, "");
    wait_event(a, script, 1013, 17);
    pause();
    chat(a, script, 1014, 9, 0, 0, "");
    wait_event(a, script, 1014, 13);
    assert_eq!(
        python(&event(a, 1014, 13).unwrap()["data"]),
        pickle::Value::List(vec![])
    );
}

pub fn assert_roster_capacity(
    client: &mut Peer,
    script: &ScriptDispatch,
    pool: &sqlx::PgPool,
    owner: i64,
    peer: i64,
    other: i64,
) {
    let runtime = tokio::runtime::Handle::current();
    let first_fixture_id = i64::MAX - 298;
    let insert = "INSERT INTO social.social_contacts(owner_id, peer_id) SELECT $1, id FROM generate_series($2::bigint, $3::bigint) AS id";
    runtime
        .block_on(
            sqlx::query(insert)
                .bind(owner)
                .bind(first_fixture_id)
                .bind(i64::MAX)
                .execute(pool),
        )
        .unwrap();
    pause();
    chat(client, script, 1150, 3, 0, peer, "");
    wait_event(client, script, 1150, 15);
    pause();
    chat(client, script, 1151, 4, 0, other, "");
    client.until(script, |client| event(client, 1151, 14).is_some());
    assert_eq!(
        event(client, 1151, 14).unwrap()["actionResponse"].as_i64(),
        Some(9)
    );
    let count: i64 = runtime
        .block_on(
            sqlx::query_scalar("SELECT count(*) FROM social.social_contacts WHERE owner_id=$1")
                .bind(owner)
                .fetch_one(pool),
        )
        .unwrap();
    assert_eq!(count, 300);
    pause();
    chat(client, script, 1152, 5, 0, peer, "");
    wait_event(client, script, 1152, 17);
    runtime
        .block_on(
            sqlx::query("DELETE FROM social.social_contacts WHERE owner_id=$1 AND peer_id >= $2")
                .bind(owner)
                .bind(first_fixture_id)
                .execute(pool),
        )
        .unwrap();
}

pub fn open_private(peer: &mut Peer, script: &ScriptDispatch, request: i64, target: i64) -> u32 {
    chat(peer, script, request, 7, 0, target, "");
    wait_event(peer, script, request, 7);
    event(peer, request, 7).unwrap()["channel"]
        .as_i64()
        .unwrap()
        .try_into()
        .unwrap()
}

pub fn assert_blocked_private_chat(
    sender: &mut Peer,
    recipient: &mut Peer,
    script: &ScriptDispatch,
    room: u32,
    target: i64,
) {
    recipient.methods.clear();
    chat(sender, script, 1121, 7, 0, target, "");
    sender.until(script, |peer| event(peer, 1121, 18).is_some());
    assert_eq!(
        event(sender, 1121, 18).unwrap()["actionResponse"].as_i64(),
        Some(25)
    );

    chat(sender, script, 1122, 39, room, 0, "Private message");
    sender.until(script, |peer| event(peer, 1122, 1).is_some());
    assert_eq!(
        event(sender, 1122, 1).unwrap()["actionResponse"].as_i64(),
        Some(19)
    );
    chat(sender, script, 1124, 38, room, 0, "");
    wait_event(sender, script, 1124, 8);
    chat(sender, script, 1125, 37, room, 0, "");
    sender.until(script, |peer| event(peer, 1125, 7).is_some());
    assert_eq!(
        event(sender, 1125, 7).unwrap()["actionResponse"].as_i64(),
        Some(9)
    );
    assert_no_room_events(recipient, script);
}

pub fn wait_presence(peer: &mut Peer, script: &ScriptDispatch, id: i64, online: bool) {
    peer.methods.clear();
    peer.until(script, |peer| {
        peer.methods.iter().any(|(name, args)| {
            if !name.ends_with("onChatAction") {
                return false;
            }
            let Value::Dict(data) = &args[0] else {
                return false;
            };
            if data["action"].as_i64() != Some(19) {
                return false;
            }
            let pickle::Value::Dict(presence) = python(&data["data"]) else {
                return false;
            };
            presence.get(&pickle::Value::I64(id)) == Some(&pickle::Value::Bool(online))
        })
    });
}

async fn contact_accounts(pool: &sqlx::PgPool) -> (String, [i64; 2]) {
    let fixture = std::time::UNIX_EPOCH
        .elapsed()
        .unwrap()
        .as_nanos()
        .to_string();
    let players: Vec<i64> = sqlx::query_scalar(
        "INSERT INTO accounts.accounts(username, display_name, password_hash) VALUES ($1, $1, 'fixture'), ($2, $2, 'fixture') RETURNING id",
    )
    .bind(format!("contact_owner_{fixture}"))
    .bind(format!("contact_peer_{fixture}"))
    .fetch_all(pool).await.unwrap();
    (fixture, players.try_into().expect("Expected two accounts"))
}

struct Contacts<'a> {
    service: &'a wot_social::contract::SocialService,
    owner: i64,
}

fn edit_contact(
    peer: i64,
    change: wot_social::contract::ContactChange,
) -> impl AsyncFnOnce(&mut Contacts<'_>) -> wot_social::contract::ContactEdit {
    async move |contacts: &mut Contacts<'_>| {
        contacts
            .service
            .change(contacts.owner, peer, change)
            .await
            .unwrap()
    }
}

fn friendship(
    peer: i64,
    action: wot_social::contract::FriendshipAction,
) -> impl AsyncFnOnce(
    &mut Contacts<'_>,
) -> wot_social::contract::FriendshipChange<wot_social::contract::FriendshipRoster> {
    async move |contacts: &mut Contacts<'_>| {
        contacts
            .service
            .friendship(contacts.owner, peer, action)
            .await
            .unwrap()
    }
}

async fn roster(contacts: &Contacts<'_>) -> anyhow::Result<Vec<wot_social::contract::Contact>> {
    contacts.service.roster(contacts.owner).await
}

#[tokio::test]
#[ignore = "Requires WOT_TEST_DATABASE_URL with a migrated Social and Accounts database"]
async fn committed_contact_edit_survives_a_failed_roster_lookup() {
    use wot_social::contract::{ContactChange, ContactEdit, EditedContact, Player};

    let url = std::env::var("WOT_TEST_DATABASE_URL").unwrap();
    let pool = wot_server_runtime::test_support::connect_database(&url, 1)
        .await
        .unwrap();
    let (fixture, players) = contact_accounts(&pool).await;
    let [owner, peer] = &players;
    let directory = RosterReadFailure::new(wot_accounts::test_support::directory(pool.clone()));
    let social = wot_social::postgres::service(pool.clone(), directory.clone());
    let mut player = Actor::named("Contact owner").who_can(Contacts {
        service: &social,
        owner: *owner,
    });
    directory.fail_next_lookup(&[*peer]);
    let listed = EditedContact::Listed {
        player: Player {
            id: *peer,
            name: format!("contact_peer_{fixture}"),
        },
        ignored: false,
    };
    assert_eq!(
        player
            .attempts_to_async(edit_contact(*peer, ContactChange::Friend))
            .await,
        ContactEdit::Changed(listed.clone())
    );
    assert!(player.asks_async(roster).await.is_err());
    assert_eq!(
        player
            .attempts_to_async(edit_contact(*peer, ContactChange::Friend))
            .await,
        ContactEdit::Unchanged(listed)
    );
    assert_eq!(
        player
            .attempts_to_async(edit_contact(*peer, ContactChange::RemoveIgnored))
            .await,
        ContactEdit::Unchanged(EditedContact::Removal {
            peer: *peer,
            still_listed_as_friend: true
        })
    );
    assert_eq!(player.asks_async(roster).await.unwrap()[0].player.id, *peer);
    assert_eq!(
        player
            .attempts_to_async(edit_contact(*peer, ContactChange::RemoveFriend))
            .await,
        ContactEdit::Changed(EditedContact::Removal {
            peer: *peer,
            still_listed_as_friend: false
        })
    );
    sqlx::query("DELETE FROM accounts.accounts WHERE id=ANY($1)")
        .bind(players.as_slice())
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "Requires WOT_TEST_DATABASE_URL with a migrated Social and Accounts database"]
async fn friendship_acknowledgement_uses_the_committed_roster() {
    use wot_social::contract::{
        Friendship, FriendshipAction, FriendshipChange, FriendshipRoster, FriendshipStates,
    };

    let url = std::env::var("WOT_TEST_DATABASE_URL").unwrap();
    let pool = wot_server_runtime::test_support::connect_database(&url, 1)
        .await
        .unwrap();
    let (fixture, [requester, recipient]) = contact_accounts(&pool).await;
    let directory = RosterReadFailure::new(wot_accounts::test_support::directory(pool.clone()));
    let social = wot_social::postgres::service(pool.clone(), directory.clone());
    let mut sender = Actor::named("Friendship requester").who_can(Contacts {
        service: &social,
        owner: requester,
    });
    let mut receiver = Actor::named("Friendship recipient").who_can(Contacts {
        service: &social,
        owner: recipient,
    });
    sender
        .attempts_to_async(friendship(recipient, FriendshipAction::Request))
        .await
        .committed()
        .unwrap();

    directory.fail_next_lookup(&[requester]);
    let accepted = FriendshipRoster {
        states: FriendshipStates {
            owner: Some(Friendship::Accepted),
            peer: Some(Friendship::Accepted),
        },
        owner_name: Some(format!("contact_peer_{fixture}")),
        peer_name: Some(format!("contact_owner_{fixture}")),
    };
    assert_eq!(
        receiver
            .attempts_to_async(friendship(requester, FriendshipAction::Accept))
            .await,
        FriendshipChange::Changed(accepted.clone())
    );
    assert!(
        receiver
            .asks_async(async |contacts| contacts.service.player(requester).await)
            .await
            .is_err()
    );
    assert_eq!(
        receiver
            .attempts_to_async(friendship(requester, FriendshipAction::Accept))
            .await,
        FriendshipChange::Unchanged(accepted)
    );

    directory.fail_next_lookup(&[requester, recipient]);
    assert_eq!(
        sender
            .attempts_to_async(friendship(recipient, FriendshipAction::Remove))
            .await,
        FriendshipChange::Changed(FriendshipRoster {
            states: FriendshipStates {
                owner: None,
                peer: Some(Friendship::Saved)
            },
            owner_name: None,
            peer_name: None,
        })
    );
    assert!(sender.asks_async(roster).await.unwrap().is_empty());
    assert_eq!(
        receiver.asks_async(roster).await.unwrap()[0].friendship,
        Friendship::Saved
    );
    receiver
        .attempts_to_async(friendship(requester, FriendshipAction::Remove))
        .await
        .committed()
        .unwrap();
    sqlx::query("DELETE FROM accounts.accounts WHERE id=ANY($1)")
        .bind([requester, recipient].as_slice())
        .execute(&pool)
        .await
        .unwrap();
}
