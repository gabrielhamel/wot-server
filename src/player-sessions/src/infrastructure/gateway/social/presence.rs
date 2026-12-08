use super::{Contact, Duration, SocialService, oneshot};
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct PresenceRoster {
    friends: BTreeSet<i64>,
    refresh: Option<oneshot::Receiver<Vec<Contact>>>,
}

impl PresenceRoster {
    pub(super) fn replace(&mut self, contacts: &[Contact]) {
        self.friends = contacts
            .iter()
            .filter(|contact| !contact.ignored)
            .map(|contact| contact.player.id)
            .collect();
        self.refresh = None;
    }

    pub(super) fn apply_edit(
        &mut self,
        peer: i64,
        friend: bool,
        refresh: oneshot::Receiver<Vec<Contact>>,
    ) {
        self.apply_refresh();
        if friend {
            self.friends.insert(peer);
        } else {
            self.friends.remove(&peer);
        }
        self.refresh = Some(refresh);
    }

    fn apply_refresh(&mut self) {
        use oneshot::error::TryRecvError;
        if let Some(refresh) = &mut self.refresh {
            match refresh.try_recv() {
                Ok(contacts) => self.replace(&contacts),
                Err(TryRecvError::Closed) => self.refresh = None,
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    pub(super) fn friends(&mut self) -> &BTreeSet<i64> {
        self.apply_refresh();
        &self.friends
    }
}

#[tracing::instrument(name = "player_sessions.social.refresh_presence", skip_all, fields(
    ddd.bounded_context.name = "player_sessions", input.owner = owner,
    output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty
))]
pub(super) async fn refresh_presence(
    social: &SocialService,
    owner: i64,
    mut refresh: oneshot::Sender<Vec<Contact>>,
) {
    let span = tracing::Span::current();
    let result = tokio::select! {
        biased;
        _ = refresh.closed() => {
            span.record("output.outcome", "stale");
            return;
        }
        result = tokio::time::timeout(Duration::from_secs(10), social.roster(owner)) => result,
    };
    match result {
        Ok(Ok(contacts)) => {
            span.record(
                "output.outcome",
                if refresh.send(contacts).is_ok() {
                    "refreshed"
                } else {
                    "stale"
                },
            );
        }
        Ok(Err(error)) => {
            span.record("otel.status_code", "ERROR")
                .record("output.outcome", "unavailable");
            tracing::error!(%error, "Could not refresh contact presence");
        }
        Err(_) => {
            span.record("otel.status_code", "ERROR")
                .record("output.outcome", "timeout");
            tracing::error!("Contact presence refresh timed out");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_social::contract::{Friendship, Player};

    fn contact(id: i64) -> Contact {
        Contact {
            player: Player {
                id,
                name: format!("Player {id}"),
            },
            ignored: false,
            friendship: Friendship::Accepted,
        }
    }

    #[test]
    fn tracks_committed_edits_before_initial_roster_and_through_refresh_failures() {
        let mut presence = PresenceRoster::default();
        let (first, rx) = oneshot::channel();
        presence.apply_edit(1, true, rx);
        drop(first);
        assert_eq!(presence.friends(), &BTreeSet::from([1]));

        let (second, rx) = oneshot::channel();
        presence.apply_edit(1, false, rx);
        assert!(presence.friends().is_empty());
        second.send(vec![contact(2)]).unwrap();
        assert_eq!(presence.friends(), &BTreeSet::from([2]));
    }

    #[test]
    fn stale_refresh_cannot_override_a_new_edit_or_explicit_roster() {
        let mut presence = PresenceRoster::default();
        let (old, rx) = oneshot::channel();
        presence.apply_edit(1, true, rx);
        let (current, rx) = oneshot::channel();
        presence.apply_edit(1, false, rx);
        assert!(old.send(vec![contact(1)]).is_err());
        presence.replace(&[contact(3)]);
        assert!(current.send(vec![contact(1), contact(2)]).is_err());
        assert_eq!(presence.friends(), &BTreeSet::from([3]));
    }
}
