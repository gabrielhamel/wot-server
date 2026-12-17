use super::*;
use crate::domain::{ReadySeat, RosterSlot, TeamConfirmation};
use wot_screenplay::Actor;

type Rooms = TrainingRooms<u8, (), ()>;

fn settings() -> TrainingRoomSettings {
    TrainingRoomSettings::new(1, 600, true, "Training").unwrap()
}

fn member(key: u8) -> RoomMember<()> {
    RoomMember::new((), key.into(), format!("Player {key}"), 0.0)
}

fn host_room(host: u8) -> impl FnOnce(&mut Rooms) -> u32 {
    move |rooms| {
        let RoomCreation::Created(id) = rooms.create(settings(), host, member(host)).unwrap()
        else {
            panic!("Expected a new room");
        };
        id
    }
}

fn invite_guest(id: u32, host: u8, guest: u8) -> impl FnOnce(&mut Rooms) {
    move |rooms| {
        rooms
            .get_mut(&id)
            .unwrap()
            .as_host(host)
            .unwrap()
            .invite(guest.into(), ());
    }
}

fn join_room(
    id: u32,
    guest: u8,
) -> impl FnOnce(&mut Rooms) -> Result<RoomAdmission, JoinRejection> {
    move |rooms| rooms.join(id, guest, member(guest), false)
}

fn accept_invitation(
    id: u32,
    guest: u8,
) -> impl FnOnce(&mut Rooms) -> Result<RoomAdmission, JoinRejection> {
    move |rooms| rooms.join(id, guest, member(guest), true)
}

fn confirm_roster(id: u32) -> impl FnOnce(&mut Rooms) {
    move |rooms| {
        let room = rooms.get_mut(&id).unwrap();
        room.as_host(1).unwrap().assign(&1, RosterSlot::TeamOne);
        room.as_host(1).unwrap().assign(&2, RosterSlot::TeamTwo);
        room.set_member_ready(&1, Some((ReadySeat::Vehicle(10), vec![10])));
        room.set_member_ready(&2, Some((ReadySeat::Vehicle(20), vec![20])));
        assert_eq!(
            room.confirm_team(1, 1, true),
            Ok(TeamConfirmation::WaitingForOtherTeam)
        );
        assert_eq!(
            room.confirm_team(1, 2, true),
            Ok(TeamConfirmation::RoundReady)
        );
    }
}

#[test]
fn retrying_a_join_preserves_the_confirmed_roster_even_after_consuming_an_invitation() {
    let mut organizer = Actor::named("Training organizer").who_can(Rooms::default());
    let id = organizer.attempts_to(host_room(1));
    organizer.attempts_to(invite_guest(id, 1, 2));
    assert_eq!(
        organizer.attempts_to(accept_invitation(id, 2)),
        Ok(RoomAdmission::Joined {
            had_invitation: true
        })
    );

    organizer.attempts_to(confirm_roster(id));
    assert_eq!(
        organizer.attempts_to(accept_invitation(id, 2)),
        Ok(RoomAdmission::AlreadyJoined)
    );
    assert_eq!(
        organizer.attempts_to(|rooms| rooms.create(settings(), 1, member(1))),
        Ok(RoomCreation::AlreadyHosting(id))
    );
    let room = organizer.asks(|rooms| rooms.room_for(&2)).unwrap();
    assert_eq!(room.members().len(), 2);
    assert_eq!(room.members()[&2].ready_vehicle(), Some([20].as_slice()));
    assert_eq!(room.confirmed_entrants().unwrap().len(), 2);
}

#[test]
fn rejects_a_second_room_until_the_guest_leaves_or_is_kicked() {
    let mut organizer = Actor::named("Training organizer").who_can(Rooms::default());
    let first = organizer.attempts_to(host_room(1));
    let second = organizer.attempts_to(host_room(2));
    organizer.attempts_to(join_room(first, 3)).unwrap();
    assert_eq!(
        organizer.attempts_to(join_room(second, 3)),
        Err(JoinRejection::AlreadyInRoom)
    );
    assert_eq!(
        organizer.attempts_to(|rooms| rooms.create(settings(), 3, member(3))),
        Err(CreateRejection::AlreadyInRoom)
    );
    assert!(matches!(
        organizer.attempts_to(|rooms| rooms.kick(3, Some(1))),
        Err(KickRejection::NotHost)
    ));
    assert_eq!(
        organizer.asks(|rooms| rooms.room_for(&3)).unwrap().id(),
        first
    );
    assert!(
        matches!(organizer.attempts_to(|rooms| rooms.leave(&3)), Some((id, RoomDeparture::MemberLeft(_))) if id == first)
    );
    organizer.attempts_to(join_room(second, 3)).unwrap();
    assert!(
        matches!(organizer.attempts_to(|rooms| rooms.kick(2, Some(3))), Ok((id, 3, _)) if id == second)
    );
    organizer.attempts_to(join_room(first, 3)).unwrap();
}

#[test]
fn closing_the_hosts_room_releases_every_member() {
    let mut organizer = Actor::named("Training organizer").who_can(Rooms::default());
    let id = organizer.attempts_to(host_room(1));
    for guest in [2, 3] {
        organizer.attempts_to(join_room(id, guest)).unwrap();
    }
    assert!(
        matches!(organizer.attempts_to(|rooms| rooms.leave(&1)), Some((closed, RoomDeparture::RoomClosed(_))) if closed == id)
    );
    assert!(organizer.asks(|rooms| rooms.is_empty()));
    let next = organizer.attempts_to(host_room(3));
    organizer.attempts_to(join_room(next, 1)).unwrap();
    organizer.attempts_to(join_room(next, 2)).unwrap();
    assert_eq!(
        organizer
            .asks(|rooms| rooms.get(&next))
            .unwrap()
            .members()
            .len(),
        3
    );
}
