use std::collections::HashMap;

use super::Bot;
use crate::domain::TeamView;

const MAX_TEAM_POSE_AGE_TICKS: u32 = 10;

pub(crate) fn team_view(bots: &HashMap<(u32, u32), Bot>, key: (u32, u32), tick: u32) -> TeamView {
    let mut view = TeamView::default();
    let Some(team) = bots
        .get(&key)
        .and_then(|bot| bot.assignment.state.active_team(key.1))
    else {
        return view;
    };
    for (&(battle, entity), ally) in bots {
        let state = &ally.assignment.state;
        if battle != key.0
            || entity == key.1
            || !state.active
            || state.active_team(entity) != Some(team)
            || state.own.as_ref().is_none_or(|own| own.health <= 0)
        {
            continue;
        }
        let Some((observed, position)) = ally.last_pose else {
            continue;
        };
        if observed.abs_diff(tick) > MAX_TEAM_POSE_AGE_TICKS {
            continue;
        }
        view.positions.insert(entity, position);
        if let Some(target) = ally.controller.target() {
            *view.targets.entry(target).or_default() += 1;
        }
        for contact in state.visible.iter().filter(|contact| contact.health > 0) {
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
        domain::{Layout, Loadout},
    };
    use glam::Vec2;
    use wot_bot_protocol as api;

    fn assigned(entity: u32, team: u32, tick: u32, visible: u32) -> Bot {
        let state = api::State {
            phase: api::RoundPhase::Active as i32,
            roster: vec![api::RosterEntry {
                vehicle: entity,
                team,
                ready: true,
                ..Default::default()
            }],
            own: Some(api::OwnVehicle {
                health: 1,
                ..Default::default()
            }),
            visible: vec![api::VehicleContact {
                vehicle: visible,
                health: 1,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut bot = Bot::new(Assignment {
            state: state.into(),
            map: (1, "test".into()),
            layout: Layout {
                bounds: [Vec2::ZERO; 2],
                spawns: [Vec2::ZERO; 2],
            },
            loadout: Loadout::default(),
        });
        bot.last_pose = Some((tick, Vec2::splat(entity as f32)));
        bot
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
        let view = team_view(&bots, (1, 10), 50);
        assert_eq!(view.positions, HashMap::from([(11, Vec2::splat(11.0))]));
        assert_eq!(view.sightings, HashMap::from([(91, 1)]));
        bots.get_mut(&(1, 11))
            .unwrap()
            .assignment
            .state
            .own
            .as_mut()
            .unwrap()
            .health = 0;
        assert!(team_view(&bots, (1, 10), 50).sightings.is_empty());
        bots.remove(&(1, 11));
        assert!(team_view(&bots, (1, 10), 50).positions.is_empty());
    }
}
