use super::*;
use wot_platform::mercury::app::client::element::arena::{AvatarPosition, SetVehicle};

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn postmortem_attachment_and_hud_follow_only_the_selected_tank() {
    let (_, mut battle, wire) = projectile_battle(&[1, 1, 1, 2]);
    battle.players.get_mut(&SHOOTER).unwrap().tank.health = 0;
    let mut delivery = ImpactDelivery::default();
    let follow = |battle: &mut Battle, delivery: &mut ImpactDelivery, vehicle| {
        assert_eq!(
            battle.spectate(delivery, &wire, SHOOTER, vehicle, "requested"),
            "spectating"
        );
    };
    follow(&mut battle, &mut delivery, 22);
    let by_kind = |kind| {
        delivery
            .track_updates
            .iter()
            .filter(move |(recipient, id, _)| *recipient == SHOOTER && *id == kind)
            .map(|(_, _, bytes)| bytes.as_slice())
    };
    let parents: Vec<_> = by_kind(SetVehicle::ID)
        .map(|p| <SetVehicle as Codec<()>>::read(&mut &p[..], &()).unwrap())
        .collect();
    assert_eq!(
        parents
            .iter()
            .map(|p| (p.passenger_id, p.vehicle_id))
            .collect::<Vec<_>>(),
        [(11, 0), (11, 22)]
    );
    let poses: Vec<_> = by_kind(AvatarPosition::ID)
        .map(|p| <AvatarPosition as Codec<()>>::read(&mut &p[..], &()).unwrap())
        .collect();
    assert_eq!(poses[0].position, battle.players[&VICTIM].vehicle.position);
    assert_eq!(poses[1].position, Vec3::ZERO);
    let hud = by_kind(NrlCreateNode::ID)
        .find(|bytes| bytes.get(5..9) == Some(22u32.to_le_bytes().as_slice()))
        .unwrap();
    let observed_root = u16::from_be_bytes(hud[0..2].try_into().unwrap());
    assert_eq!(delivery.observer_huds.following(VICTIM), [SHOOTER]);

    delivery.track_updates.clear();
    wire.publish_own_health(&mut delivery, VICTIM, 22, 65, 0)
        .unwrap();
    let records: Vec<_> = delivery
        .track_updates
        .iter()
        .filter(|(_, id, _)| *id == NrlData::ID)
        .collect();
    assert_eq!(records.len(), 2);
    assert_eq!((records[0].0, records[1].0), (VICTIM, SHOOTER));
    assert_ne!(records[0].2[..2], records[1].2[..2]);
    assert_eq!(records[0].2[2..], records[1].2[2..]);

    delivery.track_updates.clear();
    follow(&mut battle, &mut delivery, 32);
    assert!(
        delivery
            .track_updates
            .iter()
            .any(|(peer, kind, data)| *peer == SHOOTER
                && *kind == NrlData::ID
                && data == &observed_root.to_be_bytes())
    );
    assert!(delivery.observer_huds.following(VICTIM).is_empty());
    assert_eq!(delivery.observer_huds.following(NEARBY_VICTIM), [SHOOTER]);
    follow(&mut battle, &mut delivery, 32);
    assert_eq!(delivery.observer_huds.following(NEARBY_VICTIM), [SHOOTER]);
    follow(&mut battle, &mut delivery, 0);
    assert!(delivery.observer_huds.following(NEARBY_VICTIM).is_empty());
}
