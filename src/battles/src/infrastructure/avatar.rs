use wot_platform::mercury::app::entity::{Bytes, EntityId, entity_schema};
use wot_shared_kernel::ShellEffects;

wot_platform::script_dict! {
    pub struct ShotResult {
        pub vehicleID: u32,
        pub hitFlags: u32,
        pub gunInstallationIndex: u8,
    }
}

wot_platform::script_dict! {
    pub struct BattleEvent {
        pub eventType: u8,
        pub targetID: EntityId,
        pub details: u64,
        pub count: u16,
    }
}

pub(super) const SHOT_ATTACK_REASON: u8 = 0;
pub(super) const DROWNING_ATTACK_REASON: u8 = 5;
pub(super) const ABANDONED_ATTACK_REASON: u8 = SHOT_ATTACK_REASON;
pub(super) const FIRE_ATTACK_REASON: u8 = 1;
pub(super) const RAMMING_ATTACK_REASON: u8 = 2;
pub(super) const IMPACT_DESTRUCTION_HEALTH: i16 = -2;
pub(super) const WORLD_COLLISION_ATTACK_REASON: u8 = 3;
pub(super) const NO_ATTACK_REASON: u8 = 16;

impl BattleEvent {
    pub(super) fn shot_damage(
        other_vehicle: u32,
        damage: u16,
        received: bool,
        shell: ShellEffects,
    ) -> Self {
        let shell_type = shell.damage_log_type.filter(|_| received);
        Self::damage(
            other_vehicle,
            damage,
            received,
            0,
            shell_type,
            shell.premium,
        )
    }

    pub(super) fn critical_hit(
        other_vehicle: u32,
        criticals: u8,
        received: bool,
        shell: ShellEffects,
    ) -> Self {
        let shell_type = shell.damage_log_type.filter(|_| received);
        Self {
            eventType: if received { 9 } else { 6 },
            targetID: EntityId(other_vehicle),
            details: (u64::from(criticals) << 24)
                | (u64::from(shell_type.unwrap_or(127)) << 9)
                | (u64::from(shell_type.is_some() && shell.premium) << 8)
                | u64::from(NO_ATTACK_REASON)
                | (255 << 41),
            count: 1,
        }
    }

    pub(super) fn blocked_shot(attacker: u32, damage: u16, shell: ShellEffects) -> Self {
        let mut event = Self::shot_damage(attacker, damage, true, shell);
        event.eventType = 5;
        event
    }

    pub(super) fn fire_damage(other_vehicle: u32, damage: u16, received: bool) -> Self {
        Self::damage(
            other_vehicle,
            damage,
            received,
            FIRE_ATTACK_REASON,
            None,
            false,
        )
    }

    pub(super) fn ramming_damage(other_vehicle: u32, damage: u16, received: bool) -> Self {
        Self::damage(
            other_vehicle,
            damage,
            received,
            RAMMING_ATTACK_REASON,
            None,
            false,
        )
    }

    fn damage(
        other_vehicle: u32,
        damage: u16,
        received: bool,
        reason: u8,
        shell_type: Option<u8>,
        premium: bool,
    ) -> Self {
        const DAMAGE: u8 = 7;
        const RECEIVED_DAMAGE: u8 = 10;
        const UNKNOWN_SHELL_TYPE: u8 = 127;
        const NO_SECONDARY_ATTACK_REASON: u64 = 16;
        const NO_EXTENDED_ATTACK_REASON: u64 = 255;

        Self {
            eventType: if received { RECEIVED_DAMAGE } else { DAMAGE },
            targetID: EntityId(other_vehicle),
            details: (u64::from(damage) << 25)
                | (u64::from(reason) << 17)
                | (u64::from(shell_type.unwrap_or(UNKNOWN_SHELL_TYPE)) << 9)
                | (u64::from(shell_type.is_some() && premium) << 8)
                | NO_SECONDARY_ATTACK_REASON
                | (NO_EXTENDED_ATTACK_REASON << 43),
            count: 1,
        }
    }
}

entity_schema! {
    pub Avatar {
        client {
            fn updateArena(update_type: u8, data: Bytes);
            fn onSwitchViewpoint(vehicle: EntityId, position: glam::Vec3);
            fn onRoundFinished(winner_team: i8, reason: u8);
            fn showOwnVehicleHitDirection(yaw: f32, attacker: EntityId, damage: u16, criticals: u32, blocked: bool, explosive: bool, victim: EntityId, reason: u8);
            fn showTracer(shooter: EntityId, shot: i32, ricochet: u8, effects: u8, prefab: u8, shell: u8, caliber: f32, start: glam::Vec3, velocity: glam::Vec3, gravity: f32, range: f32, gun: u8, installation: u8);
            fn explodeProjectile(shot: i32, effects: u8, prefab: u8, material: u8, shell: u8, caliber: f32, endpoint: glam::Vec3, direction: glam::Vec3, speed: f32, destructibles: Vec<u32>);
            fn stopTracer(shot: i32, endpoint: glam::Vec3);
            fn showShotResults(results: Vec<ShotResult>);
            fn onBattleEvents(events: Vec<BattleEvent>);
            fn onVehicleHealthChanged(vehicle: EntityId, health: i16, attacker: EntityId, reason: u8, death_reason: i8);
        }
        base {
            fn setClientReady();
            fn leaveArena();
        }
    }
}

