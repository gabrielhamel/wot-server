use crate::application::bots as bot;
use wot_bot_protocol as api;

pub(super) fn command(request: api::Command) -> Option<bot::BotCommand> {
    use api::command::Action;
    let action = match request.action? {
        Action::Drive(value) => bot::BotAction::Drive(bot::DriveInput {
            throttle: match api::Throttle::try_from(value.throttle).ok()? {
                api::Throttle::Neutral => bot::Throttle::Neutral,
                api::Throttle::Forward => bot::Throttle::Forward,
                api::Throttle::Reverse => bot::Throttle::Reverse,
            },
            steering: match api::Steering::try_from(value.steering).ok()? {
                api::Steering::Straight => bot::Steering::Straight,
                api::Steering::Left => bot::Steering::Left,
                api::Steering::Right => bot::Steering::Right,
            },
            speed: match api::DriveSpeed::try_from(value.speed).ok()? {
                api::DriveSpeed::Full => bot::DriveSpeed::Full,
                api::DriveSpeed::Half => bot::DriveSpeed::Half,
                api::DriveSpeed::Quarter => bot::DriveSpeed::Quarter,
            },
            brake: value.brake,
        }),
        Action::AimStrategic(aim) => bot::BotAction::AimStrategic {
            point: finite_point(aim.point?)?,
            zoom: u8::try_from(aim.zoom).ok()?,
        },
        Action::AimWorld(point) => bot::BotAction::AimWorld(finite_point(point)?),
        Action::AimRelative(point) => bot::BotAction::AimRelative(finite_point(point)?),
        Action::AimAngles(angles) if angles.yaw.is_finite() && angles.pitch.is_finite() => {
            bot::BotAction::AimAngles {
                yaw: angles.yaw,
                pitch: angles.pitch,
            }
        }
        Action::AimAngles(_) => return None,
        Action::Fire(_) => bot::BotAction::Fire,
        Action::SelectShell(shell) => bot::BotAction::SelectShell(shell),
        Action::QueueShell(shell) => bot::BotAction::QueueShell(shell),
        Action::Reload(_) => bot::BotAction::Reload,
        Action::ServerGunMarker(enabled) => bot::BotAction::SetServerGunMarker(enabled),
        Action::InspectVehicle(target) => bot::BotAction::InspectVehicle(target),
        Action::LeaveBattle(_) => bot::BotAction::LeaveBattle,
    };
    Some(bot::BotCommand {
        request_id: request.request_id,
        action,
    })
}

fn finite_point(value: api::Vector3) -> Option<[f32; 3]> {
    let point = [value.x, value.y, value.z];
    point.into_iter().all(f32::is_finite).then_some(point)
}

