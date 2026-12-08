use crate::domain::{JoinRejection, RoomMember, TrainingRoom, TrainingRoomSettings};
use std::{
    collections::{BTreeMap, HashMap},
    hash::Hash,
};

pub struct TrainingRooms<K, D, I> {
    next_after: u32,
    membership: HashMap<K, u32>,
    rooms: BTreeMap<u32, TrainingRoom<K, D, I>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RoomCreation {
    Created(u32),
    AlreadyHosting(u32),
}

#[derive(Debug, PartialEq, Eq)]
pub enum CreateRejection {
    AlreadyInRoom,
    Unavailable,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RoomAdmission {
    Joined { had_invitation: bool },
    AlreadyJoined,
}

#[derive(Debug, PartialEq, Eq)]
pub enum KickRejection {
    RoomUnavailable,
    NotHost,
    InvalidTarget,
}

pub enum RoomDeparture<K, D, I> {
    MemberLeft(RoomMember<D>),
    RoomClosed(TrainingRoom<K, D, I>),
}

impl<K, D, I> Default for TrainingRooms<K, D, I> {
    fn default() -> Self {
        Self {
            next_after: 0,
            membership: HashMap::new(),
            rooms: BTreeMap::new(),
        }
    }
}

impl<K: Copy + Eq + Hash, D, I> TrainingRooms<K, D, I> {
    #[tracing::instrument(name = "training_rooms.create", skip_all, fields(
        ddd.bounded_context.name = "training_rooms", user.id = member.account_id,
        input.arena_type_id = settings.arena_type_id(),
        output.room.id = tracing::field::Empty, output.outcome = tracing::field::Empty
    ))]
    pub fn create(
        &mut self,
        settings: TrainingRoomSettings,
        host: K,
        member: RoomMember<D>,
    ) -> Result<RoomCreation, CreateRejection> {
        let span = tracing::Span::current();
        if let Some(room) = self.room_for(&host) {
            if room.host() == host {
                span.record("output.outcome", "already_hosting");
                span.record("output.room.id", room.id());
                return Ok(RoomCreation::AlreadyHosting(room.id()));
            }
            span.record("output.outcome", "already_in_room");
            return Err(CreateRejection::AlreadyInRoom);
        }
        let Some(id) = self.next_after.checked_add(1) else {
            span.record("output.outcome", "unavailable");
            return Err(CreateRejection::Unavailable);
        };
        self.rooms
            .insert(id, TrainingRoom::new(id, settings, host, member));
        self.next_after = id;
        self.membership.insert(host, id);
        span.record("output.outcome", "created");
        span.record("output.room.id", id);
        Ok(RoomCreation::Created(id))
    }

    pub fn room_for(&self, member: &K) -> Option<&TrainingRoom<K, D, I>> {
        self.rooms.get(self.membership.get(member)?)
    }

    pub fn room_for_mut(&mut self, member: &K) -> Option<&mut TrainingRoom<K, D, I>> {
        self.rooms.get_mut(self.membership.get(member)?)
    }

    #[tracing::instrument(name = "training_rooms.join", skip_all, fields(
        ddd.bounded_context.name = "training_rooms", input.room.id = id,
        user.id = member.account_id, input.invitation = by_invitation,
        output.outcome = tracing::field::Empty, output.players.count = tracing::field::Empty
    ))]
    pub fn join(
        &mut self,
        id: u32,
        key: K,
        member: RoomMember<D>,
        by_invitation: bool,
    ) -> Result<RoomAdmission, JoinRejection> {
        let span = tracing::Span::current();
        let Some(room) = self.rooms.get_mut(&id) else {
            span.record("output.outcome", "room_unavailable");
            return Err(JoinRejection::RoomUnavailable);
        };
        let result = match self.membership.get(&key) {
            Some(current) if *current == id => Ok(RoomAdmission::AlreadyJoined),
            Some(_) => Err(JoinRejection::AlreadyInRoom),
            None => room.join(key, member, by_invitation).map(|had_invitation| {
                self.membership.insert(key, id);
                RoomAdmission::Joined { had_invitation }
            }),
        };
        match &result {
            Ok(admission) => {
                span.record("output.players.count", room.members().len());
                span.record(
                    "output.outcome",
                    match admission {
                        RoomAdmission::Joined { .. } => "joined",
                        RoomAdmission::AlreadyJoined => "already_joined",
                    },
                );
            }
            Err(reason) => {
                span.record("output.outcome", reason.outcome());
            }
        }
        result
    }

    pub fn kick(
        &mut self,
        actor: K,
        target: Option<K>,
    ) -> Result<(u32, K, RoomMember<D>), KickRejection> {
        let room = self
            .room_for_mut(&actor)
            .ok_or(KickRejection::RoomUnavailable)?;
        let mut host = room.as_host(actor).map_err(|_| KickRejection::NotHost)?;
        let target = target.ok_or(KickRejection::InvalidTarget)?;
        let member = host.kick(target).ok_or(KickRejection::InvalidTarget)?;
        let room_id = host.id();
        self.membership.remove(&target);
        Ok((room_id, target, member))
    }

    pub fn get(&self, id: &u32) -> Option<&TrainingRoom<K, D, I>> {
        self.rooms.get(id)
    }

    pub fn get_mut(&mut self, id: &u32) -> Option<&mut TrainingRoom<K, D, I>> {
        self.rooms.get_mut(id)
    }

    #[tracing::instrument(name = "training_rooms.leave", skip_all, fields(
        ddd.bounded_context.name = "training_rooms", input.room.id = tracing::field::Empty,
        output.outcome = tracing::field::Empty, output.players.count = tracing::field::Empty
    ))]
    pub fn leave(&mut self, key: &K) -> Option<(u32, RoomDeparture<K, D, I>)> {
        let span = tracing::Span::current();
        let Some(&id) = self.membership.get(key) else {
            span.record("output.outcome", "already_left");
            return None;
        };
        span.record("input.room.id", id);
        let Some((room, member)) = self.rooms.get_mut(&id).and_then(|room| {
            let member = room.leave(key)?;
            Some((room, member))
        }) else {
            span.record("output.outcome", "already_left");
            return None;
        };
        self.membership.remove(key);
        if room.host() == *key {
            span.record("output.outcome", "deleted");
            span.record("output.players.count", 0);
            for guest in room.members().keys() {
                self.membership.remove(guest);
            }
            self.rooms
                .remove(&id)
                .map(|room| (id, RoomDeparture::RoomClosed(room)))
        } else {
            span.record("output.outcome", "left");
            span.record("output.players.count", room.members().len());
            Some((id, RoomDeparture::MemberLeft(member)))
        }
    }

    pub fn values(&self) -> impl DoubleEndedIterator<Item = &TrainingRoom<K, D, I>> {
        self.rooms.values()
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut TrainingRoom<K, D, I>> {
        self.rooms.values_mut()
    }

    pub fn len(&self) -> usize {
        self.rooms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rooms.is_empty()
    }
}

#[cfg(test)]
mod tests;