pub(crate) enum AvatarUpdate {
    Arena {
        kind: u8,
        data: Vec<u8>,
    },
    RoundFinished {
        winner: i8,
        reason: u8,
    },
    HitDirection {
        yaw: f32,
        attacker: u32,
        damage: u16,
        criticals: u32,
        blocked: bool,
        explosive: bool,
        victim: u32,
    },
    Tracer {
        shooter: u32,
        ricochet: bool,
        id: i32,
        effects: ShellEffects,
        start: glam::Vec3,
        velocity: glam::Vec3,
        gravity: f32,
        range: f32,
    },
    Impact {
        id: i32,
        effects: ShellEffects,
        material: u8,
        endpoint: glam::Vec3,
        direction: glam::Vec3,
        speed: f32,
        destructibles: Vec<u32>,
    },
    StopTracer {
        id: i32,
        endpoint: glam::Vec3,
    },
    Viewpoint {
        vehicle: u32,
        position: glam::Vec3,
    },
    ShotResults(ShotResult),
    BattleEvents(BattleEvent),
    ContactHealth {
        vehicle: u32,
        health: i16,
    },
}

impl AvatarUpdate {
    pub(super) fn send(self, mut avatar: AvatarView<'_>) -> std::io::Result<()> {
        match self {
            Self::Arena { kind, data } => avatar.updateArena(kind, Bytes(data)),
            Self::RoundFinished { winner, reason } => avatar.onRoundFinished(winner, reason),
            Self::HitDirection {
                yaw,
                attacker,
                damage,
                criticals,
                blocked,
                explosive,
                victim,
            } => avatar.showOwnVehicleHitDirection(
                yaw,
                EntityId(attacker),
                damage,
                criticals,
                blocked,
                explosive,
                EntityId(victim),
                0,
            ),
            Self::Tracer {
                shooter,
                ricochet,
                id,
                effects,
                start,
                velocity,
                gravity,
                range,
            } => avatar.showTracer(
                EntityId(shooter),
                id,
                u8::from(ricochet),
                effects.legacy_index,
                effects.prefab_index,
                effects.kind,
                effects.caliber_mm,
                start,
                velocity,
                gravity,
                range,
                0,
                0,
            ),
            Self::Impact {
                id,
                effects,
                material,
                endpoint,
                direction,
                speed,
                destructibles,
            } => avatar.explodeProjectile(
                id,
                effects.legacy_index,
                effects.prefab_index,
                material,
                effects.kind,
                effects.caliber_mm,
                endpoint,
                direction,
                speed,
                destructibles,
            ),
            Self::StopTracer { id, endpoint } => avatar.stopTracer(id, endpoint),
            Self::Viewpoint { vehicle, position } => {
                avatar.onSwitchViewpoint(EntityId(vehicle), position)
            }
            Self::ShotResults(result) => avatar.showShotResults(vec![result]),
            Self::BattleEvents(event) => avatar.onBattleEvents(vec![event]),
            Self::ContactHealth { vehicle, health } => {
                avatar.onVehicleHealthChanged(EntityId(vehicle), health, EntityId(0), 0, -1)
            }
        }
    }
}

impl AvatarUpdate {
    pub(super) fn bot_combat(self) -> Option<crate::application::bots::BotCombatEvent> {
        use crate::application::bots::BotCombatEvent;
        match self {
            Self::HitDirection {
                yaw,
                attacker,
                damage,
                criticals,
                blocked,
                explosive,
                victim,
            } => Some(BotCombatEvent::HitDirection {
                yaw,
                attacker: (attacker != 0).then_some(attacker),
                damage,
                criticals,
                blocked,
                explosive,
                victim,
            }),
            Self::Tracer {
                shooter,
                ricochet,
                id,
                start,
                velocity,
                gravity,
                range,
                ..
            } => Some(BotCombatEvent::Tracer {
                shooter,
                ricochet,
                id,
                start: start.to_array(),
                velocity: velocity.to_array(),
                gravity,
                range,
            }),
            Self::Impact { id, endpoint, .. } | Self::StopTracer { id, endpoint } => {
                Some(BotCombatEvent::ProjectileEnded {
                    id,
                    endpoint: endpoint.to_array(),
                    exploded: matches!(self, Self::Impact { .. }),
                })
            }
            Self::ShotResults(result) => Some(BotCombatEvent::ShotResult {
                vehicle: result.vehicleID,
                hit_flags: result.hitFlags,
            }),
            Self::BattleEvents(event) if matches!(event.eventType, 7 | 10) => {
                Some(BotCombatEvent::Damage {
                    vehicle: event.targetID.0,
                    damage: ((event.details >> 25) & u64::from(u16::MAX)) as u16,
                    received: event.eventType == 10,
                    reason: ((event.details >> 17) & 0xff) as u8,
                })
            }
            Self::Arena { .. }
            | Self::RoundFinished { .. }
            | Self::ContactHealth { .. }
            | Self::BattleEvents(_)
            | Self::Viewpoint { .. } => None,
        }
    }
}