pub(super) fn event(value: bot::BotEvent) -> api::server_message::Message {
    use api::server_message::Message;
    match value {
        bot::BotEvent::Snapshot(snapshot) => {
            let bot::BotSnapshot {
                map_id,
                map_resource,
                state,
                poses,
                loadout,
                bounds,
                team_spawns,
                ..
            } = *snapshot;
            let [min, max] = bounds;
            let horizontal = |[x, z]: [f32; 2]| vector([x, 0.0, z]);
            let fittings = loadout.fittings;
            let pitch = |(yaw_fraction, radians)| api::PitchLimit {
                yaw_fraction,
                radians,
            };
            Message::BattleStarted(api::BattleStarted {
                map_id,
                map_resource,
                state: Some(state_message(state)),
                poses: Some(poses_message(poses)),
                loadout: Some(api::Loadout {
                    artillery: loadout.artillery,
                    vehicle_type_id: loadout.vehicle_type_id,
                    vehicle_descriptor: loadout.descriptor,
                    outfit: loadout.outfit,
                    crew_size: loadout.crew_size,
                    gun_yaw_min: loadout.gun_yaw_limits.map(|[min, _]| min),
                    gun_yaw_max: loadout.gun_yaw_limits.map(|[_, max]| max),
                    shell_ranges: loadout
                        .shell_ranges
                        .into_iter()
                        .map(|shell| api::ShellRange {
                            shell: shell.shell,
                            metres: shell.metres,
                            speed_mps: shell.speed_mps,
                            gravity_mps2: shell.gravity_mps2,
                            family: match shell.family {
                                bot::BotShellFamily::Unspecified => api::ShellFamily::Unspecified,
                                bot::BotShellFamily::Ap => api::ShellFamily::Ap,
                                bot::BotShellFamily::He => api::ShellFamily::He,
                                bot::BotShellFamily::Heat => api::ShellFamily::Heat,
                            }
                            .into(),
                            penetration_near_mm: shell.penetration_mm[0],
                            penetration_far_mm: shell.penetration_mm[1],
                            obstacle_damage_hp: shell.obstacle_damage_hp,
                            obstacle_penetration: shell.obstacle_penetration,
                            obstacle_penetration_loss_mm: shell.obstacle_penetration_loss_mm,
                        })
                        .collect(),
                    fittings: Some(api::InstalledFittings {
                        chassis: fittings.chassis,
                        turret: fittings.turret,
                        gun: fittings.gun,
                        engine: fittings.engine,
                        fuel_tank: fittings.fuel_tank,
                        radio: fittings.radio,
                        equipment: fittings.equipment,
                        consumables: fittings.consumables,
                        directive: fittings.directive,
                    }),
                    gun_min_pitch: loadout.gun_min_pitch.into_iter().map(pitch).collect(),
                    gun_max_pitch: loadout.gun_max_pitch.into_iter().map(pitch).collect(),
                    gun_pivot: Some(vector(loadout.gun_pivot)),
                    shot_position: Some(vector(loadout.shot_position)),
                    track_half_width: loadout.track_half_width,
                }),
                layout: Some(api::MapLayout {
                    min: Some(horizontal(min)),
                    max: Some(horizontal(max)),
                    team_spawns: team_spawns.into_iter().map(horizontal).collect(),
                }),
            })
        }
        bot::BotEvent::CommandResult {
            request_id,
            tick,
            outcome,
        } => Message::CommandResult(api::CommandResult {
            request_id,
            tick: Some(tick),
            outcome: outcome.into(),
            traceparent: None,
        }),
        bot::BotEvent::State { tick, state } => Message::StateChanged(api::StateChanged {
            tick,
            state: Some(state_message(*state)),
        }),
        bot::BotEvent::SceneryChanged { tick, fragments } => {
            Message::SceneryChanged(api::SceneryChanged {
                tick,
                fragments: fragments
                    .into_iter()
                    .map(|part| api::FragmentHealth {
                        object: Some(match part.object {
                            bot::BotSceneryObject::Placement(id) => {
                                api::fragment_health::Object::Placement(id)
                            }
                            bot::BotSceneryObject::Native(id) => {
                                api::fragment_health::Object::Native(id)
                            }
                        }),
                        part: part.part,
                        health: part.health,
                    })
                    .collect(),
                traceparent: None,
            })
        }
        bot::BotEvent::Poses(poses) => Message::Poses(poses_message(poses)),
        bot::BotEvent::Combat { tick, event } => Message::Combat(api::Combat {
            tick,
            event: Some(combat(event)),
        }),
        bot::BotEvent::BattleEnded {
            tick,
            winner_team,
            reason,
        } => Message::BattleEnded(api::BattleEnded {
            tick,
            winner_team: winner_team.into(),
            reason: reason.into(),
        }),
    }
}

fn vector([x, y, z]: [f32; 3]) -> api::Vector3 {
    api::Vector3 { x, y, z }
}

