use crate::domain::{DriveInput, DriveSpeed, Steering, Throttle};
use anyhow::{Context, Result};
use glam::Vec2;
use wot_client as api;
use wot_resources::{NATIONS, ResourceBundle, maps::ArenaLayout};

use crate::{application::Assignment, domain};

pub(super) struct Roster {
    observer_type: Option<i64>,
}

impl Roster {
    pub(super) fn load(resources: &ResourceBundle) -> Self {
        let observer_type = resources
            .vehicle_catalog_with_id("ussr", "Observer")
            .and_then(|(_, id)| {
                let nation = NATIONS.iter().position(|name| *name == "ussr")?;
                Some(
                    (i64::from(u16::try_from(id).ok()?) << 8)
                        | (i64::try_from(nation).ok()? << 4)
                        | 1,
                )
            });
        Self { observer_type }
    }

    pub(super) fn assignment(
        &self,
        started: api::BattleStarted,
        layout: &ArenaLayout,
    ) -> Result<Assignment> {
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
            state: self.state(
                started
                    .state
                    .context("Bot assignment is missing its initial state")?,
            ),
        })
    }

    pub(super) fn state(&self, state: api::State) -> domain::State {
        domain::State {
            active: state.phase == api::RoundPhase::Active,
            roster: state
                .roster
                .into_iter()
                .map(|row| domain::RosterEntry {
                    vehicle: row.vehicle,
                    team: row.team,
                    ready: row.ready,
                    destroyed: row.destroyed,
                    observer: self.observer_type.is_some()
                        && self.observer_type == row.vehicle_type_id,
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
            Action::Aim(point)
            | Action::AimStrategic {
                point,
                relay_camera: false,
            } => Self::AimWorld(point),
            Action::AimStrategic {
                point,
                relay_camera: true,
            } => Self::AimStrategic { point, zoom: 40 },
            Action::BindCamera(vehicle) => Self::BindVehicle(vehicle),
            Action::MoveCamera(position) => Self::MoveObserverCamera(position),
            Action::ArcadeCamera(point) => Self::RemoteCamera {
                point,
                zoom: 12,
                mode: 0,
            },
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
    fn only_a_known_observer_vehicle_enables_camera_relay() {
        let observer = Actor::named("Observer").who_can(Roster {
            observer_type: Some(257),
        });
        let state = api::State {
            roster: [Some(257), Some(513), None]
                .into_iter()
                .map(|vehicle_type_id| api::RosterEntry {
                    vehicle_type_id,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let observed = observer.asks(|roster| roster.state(state));
        assert_eq!(
            observed
                .roster
                .iter()
                .map(|row| row.observer)
                .collect::<Vec<_>>(),
            [true, false, false]
        );
    }

    #[test]
    fn native_contacts_keep_the_mounted_model_only_while_visible() {
        let observer = Actor::named("Observer").who_can(Roster {
            observer_type: None,
        });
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
        let known = observer.asks(|roster| roster.state(state.clone()));
        assert_eq!(known.visible[0].appearance, Some(model));
        assert!(known.visible[0].immobilized);

        state.visible.clear();
        state.minimap.push(api::MinimapContact {
            vehicle: 10,
            x_metres: -1,
            z_metres: 5,
            health: 42,
        });
        let distant = observer.asks(|roster| roster.state(state));
        assert!(distant.visible.is_empty());
        assert_eq!(distant.minimap[0].position, Vec2::new(-1.0, 5.0));
    }
}
