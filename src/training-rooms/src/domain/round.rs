use super::TrainingRoom;
use std::hash::Hash;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadySeat {
    Vehicle(i64),
    Observer,
}

pub struct RoomEntrant<K> {
    pub member: K,
    pub team: u8,
    pub seat: ReadySeat,
}

pub(super) enum Preparation<K> {
    Idle,
    Confirmed(Vec<RoomEntrant<K>>),
    Stale,
}

impl<K> Preparation<K> {
    pub(super) fn invalidate(&mut self) {
        if matches!(self, Self::Confirmed(_)) {
            *self = Self::Stale;
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum TeamConfirmation {
    Unlocked,
    WaitingForOtherTeam,
    RoundReady,
}

#[derive(Debug, Eq, PartialEq)]
pub enum RoundRejection {
    NotHost,
    BattleInProgress,
    PreparationInProgress,
    TeamNotReady,
    HostUnassigned,
}

impl RoundRejection {
    pub fn outcome(&self) -> &'static str {
        match self {
            Self::NotHost => "not_host",
            Self::BattleInProgress => "battle_in_progress",
            Self::PreparationInProgress => "preparation_in_progress",
            Self::TeamNotReady => "team_not_ready",
            Self::HostUnassigned => "host_unassigned",
        }
    }
}

impl<K: Copy + Eq + Hash, D, I> TrainingRoom<K, D, I> {
    #[tracing::instrument(name = "training_rooms.set_team_ready", skip_all, fields(
        ddd.bounded_context.name = "training_rooms", input.room.id = self.id,
        input.team = team, input.ready = ready, output.outcome = tracing::field::Empty
    ))]
    pub fn confirm_team(
        &mut self,
        actor: K,
        team: u8,
        ready: bool,
    ) -> Result<TeamConfirmation, RoundRejection> {
        let result = self.change_confirmation(actor, team, ready);
        let outcome = match &result {
            Ok(TeamConfirmation::Unlocked) => "team_unlocked",
            Ok(TeamConfirmation::WaitingForOtherTeam) => "team_ready",
            Ok(TeamConfirmation::RoundReady) => "round_ready",
            Err(reason) => reason.outcome(),
        };
        tracing::Span::current().record("output.outcome", outcome);
        result
    }

    fn change_confirmation(
        &mut self,
        actor: K,
        team: u8,
        ready: bool,
    ) -> Result<TeamConfirmation, RoundRejection> {
        self.authorize_host(actor)
            .map_err(|_| RoundRejection::NotHost)?;
        if self.members.values().any(|member| member.in_battle) {
            return Err(RoundRejection::BattleInProgress);
        }
        let confirmed = match team {
            1 => &mut self.teams_ready.0,
            2 => &mut self.teams_ready.1,
            _ => return Err(RoundRejection::TeamNotReady),
        };
        if !ready {
            *confirmed = false;
            self.preparation.invalidate();
            return Ok(TeamConfirmation::Unlocked);
        }
        if !matches!(self.preparation, Preparation::Idle) {
            return Err(RoundRejection::PreparationInProgress);
        }
        let mut has_vehicle = false;
        for member in self
            .members
            .values()
            .filter(|member| member.roster.assigned_team() == Some(team))
        {
            match member.ready_seat {
                Some(ReadySeat::Vehicle(_)) => has_vehicle = true,
                Some(ReadySeat::Observer) => (),
                None => return Err(RoundRejection::TeamNotReady),
            }
        }
        if !has_vehicle {
            return Err(RoundRejection::TeamNotReady);
        }
        *confirmed = true;
        if self.teams_ready != (true, true) {
            return Ok(TeamConfirmation::WaitingForOtherTeam);
        }
        let entrants: Vec<_> = self
            .members
            .iter()
            .filter_map(|(&key, member)| {
                Some(RoomEntrant {
                    member: key,
                    team: member.roster.assigned_team()?,
                    seat: member.ready_seat?,
                })
            })
            .collect();
        if !entrants.iter().any(|entrant| entrant.member == self.host) {
            self.clear_team_readiness();
            return Err(RoundRejection::HostUnassigned);
        }
        self.preparation = Preparation::Confirmed(entrants);
        Ok(TeamConfirmation::RoundReady)
    }

    pub fn confirmed_entrants(&self) -> Option<&[RoomEntrant<K>]> {
        match &self.preparation {
            Preparation::Confirmed(entrants) => Some(entrants),
            Preparation::Idle | Preparation::Stale => None,
        }
    }

    pub fn cancel_preparation(&mut self) {
        self.preparation = Preparation::Idle;
        self.teams_ready = (false, false);
    }

    #[tracing::instrument(name = "training_rooms.commit_round", skip_all, fields(
        ddd.bounded_context.name = "training_rooms", input.room.id = self.id,
        output.players.count = tracing::field::Empty, output.outcome = tracing::field::Empty
    ))]
    pub fn commit_round(&mut self) -> bool {
        let span = tracing::Span::current();
        let Preparation::Confirmed(entrants) =
            std::mem::replace(&mut self.preparation, Preparation::Idle)
        else {
            self.cancel_preparation();
            span.record("output.outcome", "preparation_stale");
            return false;
        };
        self.teams_ready = (false, false);
        for member in self.members.values_mut() {
            member.ready_seat = None;
            if member.roster.assigned_team().is_none() {
                member.ready_vehicle = None;
            }
        }
        span.record("output.players.count", entrants.len());
        for entrant in entrants {
            if let Some(member) = self.members.get_mut(&entrant.member) {
                member.in_battle = true;
            }
        }
        span.record("output.outcome", "started");
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{
        RoomMember, RoomSetting, RosterSlot, SettingsChange, TrainingRoomSettings,
    };
    use wot_screenplay::Actor;

    fn two_teams() -> TrainingRoom<u8, (), ()> {
        let settings = TrainingRoomSettings::new(1, 600, true, "Training").unwrap();
        let member = |key| RoomMember::new((), key, format!("Player {key}"), 0.0);
        let mut room = TrainingRoom::new(1, settings, 1, member(1));
        assert!(room.join(2, member(2), false).is_ok());
        room.as_host(1).unwrap().assign(&1, RosterSlot::TeamOne);
        room.as_host(1).unwrap().assign(&2, RosterSlot::TeamTwo);
        room.set_member_ready(&1, Some((ReadySeat::Vehicle(10), vec![10])));
        room.set_member_ready(&2, Some((ReadySeat::Vehicle(20), vec![20])));
        room
    }

    fn confirm(room: &mut TrainingRoom<u8, (), ()>) {
        assert_eq!(
            room.confirm_team(1, 1, true),
            Ok(TeamConfirmation::WaitingForOtherTeam)
        );
        assert_eq!(
            room.confirm_team(1, 2, true),
            Ok(TeamConfirmation::RoundReady)
        );
    }

    fn confirm_team(
        host: u8,
        team: u8,
        ready: bool,
    ) -> impl FnOnce(&mut TrainingRoom<u8, (), ()>) -> Result<TeamConfirmation, RoundRejection>
    {
        move |room| room.confirm_team(host, team, ready)
    }

    #[test]
    fn only_the_host_can_manage_a_confirmed_room() {
        let mut organizer = Actor::named("Training organizer").who_can(two_teams());
        organizer.attempts_to(confirm);
        assert!(matches!(
            organizer.attempts_to(|room| room.as_host(2)),
            Err(crate::domain::HostRequired)
        ));
        assert!(matches!(
            organizer.attempts_to(|room| room.as_host(3)),
            Err(crate::domain::HostRequired)
        ));
        assert_eq!(
            organizer
                .asks(|room| room.confirmed_entrants())
                .unwrap()
                .len(),
            2
        );

        let mut host = organizer.attempts_to(|room| room.as_host(1)).unwrap();
        assert!(host.kick(1).is_none());
        assert!(host.kick(3).is_none());
        assert!(host.invite(2, ()).is_none());
        assert!(host.invite(3, ()).is_some());
        assert!(host.invite(3, ()).is_none());
        assert_eq!(host.confirmed_entrants().unwrap().len(), 2);
        assert!(host.swap_teams());
        assert!(organizer.asks(|room| room.confirmed_entrants()).is_none());
        organizer.attempts_to(|room| room.cancel_preparation());

        organizer.attempts_to(confirm);
        assert_eq!(
            organizer
                .attempts_to(|room| room.as_host(1))
                .unwrap()
                .change_setting(RoomSetting::DurationSeconds(900)),
            SettingsChange::Changed
        );
        assert!(organizer.asks(|room| room.confirmed_entrants()).is_none());
        organizer.attempts_to(|room| room.cancel_preparation());
        organizer.attempts_to(confirm);
        assert!(organizer.attempts_to(|room| room.commit_round()));
        assert!(
            organizer
                .attempts_to(|room| room.as_host(1))
                .unwrap()
                .kick(2)
                .is_none()
        );
        assert!(organizer.attempts_to(|room| room.return_to_room(&2, |_| ())));
        assert!(
            organizer
                .attempts_to(|room| room.as_host(1))
                .unwrap()
                .kick(2)
                .is_some()
        );
        assert_eq!(organizer.asks(|room| room.members()).len(), 1);
    }

    #[test]
    fn only_a_valid_setting_change_invalidates_confirmed_entrants() {
        let mut organizer = Actor::named("Training organizer").who_can(two_teams());
        organizer.attempts_to(confirm);
        let mut host = organizer.attempts_to(|room| room.as_host(1)).unwrap();
        for setting in [
            RoomSetting::DurationSeconds(601),
            RoomSetting::Comment(&"é".repeat(401)),
        ] {
            assert_eq!(host.change_setting(setting), SettingsChange::Invalid);
        }
        assert_eq!(host.settings().duration_seconds(), 600);
        assert_eq!(host.settings().comment(), "Training");
        assert_eq!(
            host.change_setting(RoomSetting::DurationSeconds(600)),
            SettingsChange::Unchanged
        );
        assert_eq!(host.confirmed_entrants().unwrap().len(), 2);

        let comment = "é".repeat(400);
        assert_eq!(
            host.change_setting(RoomSetting::Comment(&comment)),
            SettingsChange::Changed
        );
        assert_eq!(host.settings().comment(), comment);
        assert!(host.confirmed_entrants().is_none());
    }

    #[test]
    fn changing_an_assigned_seat_invalidates_the_preparation_even_if_restored() {
        let mut organizer = Actor::named("Training organizer").who_can(two_teams());
        organizer.attempts_to(confirm);
        organizer
            .attempts_to(|room| room.set_member_ready(&2, Some((ReadySeat::Observer, vec![0]))));
        organizer.attempts_to(|room| {
            room.set_member_ready(&2, Some((ReadySeat::Vehicle(20), vec![20])))
        });
        assert!(organizer.asks(|room| room.confirmed_entrants()).is_none());
        assert_eq!(
            organizer.attempts_to(confirm_team(1, 1, true)),
            Err(RoundRejection::PreparationInProgress)
        );
        assert!(!organizer.attempts_to(|room| room.commit_round()));
        organizer.attempts_to(confirm);
        assert!(organizer.attempts_to(|room| room.commit_round()));
        assert!(
            organizer
                .asks(|room| room.members())
                .values()
                .all(|member| member.in_battle())
        );
        assert_eq!(
            organizer.attempts_to(confirm_team(1, 1, true)),
            Err(RoundRejection::BattleInProgress)
        );
        assert!(organizer.attempts_to(|room| room.return_to_room(&1, |_| ())));
        assert!(organizer.attempts_to(|room| room.return_to_room(&2, |_| ())));
        assert_eq!(
            organizer.attempts_to(confirm_team(1, 1, true)),
            Err(RoundRejection::TeamNotReady)
        );
    }

    #[test]
    fn confirmation_requires_the_host_and_a_vehicle_on_each_team() {
        let mut organizer = Actor::named("Training organizer").who_can(two_teams());
        assert_eq!(
            organizer.attempts_to(confirm_team(2, 1, true)),
            Err(RoundRejection::NotHost)
        );
        organizer
            .attempts_to(|room| room.set_member_ready(&2, Some((ReadySeat::Observer, vec![0]))));
        assert_eq!(
            organizer.attempts_to(confirm_team(1, 2, true)),
            Err(RoundRejection::TeamNotReady)
        );
        assert!(
            organizer
                .attempts_to(|room| room.join(
                    3,
                    RoomMember::new((), 3, "Third".into(), 0.0),
                    false
                ))
                .is_ok()
        );
        organizer
            .attempts_to(|room| room.as_host(1))
            .unwrap()
            .assign(&3, RosterSlot::TeamOne);
        organizer.attempts_to(|room| {
            room.set_member_ready(&3, Some((ReadySeat::Vehicle(30), vec![30])))
        });
        organizer
            .attempts_to(|room| room.as_host(1))
            .unwrap()
            .assign(&1, RosterSlot::UnassignedFromTeamOne);
        organizer.attempts_to(|room| {
            room.set_member_ready(&2, Some((ReadySeat::Vehicle(20), vec![20])))
        });
        assert_eq!(
            organizer.attempts_to(confirm_team(1, 1, true)),
            Ok(TeamConfirmation::WaitingForOtherTeam)
        );
        assert_eq!(
            organizer.attempts_to(confirm_team(1, 2, true)),
            Err(RoundRejection::HostUnassigned)
        );
        assert!(organizer.asks(|room| room.confirmed_entrants()).is_none());
        organizer
            .attempts_to(|room| room.as_host(1))
            .unwrap()
            .assign(&1, RosterSlot::TeamOne);
        organizer.attempts_to(confirm);
        organizer.attempts_to(|room| room.cancel_preparation());
        organizer.attempts_to(confirm);
    }
}