fn state_message(value: bot::BotState) -> api::State {
    let phase = match value.phase {
        bot::BotRoundPhase::Loading => api::RoundPhase::Loading,
        bot::BotRoundPhase::Countdown => api::RoundPhase::Countdown,
        bot::BotRoundPhase::Active => api::RoundPhase::Active,
        bot::BotRoundPhase::Finished => api::RoundPhase::Finished,
    };
    api::State {
        phase: phase.into(),
        phase_ends_at_ms: value.phase_ends_at_ms,
        roster: value
            .roster
            .into_iter()
            .map(|row| api::RosterEntry {
                vehicle: row.vehicle,
                vehicle_type_id: row.vehicle_type_id,
                name: row.name,
                team: row.team.into(),
                ready: row.ready,
                observer: row.observer,
            })
            .collect(),
        own: Some(own_vehicle(value.own)),
        visible: value
            .visible
            .into_iter()
            .map(|contact| api::VehicleContact {
                vehicle: contact.vehicle,
                health: contact.health.into(),
                broken_tracks: contact.broken_tracks.into(),
                on_fire: contact.on_fire,
            })
            .collect(),
        minimap: value
            .minimap
            .into_iter()
            .map(|contact| api::MinimapContact {
                vehicle: contact.vehicle,
                health: contact.health.into(),
                x_metres: contact.x_metres.into(),
                z_metres: contact.z_metres.into(),
            })
            .collect(),
    }
}

fn own_vehicle(value: bot::BotOwnVehicle) -> api::OwnVehicle {
    use api::own_vehicle::Overturn;
    let overturn = match value.overturn {
        bot::BotOverturnStatus::Safe => Overturn::Safe(api::Empty {}),
        bot::BotOverturnStatus::Countdown { ends_at_ms } => Overturn::OverturnEndsAtMs(ends_at_ms),
        bot::BotOverturnStatus::Blocked => Overturn::Blocked(api::Empty {}),
    };
    let timer = |ends_at_ms| api::Timer { ends_at_ms };
    api::OwnVehicle {
        health: value.health.into(),
        max_health: value.max_health.into(),
        shells: value
            .shells
            .into_iter()
            .map(|shell| api::Shells {
                shell: shell.shell,
                remaining: shell.remaining.into(),
                loaded: shell.loaded.into(),
            })
            .collect(),
        selected_shell: value.selected_shell,
        queued_shell: value.queued_shell,
        reload_timers: value.reload_ends_at_ms.into_iter().map(timer).collect(),
        broken_tracks: value.broken_tracks.into(),
        device_repairs: value
            .device_repairs_end_at_ms
            .into_iter()
            .map(timer)
            .collect(),
        on_fire: value.on_fire,
        stunned: value.stunned,
        overturn: Some(overturn),
    }
}

fn pose(value: bot::BotPose) -> api::Pose {
    api::Pose {
        track_half_width: value.track_half_width,
        vehicle: value.vehicle,
        position: Some(vector(value.position)),
        roll: value.roll,
        pitch: value.pitch,
        yaw: value.yaw,
        gun_yaw: value.gun_yaw,
        gun_pitch: value.gun_pitch,
        aim_points: value.aim_points.into_iter().flatten().map(vector).collect(),
        shot_options_evaluated: value.shot_options_evaluated,
        shot_options: value
            .shot_options
            .into_iter()
            .map(|option| api::ShotOption {
                point: Some(vector(option.point)),
                shell: option.shell,
                penetration_chance: option.penetration_chance,
                covered_penetration_chance: option.covered_penetration_chance,
                track: option.track,
                hull: option.hull,
            })
            .collect(),
    }
}

fn poses_message(value: bot::BotPoses) -> api::Poses {
    api::Poses {
        tick: value.tick,
        own: Some(pose(value.own)),
        own_track_speeds_mps: value.own_track_speeds_mps.into(),
        own_engine_gear: value.own_engine_gear.into(),
        own_engine_relative_rpm: value.own_engine_relative_rpm,
        own_fixed_aim: value
            .own_fixed_aim
            .map(|[yaw, pitch]| api::Angles { yaw, pitch }),
        own_speed_mps: value.own_speed_mps,
        own_turn_radians_per_second: value.own_turn_radians_per_second,
        own_tipped: value.own_tipped,
        own_shot_origin: Some(vector(value.own_shot_origin)),
        visible: value.visible.into_iter().map(pose).collect(),
        gun_marker: value.gun_marker.map(|marker| api::GunMarker {
            origin: Some(vector(marker.origin)),
            direction: Some(vector(marker.direction)),
            projectile_speed: marker.projectile_speed,
            dispersion_radians: marker.dispersion_radians,
        }),
    }
}

