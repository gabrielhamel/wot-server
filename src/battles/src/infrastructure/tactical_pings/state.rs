use super::{ParticipantId, commands::*};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

const MARKER_LIFETIME: Duration = Duration::from_secs(6);
const FANOUT_WINDOW: Duration = Duration::from_secs(5);
const MAX_COMMANDS_PER_SEAT: usize = 128;

#[derive(Default)]
pub(crate) struct TacticalPings {
    next_location: i32,
    recent: HashMap<ParticipantId, VecDeque<Instant>>,
    markers: HashMap<MarkerKey, Marker>,
    commitments: HashMap<ParticipantId, MarkerKey>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct MarkerKey {
    pub(super) team: u8,
    pub(super) action: i16,
    pub(super) target: i32,
    pub(super) private_pair: Option<[u32; 2]>,
}

impl MarkerKey {
    fn visible_to(self, vehicle: u32) -> bool {
        self.private_pair.is_none_or(|pair| pair.contains(&vehicle))
    }

    pub(super) fn other_recipient(self, vehicle: u32) -> Option<u32> {
        self.private_pair.map(|[creator, recipient]| {
            if vehicle == creator {
                recipient
            } else {
                creator
            }
        })
    }
}

struct Marker {
    creator: u32,
    created: Instant,
}

impl TacticalPings {
    pub(crate) fn next_location_id(&mut self) -> Option<i32> {
        let id = self.next_location;
        self.next_location = id.checked_add(1)?;
        Some(id)
    }

    pub(super) fn expire(&mut self, now: Instant) {
        self.markers.retain(|key, marker| {
            now.duration_since(marker.created) < MARKER_LIFETIME
                || self.commitments.values().any(|committed| committed == key)
        });
    }

    pub(crate) fn leave(&mut self, peer: ParticipantId) {
        self.set_commitment(peer, None);
    }

    pub(crate) fn clear_prebattle_commitments(&mut self) {
        self.commitments
            .retain(|_, key| key.action != PREBATTLE_WAYPOINT);
    }

    pub(crate) fn vehicle_destroyed(&mut self, peer: ParticipantId, vehicle: u32) {
        self.leave(peer);
        self.markers.retain(|key, _| {
            let private_recipient = key.private_pair.is_some_and(|pair| pair.contains(&vehicle));
            let marked_vehicle =
                vehicle_marker(key.action) && u32::try_from(key.target) == Ok(vehicle);
            !(private_recipient || marked_vehicle)
        });
        self.commitments
            .retain(|_, key| self.markers.contains_key(key) || key.action == PREBATTLE_WAYPOINT);
    }

    pub(super) fn set_commitment(&mut self, peer: ParticipantId, next: Option<MarkerKey>) {
        let previous = match next {
            Some(key) => self.commitments.insert(peer, key),
            None => self.commitments.remove(&peer),
        };
        if let Some(old) = previous
            && Some(old) != next
            && committed(old.action)
            && !self.commitments.values().any(|key| *key == old)
        {
            self.markers.remove(&old);
        }
    }

    pub(super) fn reply_key(
        &self,
        sender: ParticipantId,
        vehicle: u32,
        key: MarkerKey,
        cancel: bool,
        authored: bool,
    ) -> Option<MarkerKey> {
        let matches = |known: &MarkerKey| {
            known.team == key.team
                && known.action == key.action
                && known.target == key.target
                && known.visible_to(vehicle)
        };
        if cancel {
            return self
                .commitments
                .get(&sender)
                .copied()
                .filter(|known| matches(known) && (authored || self.markers.contains_key(known)));
        }
        if authored {
            return Some(key);
        }
        self.markers
            .iter()
            .filter(|(known, _)| matches(known))
            .min_by_key(|(_, marker)| marker.created)
            .map(|(key, _)| *key)
    }

    pub(super) fn record_marker(
        &mut self,
        peer: ParticipantId,
        vehicle: u32,
        key: MarkerKey,
        now: Instant,
    ) {
        if self.markers.contains_key(&key) {
            if committed(key.action) {
                self.set_commitment(peer, Some(key));
            }
            return;
        }
        self.markers.retain(|key, marker| {
            marker.creator != vehicle
                || !location(key.action)
                || key.action == GOING_THERE
                || self.commitments.values().any(|committed| committed == key)
        });

        self.markers.insert(
            key,
            Marker {
                creator: vehicle,
                created: now,
            },
        );
        if committed(key.action) {
            self.set_commitment(peer, Some(key));
        } else if location(key.action) {
            self.set_commitment(peer, None);
        }
    }

    pub(super) fn clear_vehicle(&mut self, team: u8, target: i32) {
        self.markers.retain(|key, _| {
            !(key.team == team && key.target == target && vehicle_marker(key.action))
        });
    }

    pub(super) fn permit(&mut self, sender: ParticipantId, now: Instant) -> bool {
        let recent = self.recent.entry(sender).or_default();
        while recent
            .front()
            .is_some_and(|at| now.duration_since(*at) >= FANOUT_WINDOW)
        {
            recent.pop_front();
        }
        if recent.len() >= MAX_COMMANDS_PER_SEAT {
            return false;
        }
        recent.push_back(now);
        true
    }
}
