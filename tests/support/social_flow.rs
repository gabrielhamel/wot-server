use crate::garage_peer::Peer;
use wot_platform::mercury::app::dispatch::ScriptDispatch;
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

    fn search<'a>(&'a self, prefix: &'a str) -> DirectoryLookup<'a> {
        self.directory.search(prefix)
    }
}

pub fn reject_unsupported_chat_actions(peer: &mut Peer, script: &ScriptDispatch) {
    for (action, request) in [(i16::MAX, 1901), (2, 1902)] {
        let since = peer.methods.len();
        crate::messenger_flow::send_action(peer, script, action, request, []);
        let error = crate::messenger_flow::wait_action(peer, script, since, 1, request);
        assert_eq!(error["int32Arg1"].as_i64(), Some(7));
    }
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
