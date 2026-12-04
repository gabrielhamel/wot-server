use super::{Tank, tank};
use crate::domain::{armor::ImpactSegment, consumables::*, devices::DeviceStrike};
use std::time::{Duration, Instant};
use wot_shared_kernel::{Device, DeviceHealth};

fn fitted_tank(kind: ConsumableKind, cooldown: u16) -> Tank {
    let mut tank = tank(vec![]);
    tank.consumables.push(Consumable::new(
        ConsumableDefinition {
            id: 7,
            kind,
            quantity: 2,
            reusable: false,
            automatic: false,
            cooldown,
        },
        (7 << 8) | 11,
        1,
    ));
    tank
}

fn damage(tank: &mut Tank, device: Device, now: Instant) {
    let strike = DeviceStrike {
        explosion: false,
        device,
        can_ignite_engine: false,
        health: Some(DeviceHealth {
            maximum: 10,
            repaired: 5,
            repair_seconds: 30.0,
            fire_chance: 0.0,
        }),
        damage: 10,
        impact: ImpactSegment {
            part: 0,
            start: [0; 3],
            end: [0; 3],
        },
    };
    tank.apply_impact_criticals(&[Some(strike)], 0.6, now);
}

#[test]
fn repair_consumes_a_charge_only_when_it_restores_a_module() {
    let now = Instant::now();
    let mut tank = fitted_tank(ConsumableKind::Repair, 5);
    assert_eq!(
        tank.activate_consumable(8, Default::default(), now).err(),
        Some(ConsumableRejection::NotInstalled)
    );
    damage(&mut tank, Device::Crew(2), now);
    assert_eq!(
        tank.activate_consumable(7, Default::default(), now).err(),
        Some(ConsumableRejection::NoEffect)
    );
    assert_eq!(tank.consumables[0].quantity, 2);
    assert!(tank.consumables[0].ready());

    damage(&mut tank, Device::TrackLeft, now);
    let activation = tank
        .activate_consumable(7, Default::default(), now)
        .unwrap();
    assert_eq!(
        activation.effect,
        ConsumableEffect::ModulesRepaired(vec![Device::TrackLeft])
    );
    assert!(activation.cooldown_started);
    assert_eq!(
        tank.consumables[0].ready_at,
        Some(now + Duration::from_secs(5))
    );
    assert!(!tank.condition.disabled(Device::TrackLeft));
    assert!(tank.condition.disabled(Device::Crew(2)));
    damage(&mut tank, Device::TrackLeft, now);
    assert_eq!(
        tank.activate_consumable(7, Default::default(), now).err(),
        Some(ConsumableRejection::NotReady)
    );
    assert_eq!(tank.consumables[0].quantity, 1);
    assert!(tank.condition.disabled(Device::TrackLeft));
    let slot = &mut tank.consumables[0];
    assert!(!slot.finish_cooldown_if_due(now + Duration::from_secs(4)));
    assert!(slot.finish_cooldown_if_due(now + Duration::from_secs(5)));
    assert!(slot.ready());
}

#[test]
fn first_aid_treats_stun_without_an_injury_and_heals_injured_crew() {
    let now = Instant::now();
    let mut tank = fitted_tank(ConsumableKind::Medical, 0);
    let stunned = ActiveVehicleEffects {
        stunned: true,
        on_fire: false,
    };
    assert_eq!(
        tank.activate_consumable(7, stunned, now).unwrap().effect,
        ConsumableEffect::CrewTreated {
            restored: vec![],
            stun_removed: true
        }
    );
    tank.impact_crew_traverse = Some(0.5);
    assert_eq!(
        tank.activate_consumable(7, Default::default(), now).err(),
        Some(ConsumableRejection::NoEffect)
    );
    assert_eq!(tank.impact_crew_traverse, None);
    damage(&mut tank, Device::Crew(2), now);
    damage(&mut tank, Device::TrackLeft, now);
    let activation = tank
        .activate_consumable(7, Default::default(), now)
        .unwrap();
    assert_eq!(
        activation.effect,
        ConsumableEffect::CrewTreated {
            restored: vec![Device::Crew(2)],
            stun_removed: false
        }
    );
    assert!(!activation.cooldown_started);
    assert!(!tank.condition.disabled(Device::Crew(2)));
    assert_eq!(tank.impact_crew_traverse, None);
    assert!(tank.condition.disabled(Device::TrackLeft));
    assert_eq!(tank.consumables[0].quantity, 0);
}

#[test]
fn extinguisher_stops_an_active_fire_and_preserves_a_charge_without_a_fire() {
    let now = Instant::now();
    let mut tank = fitted_tank(ConsumableKind::Extinguisher, 0);
    damage(&mut tank, Device::Fuel, now);
    assert!(tank.condition.burning());
    let burning = ActiveVehicleEffects {
        on_fire: true,
        stunned: false,
    };
    assert_eq!(
        tank.activate_consumable(7, burning, now).unwrap().effect,
        ConsumableEffect::FireExtinguished
    );
    assert!(!tank.condition.burning());
    assert!(tank.condition.disabled(Device::Fuel));
    assert_eq!(
        tank.activate_consumable(7, Default::default(), now).err(),
        Some(ConsumableRejection::NoEffect)
    );
    assert_eq!(tank.consumables[0].quantity, 1);
}
