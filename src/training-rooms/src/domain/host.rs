use super::{
    MAX_INVITE_RECIPIENTS, RoomMember, RoomSetting, RosterSlot, SettingsChange, TrainingRoom,
};
use std::{hash::Hash, ops::Deref};

#[derive(Debug, PartialEq, Eq)]
pub struct HostRequired;

/// Exclusive access to the operations reserved for the current host.
pub struct RoomHost<'a, K, D, I> {
    room: &'a mut TrainingRoom<K, D, I>,
}

impl<K, D, I> Deref for RoomHost<'_, K, D, I> {
    type Target = TrainingRoom<K, D, I>;

    fn deref(&self) -> &Self::Target {
        self.room
    }
}

impl<K: Copy + Eq + Hash, D, I> TrainingRoom<K, D, I> {
    pub fn as_host(&mut self, actor: K) -> Result<RoomHost<'_, K, D, I>, HostRequired> {
        self.authorize_host(actor)?;
        Ok(RoomHost { room: self })
    }

    #[tracing::instrument(name = "training_rooms.authorize_host", skip_all, fields(
        ddd.bounded_context.name = "training_rooms", input.room.id = self.id,
        user.id = tracing::field::Empty, user.name = tracing::field::Empty, output.outcome = tracing::field::Empty
    ))]
    pub(super) fn authorize_host(&self, actor: K) -> Result<(), HostRequired> {
        let span = tracing::Span::current();
        if let Some(member) = self.members.get(&actor) {
            span.record("user.id", member.account_id);
            span.record("user.name", member.name.as_str());
        }
        if actor != self.host {
            span.record("output.outcome", "host_required");
            return Err(HostRequired);
        }
        span.record("output.outcome", "authorized");
        Ok(())
    }
}

impl<K: Copy + Eq + Hash, D, I> RoomHost<'_, K, D, I> {
    #[tracing::instrument(name = "training_rooms.change_settings", skip_all, fields(
        ddd.bounded_context.name = "training_rooms", input.room.id = self.id,
        input.arena_type_id = match setting { RoomSetting::Arena(arena) => arena, _ => self.settings().arena_type_id() },
        input.round_length.seconds = match setting { RoomSetting::DurationSeconds(seconds) => seconds, _ => self.settings().duration_seconds() },
        output.outcome = tracing::field::Empty
    ))]
    pub fn change_setting(&mut self, setting: RoomSetting<'_>) -> SettingsChange {
        let result = self.room.settings.apply(setting);
        let outcome = match result {
            SettingsChange::Invalid => "invalid_request",
            SettingsChange::Unchanged => "unchanged",
            SettingsChange::Changed => {
                self.room.clear_team_readiness();
                "changed"
            }
        };
        tracing::Span::current().record("output.outcome", outcome);
        result
    }

    fn can_invite(&self, account: i64) -> bool {
        self.invites.len() < MAX_INVITE_RECIPIENTS
            && account > 0
            && !self.invites.contains_key(&account)
            && !self
                .members
                .values()
                .any(|member| member.account_id == account)
    }

    #[tracing::instrument(name = "training_rooms.invite", skip_all, fields(
        ddd.bounded_context.name = "training_rooms", input.room.id = self.id, input.account_id = account,
        output.outcome = tracing::field::Empty
    ))]
    pub fn invite(&mut self, account: i64, invitation: I) -> Option<&mut I> {
        if !self.can_invite(account) {
            tracing::Span::current().record("output.outcome", "ineligible");
            return None;
        }
        tracing::Span::current().record("output.outcome", "invited");
        Some(self.room.invites.entry(account).or_insert(invitation))
    }

    fn can_assign(&self, key: &K, destination: RosterSlot) -> bool {
        self.members.get(key).is_some_and(|member| {
            member.roster == destination
                || self
                    .members
                    .values()
                    .filter(|member| member.roster == destination)
                    .count()
                    < destination.capacity()
        })
    }

    #[tracing::instrument(name = "training_rooms.assign_roster", skip_all, fields(
        ddd.bounded_context.name = "training_rooms", input.room.id = self.id,
        input.team = destination.assigned_team(), output.outcome = tracing::field::Empty
    ))]
    pub fn assign(&mut self, key: &K, destination: RosterSlot) -> bool {
        let span = tracing::Span::current();
        if !self.can_assign(key, destination) {
            span.record("output.outcome", "roster_full");
            return false;
        }
        if let Some(member) = self.room.members.get_mut(key) {
            if member.roster == destination {
                span.record("output.outcome", "unchanged");
            } else {
                member.roster = destination;
                self.room.clear_team_readiness();
                span.record("output.outcome", "assigned");
            }
            return true;
        }
        false
    }

    #[tracing::instrument(name = "training_rooms.swap_teams", skip_all, fields(
        ddd.bounded_context.name = "training_rooms", input.room.id = self.id, output.outcome = tracing::field::Empty
    ))]
    pub fn swap_teams(&mut self) -> bool {
        let mut changed = false;
        for member in self.room.members.values_mut() {
            let destination = member.roster.swap_team();
            changed |= destination != member.roster;
            member.roster = destination;
        }
        if changed {
            self.room.clear_team_readiness();
        }
        tracing::Span::current().record(
            "output.outcome",
            if changed { "swapped" } else { "unchanged" },
        );
        changed
    }

    #[tracing::instrument(name = "training_rooms.kick_member", skip_all, fields(
        ddd.bounded_context.name = "training_rooms", input.room.id = self.id,
        input.account_id = self.members.get(&key).map(|member| member.account_id), output.outcome = tracing::field::Empty
    ))]
    pub(crate) fn kick(&mut self, key: K) -> Option<RoomMember<D>> {
        if self.host == key || self.members.get(&key).is_none_or(|member| member.in_battle) {
            tracing::Span::current().record("output.outcome", "invalid_target");
            return None;
        }
        tracing::Span::current().record("output.outcome", "kicked");
        self.room.leave(&key)
    }
}
