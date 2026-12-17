use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tracing::Span;

use super::BotSession;
use crate::application::bots::{BotConnectorId, BotId};

use wot_bot_protocol::MAX_SEATS_PER_CONNECTOR;

mod grpc;
mod socket;
mod wire;

use self::grpc::ConnectorService;

const MAX_CONNECTORS: usize = 32;

#[derive(Clone, Default)]
pub struct BotConnectors {
    inner: Arc<Mutex<BTreeMap<BotConnectorId, Connector>>>,
}

#[derive(serde::Serialize)]
pub struct BotConnectorChoice {
    pub id: BotConnectorId,
    pub name: String,
}

struct Connector {
    name: String,
    assignments: mpsc::Sender<Assignment>,
    seats: Arc<Semaphore>,
}

pub struct BotAssignment {
    connector: BotConnectorId,
    bot: BotId,
    delivery: mpsc::OwnedPermit<Assignment>,
    seat: OwnedSemaphorePermit,
}

struct Assignment {
    battle: u32,
    bot: BotId,
    session: BotSession,
    _seat: OwnedSemaphorePermit,
    parent: Span,
}

impl BotAssignment {
    pub(super) fn bot(&self) -> BotId {
        self.bot
    }

    pub(super) fn deliver(self, battle: u32, session: BotSession) {
        self.delivery.send(Assignment {
            battle,
            bot: self.bot,
            session,
            _seat: self.seat,
            parent: Span::current(),
        });
    }

    pub(super) fn connector(&self) -> &str {
        self.connector.as_str()
    }
}

impl BotConnectors {
    pub fn choices(&self) -> Vec<BotConnectorChoice> {
        let mut choices: Vec<_> = self
            .inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .filter(|(_, connector)| !connector.assignments.is_closed())
            .map(|(id, connector)| BotConnectorChoice {
                id: id.clone(),
                name: connector.name.clone(),
            })
            .collect();
        choices.sort_unstable_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        choices
    }

    pub fn reserve(&self, id: &BotConnectorId, bot: BotId) -> Option<BotAssignment> {
        let entries = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        entries.get(id)?.reserve(id, bot)
    }

    /// Choose uniformly among controllers which can accept this seat now.
    #[tracing::instrument(name = "battles.reserve_random_bot", skip_all, fields(
        ddd.bounded_context.name = "battles", input.bot.id = bot.0,
        output.bot.connector_id = tracing::field::Empty, output.outcome = tracing::field::Empty,
    ))]
    pub fn reserve_random(&self, bot: BotId) -> Option<(String, BotAssignment)> {
        let entries = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let mut choices: Vec<_> = entries.iter().collect();
        fastrand::shuffle(&mut choices);
        let span = Span::current();
        for (id, connector) in choices {
            if let Some(assignment) = connector.reserve(id, bot) {
                span.record("output.bot.connector_id", id.as_str());
                span.record("output.outcome", "reserved");
                return Some((connector.name.clone(), assignment));
            }
        }
        span.record("output.outcome", "no_available_connector");
        None
    }

    fn register(&self, name: &str) -> Option<(Registration, mpsc::Receiver<Assignment>)> {
        let mut entries = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if entries
            .values()
            .any(|connector| connector.name == name && !connector.assignments.is_closed())
        {
            return None;
        }
        let (sender, receiver) = mpsc::channel(MAX_SEATS_PER_CONNECTOR);
        let id = loop {
            let candidate = BotConnectorId::from_generated(fastrand::u128(..));
            if let std::collections::btree_map::Entry::Vacant(entry) =
                entries.entry(candidate.clone())
            {
                entry.insert(Connector {
                    name: name.into(),
                    assignments: sender,
                    seats: Arc::new(Semaphore::new(MAX_SEATS_PER_CONNECTOR)),
                });
                break candidate;
            }
        };
        Some((
            Registration {
                registry: self.clone(),
                id,
            },
            receiver,
        ))
    }

    /// Serve the unauthenticated connector API on an already bound listener.
    pub async fn serve(
        self,
        listener: tokio::net::TcpListener,
        shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), tonic::transport::Error> {
        ConnectorService::serve(self, listener, shutdown).await
    }
}

struct Registration {
    registry: BotConnectors,
    id: BotConnectorId,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.registry
            .inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.id);
    }
}

impl Connector {
    fn reserve(&self, id: &BotConnectorId, bot: BotId) -> Option<BotAssignment> {
        let seat = self.seats.clone().try_acquire_owned().ok()?;
        let delivery = self.assignments.clone().try_reserve_owned().ok()?;
        Some(BotAssignment {
            connector: id.clone(),
            bot,
            delivery,
            seat,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_reservations_try_every_available_controller_before_stationary_fallback() {
        let mut dispatcher =
            wot_screenplay::Actor::named("Bot dispatcher").who_can(BotConnectors::default());
        assert!(
            dispatcher
                .attempts_to(|registry| registry.reserve_random(BotId(1)))
                .is_none()
        );
        let (_first, _first_inbox) = dispatcher
            .attempts_to(|registry| registry.register("Alpha"))
            .unwrap();
        let (_second, _second_inbox) = dispatcher
            .attempts_to(|registry| registry.register("Bravo"))
            .unwrap();
        let mut assignments = Vec::new();
        let mut counts = BTreeMap::new();
        for bot in 0..(2 * MAX_SEATS_PER_CONNECTOR) {
            let (name, assignment) = dispatcher
                .attempts_to(|registry| registry.reserve_random(BotId(bot as u32)))
                .unwrap();
            *counts.entry(name).or_insert(0) += 1;
            assignments.push(assignment);
        }
        assert_eq!(counts.get("Alpha"), Some(&MAX_SEATS_PER_CONNECTOR));
        assert_eq!(counts.get("Bravo"), Some(&MAX_SEATS_PER_CONNECTOR));
        assert!(
            dispatcher
                .attempts_to(|registry| registry.reserve_random(BotId(100)))
                .is_none()
        );
        assignments.pop();
        assert!(
            dispatcher
                .attempts_to(|registry| registry.reserve_random(BotId(100)))
                .is_some()
        );
    }
}
