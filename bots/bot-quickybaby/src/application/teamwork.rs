use std::collections::HashMap;

use super::Bot;
use crate::domain::TeamView;

const MAX_TEAM_POSE_AGE_TICKS: u32 = 10;

pub(crate) fn team_view(bots: &HashMap<(u32, u32), Bot>, key: (u32, u32), tick: u32) -> TeamView {
    let mut view = TeamView::default();
    let Some(viewer) = bots.get(&key).map(|bot| &bot.assignment.state) else {
        return view;
    };
    let Some(team) = viewer.active_team(key.1) else {
        return view;
    };
    if !viewer.active || viewer.own.as_ref().is_none_or(|own| own.health <= 0) {
        return view;
    }
    let known_enemy = |entity| {
        viewer
            .active_team(entity)
            .is_some_and(|other| other != team)
            && viewer.has_live_contact(entity)
    };
    for (&(battle, entity), ally) in bots {
        let state = &ally.assignment.state;
        if battle != key.0
            || entity == key.1
            || viewer.active_team(entity) != Some(team)
            || !viewer.has_live_contact(entity)
            || !state.active
            || state.active_team(entity) != Some(team)
            || state.own.as_ref().is_none_or(|own| own.health <= 0)
        {
            continue;
        }
        let Some(observed) = ally.last_hull.map(|pose| pose.tick) else {
            continue;
        };
        if tick
            .checked_sub(observed)
            .is_none_or(|age| age > MAX_TEAM_POSE_AGE_TICKS)
        {
            continue;
        }
        view.members += 1;
        if let Some(target) = ally
            .controller
            .target()
            .filter(|&entity| known_enemy(entity))
        {
            *view.targets.entry(target).or_default() += 1;
        }
        for contact in state
            .visible
            .iter()
            .filter(|contact| contact.health > 0 && known_enemy(contact.vehicle))
        {
            *view.sightings.entry(contact.vehicle).or_default() += 1;
        }
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        application::Assignment,
        domain::{Contact, Layout, Loadout, OwnVehicle, RosterEntry, State},
    };
    use glam::Vec2;
    use wot_screenplay::Actor;

    fn assigned(entity: u32, team: u32, tick: u32, visible: u32) -> Bot {
        let state = State {
            active: true,
            roster: vec![RosterEntry {
                vehicle: entity,
                team,
                ready: true,
                destroyed: false,
                observer: false,
            }],
            own: Some(OwnVehicle {
                health: 1,
                gun_locked: false,
                selected_shell: 1,
                available_shells: vec![1],
                loaded_shells: vec![],
                reload_ends_at_ms: None,
            }),
            visible: vec![Contact {
                vehicle: visible,
                health: 1,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut bot = Bot::new(Assignment {
            state,
            map_id: 1,
            layout: Layout {
                bounds: [Vec2::ZERO; 2],
                spawns: [Vec2::ZERO; 2],
            },
            loadout: Loadout::default(),
        });
        bot.last_hull = Some(super::super::HullSample {
            tick,
            position: glam::Vec3::ZERO,
            rotation: glam::Quat::IDENTITY,
        });
        bot
    }

    fn available_sightings(bots: &HashMap<(u32, u32), Bot>) -> TeamView {
        team_view(bots, (1, 10), 50)
    }

    #[test]
    fn only_live_recent_seats_in_the_same_battle_and_team_share_sightings() {
        let mut bots = HashMap::from([
            ((1, 10), assigned(10, 1, 50, 90)),
            ((1, 11), assigned(11, 1, 49, 91)),
            ((1, 12), assigned(12, 2, 50, 92)),
            ((2, 11), assigned(11, 1, 50, 93)),
            ((1, 13), assigned(13, 1, 20, 94)),
        ]);
        let viewer = &mut bots.get_mut(&(1, 10)).unwrap().assignment.state;
        for (vehicle, team, observer) in [
            (11, 1, false),
            (12, 2, false),
            (13, 1, false),
            (14, 1, true),
            (15, 1, false),
            (91, 2, false),
            (92, 2, false),
            (93, 2, false),
            (94, 2, false),
        ] {
            viewer.roster.push(crate::domain::RosterEntry {
                vehicle,
                team,
                observer,
                destroyed: false,
                ready: true,
            });
            if vehicle != 15 {
                viewer.visible.push(crate::domain::Contact {
                    vehicle,
                    health: 1,
                    ..Default::default()
                });
            }
        }
        bots.insert((1, 14), assigned(14, 1, 50, 93));
        bots.insert((1, 15), assigned(15, 1, 50, 92));
        // A forwarded sighting cannot introduce an enemy missing from this seat's contacts.
        bots.get_mut(&(1, 11))
            .unwrap()
            .assignment
            .state
            .visible
            .push(crate::domain::Contact {
                vehicle: 95,
                health: 1,
                ..Default::default()
            });
        let mut viewer = Actor::named("Vehicle 10").who_can(bots);
        let view = viewer.asks(available_sightings);
        assert_eq!(view.members, 1);
        assert_eq!(view.sightings, HashMap::from([(91, 1)]));
        viewer.attempts_to(|bots| {
            bots.get_mut(&(1, 11))
                .unwrap()
                .assignment
                .state
                .own
                .as_mut()
                .unwrap()
                .health = 0
        });
        assert!(viewer.asks(available_sightings).sightings.is_empty());
        viewer.attempts_to(|bots| bots.remove(&(1, 11)));
        assert_eq!(viewer.asks(available_sightings).members, 0);
    }
}
