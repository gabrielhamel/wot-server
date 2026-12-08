use super::*;
use crate::domain::{ReadySeat, RosterSlot, TeamConfirmation};

type Rooms = TrainingRooms<u8, (), ()>;

fn settings() -> TrainingRoomSettings {
    TrainingRoomSettings::new(1, 600, true, "Training").unwrap()
}

fn member(key: u8) -> RoomMember<()> {
    RoomMember::new((), key.into(), format!("Player {key}"), 0.0)
}

fn create_room(rooms: &mut Rooms, host: u8) -> u32 {
    let RoomCreation::Created(id) = rooms.create(settings(), host, member(host)).unwrap() else {
        panic!("Expected a new room");
    };
    id
}

#[test]
fn retrying_a_join_preserves_the_confirmed_roster_even_after_consuming_an_invitation() {
    let mut rooms = Rooms::default();
    let id = create_room(&mut rooms, 1);
    rooms
        .get_mut(&id)
        .unwrap()
        .as_host(1)
        .unwrap()
        .invite(2, ());
    assert_eq!(
        rooms.join(id, 2, member(2), true),
        Ok(RoomAdmission::Joined {
            had_invitation: true
        })
    );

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

    assert_eq!(
        rooms.join(id, 2, member(2), true),
        Ok(RoomAdmission::AlreadyJoined)
    );
    assert_eq!(
        rooms.create(settings(), 1, member(1)),
        Ok(RoomCreation::AlreadyHosting(id))
    );
    let room = rooms.room_for(&2).unwrap();
    assert_eq!(room.members().len(), 2);
    assert_eq!(room.members()[&2].ready_vehicle(), Some([20].as_slice()));
    assert_eq!(room.confirmed_entrants().unwrap().len(), 2);
}

#[test]
fn rejects_a_second_room_until_the_guest_leaves_or_is_kicked() {
    let mut rooms = Rooms::default();
    let first = create_room(&mut rooms, 1);
    let second = create_room(&mut rooms, 2);
    rooms.join(first, 3, member(3), false).unwrap();
    assert_eq!(
        rooms.join(second, 3, member(3), false),
        Err(JoinRejection::AlreadyInRoom)
    );
    assert_eq!(
        rooms.create(settings(), 3, member(3)),
        Err(CreateRejection::AlreadyInRoom)
    );
    assert!(matches!(
        rooms.kick(3, Some(1)),
        Err(KickRejection::NotHost)
    ));
    assert_eq!(rooms.room_for(&3).unwrap().id(), first);
    assert!(matches!(rooms.leave(&3), Some((id, RoomDeparture::MemberLeft(_))) if id == first));
    rooms.join(second, 3, member(3), false).unwrap();
    assert!(matches!(rooms.kick(2, Some(3)), Ok((id, 3, _)) if id == second));
    rooms.join(first, 3, member(3), false).unwrap();
}

#[test]
fn closing_the_hosts_room_releases_every_member() {
    let mut rooms = Rooms::default();
    let id = create_room(&mut rooms, 1);
    for guest in [2, 3] {
        rooms.join(id, guest, member(guest), false).unwrap();
    }
    assert!(
        matches!(rooms.leave(&1), Some((closed, RoomDeparture::RoomClosed(_))) if closed == id)
    );
    assert!(rooms.is_empty());
    let next = create_room(&mut rooms, 3);
    rooms.join(next, 1, member(1), false).unwrap();
    rooms.join(next, 2, member(2), false).unwrap();
    assert_eq!(rooms.get(&next).unwrap().members().len(), 3);
}
