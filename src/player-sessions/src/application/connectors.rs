use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotBehavior {
    #[default]
    Stationary,
    Connector,
}

/// Identifies a live bot connector through its published string representation.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Serialize)]
#[serde(transparent)]
pub struct BotConnectorId(String);

impl BotConnectorId {
    pub fn parse(value: &str) -> Option<Self> {
        (value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| Self(value.into()))
    }

    pub(crate) fn from_generated(value: u128) -> Self {
        Self(format!("{value:032x}"))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

pub const MAX_CONNECTORS: usize = 32;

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
    endpoint: SocketAddr,
    sender: mpsc::Sender<Instruction>,
    assignments: Assignments,
}

type Assignments = Arc<Mutex<BTreeMap<String, bool>>>;

pub(crate) struct Registration {
    pub id: BotConnectorId,
    registry: BotConnectors,
    assignments: Assignments,
}

impl Registration {
    pub fn fail(&self, id: &str) {
        if let Some(failed) = self
            .assignments
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(id)
        {
            *failed = true;
        }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.registry
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

pub(crate) enum Instruction {
    Connect {
        id: String,
        address: SocketAddr,
        username: String,
        password: String,
        key: Vec<u8>,
        parent: tracing::Span,
    },
    Cancel(String),
}

pub(crate) struct Reservation {
    pub name: String,
    id: String,
    pub endpoint: SocketAddr,
    sender: mpsc::Sender<Instruction>,
    assignments: Assignments,
    pending: bool,
}

impl Reservation {
    pub fn connect(
        &mut self,
        address: SocketAddr,
        username: String,
        password: String,
        key: Vec<u8>,
    ) -> bool {
        self.pending = self
            .sender
            .try_send(Instruction::Connect {
                id: self.id.clone(),
                address,
                username,
                password,
                key,
                parent: tracing::Span::current(),
            })
            .is_ok();
        self.pending
    }

    pub fn failed(&self) -> bool {
        self.sender.is_closed()
            || self
                .assignments
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&self.id)
                != Some(&false)
    }

    pub fn activate(&mut self) {
        self.pending = false;
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.assignments
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
        if self.pending {
            let _ = self.sender.try_send(Instruction::Cancel(self.id.clone()));
        }
    }
}

impl BotConnectors {
    pub fn choices(&self) -> Vec<BotConnectorChoice> {
        let mut choices: Vec<_> = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, c)| !c.sender.is_closed())
            .map(|(id, c)| BotConnectorChoice {
                id: id.clone(),
                name: c.name.clone(),
            })
            .collect();
        choices.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        choices
    }

    pub(crate) fn register(
        &self,
        name: &str,
        endpoint: SocketAddr,
        sender: mpsc::Sender<Instruction>,
    ) -> Option<Registration> {
        let mut entries = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if entries.len() >= MAX_CONNECTORS
            || entries
                .values()
                .any(|c| c.name == name && !c.sender.is_closed())
        {
            return None;
        }
        let id = BotConnectorId::from_generated(fastrand::u128(..));
        let assignments = Assignments::default();
        if let std::collections::btree_map::Entry::Vacant(slot) = entries.entry(id.clone()) {
            slot.insert(Connector {
                name: name.to_owned(),
                endpoint,
                sender,
                assignments: assignments.clone(),
            });
            Some(Registration {
                id,
                registry: self.clone(),
                assignments,
            })
        } else {
            None
        }
    }

    pub(crate) fn reserve(&self, id: &BotConnectorId) -> Option<Reservation> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)?
            .reserve()
    }

    pub(crate) fn reserve_random(&self) -> Option<(String, Reservation)> {
        let entries = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut choices: Vec<_> = entries.values().collect();
        fastrand::shuffle(&mut choices);
        choices
            .into_iter()
            .find_map(|c| c.reserve().map(|r| (c.name.clone(), r)))
    }
}

impl Connector {
    fn reserve(&self) -> Option<Reservation> {
        let mut assignments = self.assignments.lock().unwrap_or_else(|e| e.into_inner());
        if self.sender.is_closed() || assignments.len() >= wot_bot_protocol::MAX_SEATS_PER_CONNECTOR
        {
            return None;
        }
        let id = format!("{:032x}", fastrand::u128(..));
        if let std::collections::btree_map::Entry::Vacant(slot) = assignments.entry(id.clone()) {
            slot.insert(false);
            Some(Reservation {
                name: self.name.clone(),
                id,
                endpoint: self.endpoint,
                sender: self.sender.clone(),
                assignments: self.assignments.clone(),
                pending: false,
            })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_bot_protocol::MAX_SEATS_PER_CONNECTOR;

    #[test]
    fn registration_is_unique_and_reconnection_cannot_claim_old_assignments() {
        let registry = BotConnectors::default();
        let address = SocketAddr::from(([127, 0, 0, 1], 20018));
        let (sender, mut inbox) = mpsc::channel(2);
        let first = registry
            .register("Driver", address, sender.clone())
            .unwrap();
        assert!(
            registry
                .register("Driver", address, sender.clone())
                .is_none()
        );
        let mut seat = registry.reserve(&first.id).unwrap();
        assert!(seat.connect(address, "seat".into(), String::new(), Vec::new()));
        let Instruction::Connect { id, .. } = inbox.try_recv().unwrap() else {
            panic!()
        };
        let old = first.id.clone();
        drop(first);
        let second = registry.register("Driver", address, sender).unwrap();
        assert_ne!(second.id, old);
        assert!(registry.reserve(&old).is_none());
        second.fail(&id);
        assert!(!seat.failed());
        drop(seat);
        assert!(matches!(inbox.try_recv(), Ok(Instruction::Cancel(cancel)) if cancel == id));
        assert_eq!(registry.choices().len(), 1);
        drop(inbox);
        assert!(registry.choices().is_empty());
        assert!(registry.reserve_random().is_none());
    }

    #[test]
    fn failures_are_scoped_and_active_seats_hold_capacity_until_the_channel_closes() {
        let registry = BotConnectors::default();
        let address = SocketAddr::from(([127, 0, 0, 1], 20018));
        let (sender, mut inbox) = mpsc::channel(2);
        let controller = registry.register("Driver", address, sender).unwrap();
        let mut active = registry.reserve(&controller.id).unwrap();
        assert!(active.connect(address, "seat".into(), String::new(), Vec::new()));
        assert!(matches!(inbox.try_recv(), Ok(Instruction::Connect { .. })));
        active.activate();
        let others: Vec<_> = (1..MAX_SEATS_PER_CONNECTOR)
            .map(|_| registry.reserve_random().unwrap().1)
            .collect();
        assert!(registry.reserve_random().is_none());
        controller.fail(&others[0].id);
        assert!(others[0].failed());
        assert!(!active.failed());
        drop(active);
        assert!(inbox.try_recv().is_err());
        assert!(registry.reserve_random().is_some());
    }
}
