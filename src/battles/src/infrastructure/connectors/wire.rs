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
                destroyed_fragments,
                state,
                poses,
                loadout,
                ..
            } = *snapshot;
            let fittings = loadout.fittings;
            Message::BattleStarted(api::BattleStarted {
                map_id,
                destroyed_fragments: destroyed_fragments
                    .into_iter()
                    .map(destroyed_fragment)
                    .collect(),
                state: Some(state_message(state)),
                poses: Some(poses_message(poses)),
                loadout: Some(api::Loadout {
                    vehicle_type_id: loadout.vehicle_type_id,
                    outfit: loadout.outfit,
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
                fragments: fragments.into_iter().map(destroyed_fragment).collect(),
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
                destroyed: row.destroyed,
            })
            .collect(),
        own: Some(own_vehicle(value.own)),
        visible: value
            .visible
            .into_iter()
            .map(|contact| api::VehicleContact {
                appearance: contact.appearance.map(|appearance| api::VehicleAppearance {
                    nation: appearance.nation.into(),
                    type_id: appearance.type_id.into(),
                    chassis: appearance.chassis.into(),
                    turret: appearance.turret.into(),
                    gun: appearance.gun.into(),
                }),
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
    use api::own_vehicle::{DrownWarning, Overturn};
    let overturn = match value.overturn {
        bot::BotOverturnStatus::Safe => Overturn::Safe(api::Empty {}),
        bot::BotOverturnStatus::Countdown { ends_at_ms } => Overturn::OverturnEndsAtMs(ends_at_ms),
        bot::BotOverturnStatus::OnSide { ends_at_ms } => {
            Overturn::OnSide(api::Timer { ends_at_ms })
        }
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
        gun_locked: value.gun_locked,
        drown_warning: value.drown_warning.map(|warning| match warning {
            bot::BotDrownWarning::Caution => DrownWarning::DrownCaution(api::Empty {}),
            bot::BotDrownWarning::Danger { ends_at_ms } => DrownWarning::DrownEndsAtMs(ends_at_ms),
        }),
    }
}

fn pose(value: bot::BotPose) -> api::Pose {
    api::Pose {
        vehicle: value.vehicle,
        position: Some(vector(value.position)),
        roll: value.roll,
        pitch: value.pitch,
        yaw: value.yaw,
        gun_yaw: value.gun_yaw,
        gun_pitch: value.gun_pitch,
    }
}

fn poses_message(value: bot::BotPoses) -> api::Poses {
    api::Poses {
        tick: value.tick,
        own: Some(pose(value.own)),
        own_track_motion: value.own_track_motion.map(|motion| api::TrackMotion {
            left_mps: motion.speeds_mps[0],
            right_mps: motion.speeds_mps[1],
            relative_rpm: motion.relative_rpm,
        }),
        own_engine_gear: value.own_engine_gear.map(u32::from),
        own_fixed_aim: value
            .own_fixed_aim
            .map(|[yaw, pitch]| api::Angles { yaw, pitch }),
        visible: value.visible.into_iter().map(pose).collect(),
        gun_marker: value.gun_marker.map(|marker| api::GunMarker {
            origin: Some(vector(marker.origin)),
            direction: Some(vector(marker.direction)),
        }),
    }
}

fn combat(value: bot::BotCombatEvent) -> api::combat::Event {
    use api::combat::Event;
    match value {
        bot::BotCombatEvent::SixthSense => Event::SixthSense(api::Empty {}),
        bot::BotCombatEvent::FirstSpot { vehicle } => Event::FirstSpot(api::FirstSpot { vehicle }),
        bot::BotCombatEvent::SpottingAssist { vehicle, damage } => {
            Event::SpottingAssist(api::SpottingAssist {
                vehicle,
                damage: u32::from(damage),
            })
        }
        bot::BotCombatEvent::ShotFired { vehicle } => Event::ShotFired(api::ShotFired { vehicle }),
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
            start,
            direction,
        } => Event::Tracer(api::Tracer {
            shooter,
            start: Some(vector(start)),
            direction: Some(vector(direction)),
        }),
        bot::BotCombatEvent::EnemyArtilleryImpact { x_metres, z_metres } => {
            Event::EnemyArtilleryImpact(api::EnemyArtilleryImpact {
                x_metres: x_metres.into(),
                z_metres: z_metres.into(),
            })
        }
        bot::BotCombatEvent::CriticalHit {
            vehicle,
            criticals,
            received,
            reason,
        } => Event::CriticalHit(api::CriticalHit {
            vehicle,
            criticals: criticals.into(),
            received,
            reason: reason.into(),
        }),
        bot::BotCombatEvent::ShotResult { vehicle, hit_flags } => {
            Event::ShotResult(api::ShotResult { vehicle, hit_flags })
        }
        bot::BotCombatEvent::Damage {
            vehicle,
            damage,
            count,
            received,
            reason,
        } => Event::Damage(api::Damage {
            vehicle,
            damage: damage.into(),
            count: count.into(),
            received,
            reason: reason.into(),
        }),
    }
}

fn destroyed_fragment(part: bot::BotDestroyedFragment) -> api::DestroyedFragment {
    api::DestroyedFragment {
        native: part.native,
        part: part.part,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn driver_hazards_remain_private_until_a_death_is_announced_in_the_roster() {
        use crate::domain::drowning::DrownWarning;
        use crate::infrastructure::{
            ParticipantId, avatar::DROWNING_ATTACK_REASON, drowning::Drowning,
            projectile_tests::prepare_projectile_battle, vehicle_damage::VehicleDeath,
        };
        use std::time::Duration;

        let (_, mut battle, _) = prepare_projectile_battle(&[1, 1, 2], Default::default(), None);
        let driver = ParticipantId(1);
        let viewers = [ParticipantId(2), ParticipantId(3)];
        let entity = battle.players[&driver].vehicle.entity_id;
        for peer in viewers {
            battle
                .players
                .get_mut(&peer)
                .unwrap()
                .visible_vehicles
                .insert(entity);
        }
        let referee = wot_screenplay::Actor::named("Battle referee").who_can(
            |arena: &crate::infrastructure::Battle, peer| {
                arena.bot_state(&arena.players[&peer], None)
            },
        );
        let public_state = viewers.map(|peer| referee.asks(|state_for| state_for(&battle, peer)));

        let deadline = Duration::from_millis(12_300);
        let stages = [
            (
                Some(DrownWarning::Caution),
                Some(api::own_vehicle::DrownWarning::DrownCaution(api::Empty {})),
            ),
            (
                Some(DrownWarning::Danger { deadline }),
                Some(api::own_vehicle::DrownWarning::DrownEndsAtMs(12_300)),
            ),
            (None, None),
        ];
        for (warning, expected) in stages {
            let driver_state = battle.players.get_mut(&driver).unwrap();
            driver_state.drowning = warning.map(|warning| Drowning {
                warning,
                pusher: None,
                span: tracing::Span::none(),
            });
            driver_state.last_gun_locked = warning.is_some();
            let own = state_message(referee.asks(|state_for| state_for(&battle, driver)))
                .own
                .unwrap();
            assert_eq!(own.drown_warning, expected);
            assert_eq!(own.gun_locked, warning.is_some());
            assert_eq!(
                viewers.map(|peer| referee.asks(|state_for| state_for(&battle, peer))),
                public_state
            );
        }

        battle.players.get_mut(&driver).unwrap().death = Some(VehicleDeath {
            victim: entity,
            attacker: entity,
            reason: DROWNING_ATTACK_REASON,
            hull_health: 320,
        });
        for peer in [driver, viewers[0], viewers[1]] {
            let state = state_message(referee.asks(|state_for| state_for(&battle, peer)));
            assert!(
                state
                    .roster
                    .iter()
                    .any(|entry| entry.vehicle == entity && entry.destroyed)
            );
            if peer == driver {
                assert_eq!(state.own.unwrap().health, 320);
            } else {
                assert!(
                    state
                        .visible
                        .iter()
                        .any(|contact| contact.vehicle == entity && contact.health == 320)
                );
            }
        }
    }

    #[test]
    fn connector_spotting_ribbons_expose_the_target_and_awarded_hp() {
        let cases = [
            (
                bot::BotCombatEvent::FirstSpot { vehicle: 22 },
                api::combat::Event::FirstSpot(api::FirstSpot { vehicle: 22 }),
            ),
            (
                bot::BotCombatEvent::SpottingAssist {
                    vehicle: 22,
                    damage: 317,
                },
                api::combat::Event::SpottingAssist(api::SpottingAssist {
                    vehicle: 22,
                    damage: 317,
                }),
            ),
        ];
        let connector = wot_screenplay::Actor::named("Bot connector").who_can(combat);
        for (ribbon, expected) in cases {
            assert_eq!(connector.reads(ribbon), expected);
        }
    }

    #[test]
    fn connector_critical_hit_preserves_the_hud_count_direction_and_redacted_vehicle() {
        let connector = wot_screenplay::Actor::named("Bot connector").who_can(event);
        for (vehicle, received, reason) in [(0, true, 2), (31, false, 0)] {
            let envelope = connector.reads(bot::BotEvent::Combat {
                tick: 47,
                event: bot::BotCombatEvent::CriticalHit {
                    vehicle,
                    criticals: 3,
                    received,
                    reason,
                },
            });
            assert_eq!(
                envelope,
                api::server_message::Message::Combat(api::Combat {
                    tick: 47,
                    event: Some(api::combat::Event::CriticalHit(api::CriticalHit {
                        vehicle,
                        criticals: 3,
                        received,
                        reason: u32::from(reason),
                    })),
                })
            );
        }
    }

    #[test]
    fn strategic_aim_requires_a_finite_point_and_a_native_zoom_byte() {
        let gunner = wot_screenplay::Actor::named("Artillery gunner").who_can(|point, zoom| {
            command(api::Command {
                request_id: 5,
                action: Some(api::command::Action::AimStrategic(api::StrategicAim {
                    point,
                    zoom,
                })),
                ..Default::default()
            })
            .map(|command| command.action)
        });
        let point = api::Vector3 {
            x: 5.0,
            y: 1.0,
            z: 71.0,
        };
        assert_eq!(
            gunner.asks(|decode| decode(Some(point), 255)),
            Some(bot::BotAction::AimStrategic {
                point: [5.0, 1.0, 71.0],
                zoom: 255,
            })
        );
        assert!(gunner.asks(|decode| decode(None, 40)).is_none());
        assert!(
            gunner
                .asks(|decode| decode(
                    Some(api::Vector3 {
                        y: f32::NAN,
                        ..point
                    }),
                    40
                ))
                .is_none()
        );
        assert!(gunner.asks(|decode| decode(Some(point), 256)).is_none());
    }
}