fn combat(value: bot::BotCombatEvent) -> api::combat::Event {
    use api::combat::Event;
    match value {
        bot::BotCombatEvent::SixthSense => Event::SixthSense(api::Empty {}),
        bot::BotCombatEvent::ShotFired {
            vehicle,
            shell_effect,
        } => Event::ShotFired(api::ShotFired {
            vehicle,
            shell_effect: shell_effect.into(),
        }),
        bot::BotCombatEvent::HealthChanged {
            vehicle,
            previous,
            health,
            attacker,
            reason,
        } => Event::HealthChanged(api::HealthChanged {
            vehicle,
            previous: previous.into(),
            health: health.into(),
            attacker,
            reason: reason.into(),
        }),
        bot::BotCombatEvent::DeviceChanged {
            device,
            change,
            attacker,
        } => {
            let device = match device {
                bot::BotDevice::LeftTrack => api::Device::LeftTrack,
                bot::BotDevice::RightTrack => api::Device::RightTrack,
                bot::BotDevice::Engine => api::Device::Engine,
                bot::BotDevice::FuelTank => api::Device::FuelTank,
            };
            let change = match change {
                bot::BotDeviceChange::Damaged => api::DeviceChange::Damaged,
                bot::BotDeviceChange::Broken => api::DeviceChange::Broken,
                bot::BotDeviceChange::RepairRestarted => api::DeviceChange::RepairRestarted,
                bot::BotDeviceChange::RepairedCritical => api::DeviceChange::RepairedCritical,
                bot::BotDeviceChange::Repaired => api::DeviceChange::Repaired,
            };
            Event::DeviceChanged(api::DeviceChanged {
                device: device.into(),
                change: change.into(),
                attacker,
            })
        }
        bot::BotCombatEvent::HitDirection {
            yaw,
            attacker,
            damage,
            criticals,
            blocked,
            explosive,
            victim,
        } => Event::HitDirection(api::HitDirection {
            yaw,
            attacker,
            damage: damage.into(),
            criticals,
            blocked,
            explosive,
            victim,
        }),
        bot::BotCombatEvent::Tracer {
            shooter,
            id,
            ricochet,
            start,
            velocity,
            gravity,
            range,
        } => Event::Tracer(api::Tracer {
            shooter,
            id,
            ricochet,
            start: Some(vector(start)),
            velocity: Some(vector(velocity)),
            gravity,
            range,
        }),
        bot::BotCombatEvent::ProjectileEnded {
            id,
            endpoint,
            exploded,
        } => Event::ProjectileEnded(api::ProjectileEnded {
            id,
            endpoint: Some(vector(endpoint)),
            exploded,
        }),
        bot::BotCombatEvent::ShotResult { vehicle, hit_flags } => {
            Event::ShotResult(api::ShotResult { vehicle, hit_flags })
        }
        bot::BotCombatEvent::Damage {
            vehicle,
            damage,
            received,
            reason,
        } => Event::Damage(api::Damage {
            vehicle,
            damage: damage.into(),
            received,
            reason: reason.into(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strategic_aim_requires_a_finite_point_and_a_native_zoom_byte() {
        let decode = |point, zoom| {
            command(api::Command {
                request_id: 5,
                action: Some(api::command::Action::AimStrategic(api::StrategicAim {
                    point,
                    zoom,
                })),
                ..Default::default()
            })
            .map(|command| command.action)
        };
        let point = api::Vector3 {
            x: 5.0,
            y: 1.0,
            z: 71.0,
        };
        assert_eq!(
            decode(Some(point), 255),
            Some(bot::BotAction::AimStrategic {
                point: [5.0, 1.0, 71.0],
                zoom: 255,
            })
        );
        assert!(decode(None, 40).is_none());
        assert!(
            decode(
                Some(api::Vector3 {
                    y: f32::NAN,
                    ..point
                }),
                40
            )
            .is_none()
        );
        assert!(decode(Some(point), 256).is_none());
    }
}
