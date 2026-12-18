use crate::domain::{DriveInput, DriveSpeed, Steering, Throttle};
use anyhow::{Context, Result};
use glam::Vec2;
use wot_client as api;
use wot_resources::maps::ArenaLayout;

use crate::{application::Assignment, domain};

pub(crate) fn assignment(started: api::BattleStarted, layout: &ArenaLayout) -> Result<Assignment> {
    started
        .loadout
        .context("Bot assignment is missing its loadout")?;
    Ok(Assignment {
        map_id: started.map_id,
        layout: domain::Layout {
            bounds: layout.bounds,
            spawns: layout.spawns,
        },
        loadout: domain::Loadout::default(),
        state: started
            .state
            .context("Bot assignment is missing its initial state")?
            .into(),
    })
}

impl From<api::State> for domain::State {
    fn from(state: api::State) -> Self {
        Self {
            active: state.phase == api::RoundPhase::Active,
            roster: state
                .roster
                .into_iter()
                .map(|row| domain::RosterEntry {
                    vehicle: row.vehicle,
                    team: row.team,
                    ready: row.ready,
                    destroyed: row.destroyed,
                    observer: row.vehicle_type_id.is_none(),
                })
                .collect(),
            own: state.own.map(|own| domain::OwnVehicle {
                gun_locked: own.gun_locked,
                health: own.health,
                selected_shell: own.selected_shell,
                available_shells: own
                    .shells
                    .iter()
                    .filter(|round| round.remaining > 0)
                    .map(|round| round.shell)
                    .collect(),
                loaded_shells: own
                    .shells
                    .into_iter()
                    .filter(|round| round.remaining > 0 && round.loaded > 0)
                    .map(|round| round.shell)
                    .collect(),
                reload_ends_at_ms: own.reload_timers.first().and_then(|timer| timer.ends_at_ms),
            }),
            visible: state
                .visible
                .into_iter()
                .map(|contact| domain::Contact {
                    vehicle: contact.vehicle,
                    health: contact.health,
                    appearance: contact.appearance,
                    immobilized: contact.broken_tracks.into_iter().any(|broken| broken),
                })
                .collect(),
            minimap: state
                .minimap
                .into_iter()
                .map(|contact| domain::MinimapContact {
                    vehicle: contact.vehicle,
                    health: contact.health,
                    position: Vec2::new(contact.x_metres as f32, contact.z_metres as f32),
                })
                .collect(),
        }
    }
}

impl From<api::Poses> for domain::Poses {
    fn from(poses: api::Poses) -> Self {
        Self {
            teammates: domain::TeamView::default(),
            tick: poses.tick,
            own: poses.own.map(pose),
            visible: poses.visible.into_iter().map(pose).collect(),
            motion: None,
            aim_fixed: poses.own_fixed_aim.is_some(),
        }
    }
}

impl From<crate::application::Action> for api::Action {
    fn from(action: crate::application::Action) -> Self {
        use crate::application::Action;
        match action {
            Action::SelectShell(shell) => Self::SelectShell(shell),
            Action::Drive(drive) => Self::Drive(drive_command(drive)),
            Action::Aim(point) => Self::AimWorld(point),
            Action::AimStrategic(point) => Self::AimStrategic { point, zoom: 40 },
            Action::Fire => Self::Fire,
        }
    }
}

fn pose(value: api::Pose) -> domain::Pose {
    domain::Pose {
        vehicle: value.vehicle,
        position: value.position,
        roll: value.roll,
        pitch: value.pitch,
        yaw: value.yaw,
        gun_yaw: value.gun_yaw,
        gun_pitch: value.gun_pitch,
        ..Default::default()
    }
}

fn drive_command(drive: DriveInput) -> api::Drive {
    let throttle = match drive.throttle {
        Throttle::Neutral => api::Throttle::Neutral,
        Throttle::Forward => api::Throttle::Forward,
        Throttle::Reverse => api::Throttle::Reverse,
    };
    let steering = match drive.steering {
        Steering::Straight => api::Steering::Straight,
        Steering::Left => api::Steering::Left,
        Steering::Right => api::Steering::Right,
    };
    let speed = match drive.speed {
        DriveSpeed::Full => api::DriveSpeed::Full,
        DriveSpeed::Half => api::DriveSpeed::Half,
    };
    api::Drive {
        throttle,
        steering,
        speed,
        brake: drive.brake,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn native_contacts_keep_the_mounted_model_only_while_visible() {
        let observer = Actor::named("Observer").who_can(domain::State::from);
        let model = api::VehicleAppearance {
            nation: 2,
            type_id: 258,
            chassis: 5,
            turret: 400,
            gun: 1024,
        };
        let mut state = api::State {
            phase: api::RoundPhase::Active,
            visible: vec![api::VehicleContact {
                vehicle: 10,
                appearance: Some(model),
                broken_tracks: vec![false, true],
                ..Default::default()
            }],
            ..Default::default()
        };
        let known = observer.reads(state.clone());
        assert_eq!(known.visible[0].appearance, Some(model));
        assert!(known.visible[0].immobilized);

        state.visible.clear();
        state.minimap.push(api::MinimapContact {
            vehicle: 10,
            x_metres: -1,
            z_metres: 5,
            health: 42,
        });
        let distant = observer.reads(state);
        assert!(distant.visible.is_empty());
        assert_eq!(distant.minimap[0].position, Vec2::new(-1.0, 5.0));
    }
}
