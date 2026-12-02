use crate::domain::{DriveInput, DriveSpeed, Steering, Throttle};
use anyhow::{Context, Result};
use glam::{Vec2, Vec3, Vec3Swizzles};
use wot_bot_protocol as api;

use crate::{application::Assignment, domain};

pub(crate) fn assignment(started: api::BattleStarted) -> Result<Assignment> {
    let layout = started
        .layout
        .context("Bot assignment is missing the map layout")?;
    let [first, second] = layout.team_spawns.as_slice() else {
        anyhow::bail!("Bot assignment must contain two team spawns");
    };
    Ok(Assignment {
        map: (started.map_id, started.map_resource),
        layout: domain::Layout {
            bounds: [
                vector(layout.min.context("Bot map has no minimum bounds")?).xz(),
                vector(layout.max.context("Bot map has no maximum bounds")?).xz(),
            ],
            spawns: [vector(*first).xz(), vector(*second).xz()],
        },
        loadout: started
            .loadout
            .context("Bot assignment is missing its loadout")?
            .into(),
        state: started
            .state
            .context("Bot assignment is missing its initial state")?
            .into(),
    })
}

impl From<api::State> for domain::State {
    fn from(state: api::State) -> Self {
        Self {
            active: state.phase == api::RoundPhase::Active as i32,
            roster: state
                .roster
                .into_iter()
                .map(|row| domain::RosterEntry {
                    vehicle: row.vehicle,
                    team: row.team,
                    ready: row.ready,
                    observer: row.observer,
                })
                .collect(),
            own: state.own.map(|own| domain::OwnVehicle {
                overturn_active: matches!(
                    own.overturn,
                    Some(
                        api::own_vehicle::Overturn::OverturnEndsAtMs(_)
                            | api::own_vehicle::Overturn::Blocked(_)
                    )
                ),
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
                    appearance: contact.appearance.and_then(appearance),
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
        }
    }
}

impl From<api::Loadout> for domain::Loadout {
    fn from(loadout: api::Loadout) -> Self {
        let pitch_limit = |point: api::PitchLimit| domain::PitchLimit {
            yaw_fraction: point.yaw_fraction,
            radians: point.radians,
        };
        Self {
            gun_yaw_limits: loadout.gun_yaw_min.zip(loadout.gun_yaw_max),
            artillery: false,
            shell_ranges: loadout
                .shell_ranges
                .into_iter()
                .map(|shell| domain::ShellRange {
                    shell: shell.shell,
                    metres: shell.metres,
                    speed_mps: shell.speed_mps,
                    gravity_mps2: shell.gravity_mps2,
                    ..Default::default()
                })
                .collect(),
            gun_min_pitch: loadout.gun_min_pitch.into_iter().map(pitch_limit).collect(),
            gun_max_pitch: loadout.gun_max_pitch.into_iter().map(pitch_limit).collect(),
            gun_pivot: loadout.gun_pivot.map(vector),
            shot_position: loadout.shot_position.map(vector),
            track_half_width: loadout.track_half_width,
        }
    }
}

impl From<crate::application::Command> for api::Command {
    fn from(command: crate::application::Command) -> Self {
        use api::command::Action;
        let action = match command.action {
            crate::application::Action::SelectShell(shell) => Action::SelectShell(shell),
            crate::application::Action::Drive(drive) => Action::Drive(drive_command(drive)),
            crate::application::Action::Aim(point) => Action::AimWorld(world_point(point)),
            crate::application::Action::AimStrategic(point) => {
                Action::AimStrategic(api::StrategicAim {
                    point: Some(world_point(point)),
                    zoom: 40,
                })
            }
            crate::application::Action::Fire => Action::Fire(api::Empty {}),
        };
        Self {
            seat: Some(api::Seat {
                battle_id: command.battle,
                bot_id: command.bot,
            }),
            request_id: command.request,
            action: Some(action),
            traceparent: None,
        }
    }
}

fn appearance(value: api::VehicleAppearance) -> Option<wot_resources::catalog::VehicleAppearance> {
    let nation = u8::try_from(value.nation).ok()?;
    wot_resources::NATIONS.get(usize::from(nation))?;
    Some(wot_resources::catalog::VehicleAppearance {
        nation,
        type_id: u16::try_from(value.type_id).ok()?,
        chassis: u16::try_from(value.chassis).ok()?,
        turret: u16::try_from(value.turret).ok()?,
        gun: u16::try_from(value.gun).ok()?,
    })
}

fn pose(value: api::Pose) -> domain::Pose {
    domain::Pose {
        vehicle: value.vehicle,
        position: value.position.map(vector),
        roll: value.roll,
        pitch: value.pitch,
        yaw: value.yaw,
        gun_yaw: value.gun_yaw,
        gun_pitch: value.gun_pitch,
        ..Default::default()
    }
}

fn world_point(point: Vec3) -> api::Vector3 {
    api::Vector3 {
        x: point.x,
        y: point.y,
        z: point.z,
    }
}

fn vector(value: api::Vector3) -> Vec3 {
    Vec3::new(value.x, value.y, value.z)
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
        throttle: throttle.into(),
        steering: steering.into(),
        speed: speed.into(),
        brake: drive.brake,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_or_out_of_range_appearance_falls_back_without_truncating_the_ids() {
        let wire = api::VehicleAppearance {
            nation: 2,
            type_id: 258,
            chassis: 5,
            turret: 400,
            gun: 1024,
        };
        let model = appearance(wire).unwrap();
        assert_eq!(
            (
                model.nation,
                model.type_id,
                model.chassis,
                model.turret,
                model.gun
            ),
            (2, 258, 5, 400, 1024)
        );
        assert!(appearance(api::VehicleAppearance { nation: 31, ..wire }).is_none());
        assert!(
            appearance(api::VehicleAppearance {
                turret: 65_536,
                ..wire
            })
            .is_none()
        );
    }
}
