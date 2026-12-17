use crate::application::feedback::{DamageFeedback, DamageSource};
use wot_platform::mercury::app::entity::{Bytes, EntityId, entity_schema};
pub(super) use wot_platform::mercury::app::messenger::MessengerArgs;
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
pub(super) const OVERTURN_ATTACK_REASON: u8 = 7;
pub(super) const ABANDONED_ATTACK_REASON: u8 = SHOT_ATTACK_REASON;
pub(super) const FIRE_ATTACK_REASON: u8 = 1;
pub(super) const RAMMING_ATTACK_REASON: u8 = 2;
pub(super) const IMPACT_DESTRUCTION_HEALTH: i16 = -2;
pub(super) const WORLD_COLLISION_ATTACK_REASON: u8 = 3;
pub(super) const NO_ATTACK_REASON: u8 = 16;

impl DamageSource {
    fn hud_fields(self, received: bool) -> (u8, Option<ShellEffects>) {
        match self {
            Self::Shot(shell) => (SHOT_ATTACK_REASON, received.then_some(shell)),
            Self::Fire => (FIRE_ATTACK_REASON, None),
            Self::Ramming => (RAMMING_ATTACK_REASON, None),
        }
    }
}

impl BattleEvent {
    const SPOTTED: u8 = 0;
    const RADIO_ASSIST: u8 = 1;
    const DETECTED: u8 = 22;
    const DAMAGE_AMOUNT_SHIFT: u32 = 25;

    pub(super) fn detection(target: u32, first: bool) -> Self {
        Self {
            eventType: if first { Self::SPOTTED } else { Self::DETECTED },
            targetID: EntityId(target),
            details: 0,
            count: 1,
        }
    }

    pub(super) fn spotting_assist(target: u32, amount: u16, reason: u8) -> Self {
        Self::damage_event(Self::RADIO_ASSIST, target, amount, reason, None)
    }

    pub(super) fn critical_hit(
        other_vehicle: u32,
        criticals: u8,
        received: bool,
        source: DamageSource,
    ) -> Self {
        let (reason, shell) = source.hud_fields(received);
        let shell_type = shell.and_then(|effects| effects.damage_log_type);
        Self {
            eventType: if received { 9 } else { 6 },
            targetID: EntityId(other_vehicle),
            details: (u64::from(criticals) << 24)
                | (u64::from(reason) << 16)
                | (u64::from(shell_type.unwrap_or(127)) << 9)
                | (u64::from(shell_type.is_some() && shell.is_some_and(|s| s.premium)) << 8)
                | u64::from(NO_ATTACK_REASON)
                | (255 << 41),
            count: 1,
        }
    }

    pub(super) fn blocked_shot(attacker: u32, damage: u16, shell: ShellEffects) -> Self {
        const BLOCKED_SHOT: u8 = 5;
        Self::damage_event(
            BLOCKED_SHOT,
            attacker,
            damage,
            SHOT_ATTACK_REASON,
            Some(shell),
        )
    }

    fn damage_event(
        event_type: u8,
        other_vehicle: u32,
        amount: u16,
        reason: u8,
        shell: Option<ShellEffects>,
    ) -> Self {
        const UNKNOWN_SHELL_TYPE: u8 = 127;
        const NO_SECONDARY_ATTACK_REASON: u64 = 16;
        const NO_EXTENDED_ATTACK_REASON: u64 = 255;

        let shell_type = shell.and_then(|effects| effects.damage_log_type);
        let premium = shell.is_some_and(|effects| effects.premium);
        Self {
            eventType: event_type,
            targetID: EntityId(other_vehicle),
            details: (u64::from(amount) << Self::DAMAGE_AMOUNT_SHIFT)
                | (u64::from(reason) << 17)
                | (u64::from(shell_type.unwrap_or(UNKNOWN_SHELL_TYPE)) << 9)
                | (u64::from(shell_type.is_some() && premium) << 8)
                | NO_SECONDARY_ATTACK_REASON
                | (NO_EXTENDED_ATTACK_REASON << 43),
            count: 1,
        }
    }
}

impl From<DamageFeedback> for BattleEvent {
    fn from(feedback: DamageFeedback) -> Self {
        const DAMAGE_DEALT: u8 = 7;
        const DAMAGE_RECEIVED: u8 = 10;
        let (reason, shell) = feedback.source.hud_fields(feedback.received);
        let mut event = Self::damage_event(
            if feedback.received {
                DAMAGE_RECEIVED
            } else {
                DAMAGE_DEALT
            },
            feedback.other_vehicle,
            feedback.amount,
            reason,
            shell,
        );
        event.count = feedback.count;
        event
    }
}

entity_schema! {
    pub Avatar {
        client {
            fn messenger_onActionByServer_chat2(action: i16, request: u16, args: MessengerArgs);
            fn updateArena(update_type: u8, data: Bytes);
            fn onSwitchViewpoint(vehicle: EntityId, position: glam::Vec3);
            fn onAutoAimVehicleLost(reason: u8);
            fn onRoundFinished(winner_team: i8, reason: u8);
            fn showOwnVehicleHitDirection(yaw: f32, attacker: EntityId, damage: u16, criticals: u32, blocked: bool, explosive: bool, victim: EntityId, reason: u8);
            fn showTracer(shooter: EntityId, shot: i32, ricochet: u8, effects: u8, prefab: u8, shell: u8, caliber: f32, start: glam::Vec3, velocity: glam::Vec3, gravity: f32, range: f32, gun: u8, installation: u8);
            fn explodeProjectile(shot: i32, effects: u8, prefab: u8, material: u8, shell: u8, caliber: f32, endpoint: glam::Vec3, direction: glam::Vec3, speed: f32, destructibles: Vec<u32>);
            fn stopTracer(shot: i32, endpoint: glam::Vec3);
            fn enemySPGHit(hit_point: glam::Vec3);
            fn showShotResults(results: Vec<ShotResult>);
            fn onBattleEvents(events: Vec<BattleEvent>);
            fn onVehicleHealthChanged(vehicle: EntityId, health: i16, attacker: EntityId, reason: u8, death_reason: i8);
        }
        base {
            fn messenger_onActionByClient_chat2(action: i16, request: u16, args: MessengerArgs);
            fn setClientReady();
            fn leaveArena();
        }
    }
}

pub(crate) enum AvatarUpdate {
    Messenger {
        action: i16,
        request: u16,
        args: MessengerArgs,
    },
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
    EnemyArtilleryImpact(glam::Vec3),
    StopTracer {
        id: i32,
        endpoint: glam::Vec3,
    },
    Viewpoint {
        vehicle: u32,
        position: glam::Vec3,
    },
    AutoAimLost {
        reason: u8,
    },
    ShotResults(Vec<ShotResult>),
    BattleEvents(Vec<BattleEvent>),
    ContactHealth {
        vehicle: u32,
        health: i16,
    },
}

impl AvatarUpdate {
    pub(super) fn send(self, mut avatar: AvatarView<'_>) -> std::io::Result<()> {
        match self {
            Self::Messenger {
                action,
                request,
                args,
            } => avatar.messenger_onActionByServer_chat2(action, request, args),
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
            Self::EnemyArtilleryImpact(endpoint) => avatar.enemySPGHit(endpoint),
            Self::Viewpoint { vehicle, position } => {
                avatar.onSwitchViewpoint(EntityId(vehicle), position)
            }
            Self::AutoAimLost { reason } => avatar.onAutoAimVehicleLost(reason),
            Self::ShotResults(results) => avatar.showShotResults(results),
            Self::BattleEvents(events) => avatar.onBattleEvents(events),
            Self::ContactHealth { vehicle, health } => {
                avatar.onVehicleHealthChanged(EntityId(vehicle), health, EntityId(0), 0, -1)
            }
        }
    }
}

impl AvatarUpdate {
    pub(super) fn publish_bot_combat(
        self,
        mut send: impl FnMut(crate::application::bots::BotCombatEvent),
    ) {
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
            } => send(BotCombatEvent::HitDirection {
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
                ricochet: false,
                start,
                velocity,
                ..
            } => {
                if let Some(direction) = velocity.try_normalize() {
                    send(BotCombatEvent::Tracer {
                        shooter,
                        start: start.to_array(),
                        direction: direction.to_array(),
                    });
                }
            }
            Self::EnemyArtilleryImpact(endpoint) => {
                let [x_metres, z_metres] = super::spotting::minimap_position(endpoint);
                send(BotCombatEvent::EnemyArtilleryImpact { x_metres, z_metres });
            }
            Self::BattleEvents(events) => {
                for event in events {
                    let vehicle = event.targetID.0;
                    match event.eventType {
                        BattleEvent::SPOTTED => send(BotCombatEvent::FirstSpot { vehicle }),
                        BattleEvent::RADIO_ASSIST => send(BotCombatEvent::SpottingAssist {
                            vehicle,
                            damage: (event.details >> BattleEvent::DAMAGE_AMOUNT_SHIFT) as u16,
                        }),
                        _ => {}
                    }
                }
            }
            Self::ShotResults(results) => {
                for result in results {
                    send(BotCombatEvent::ShotResult {
                        vehicle: result.vehicleID,
                        hit_flags: result.hitFlags,
                    });
                }
            }
            Self::Messenger { .. }
            | Self::Arena { .. }
            | Self::Tracer { ricochet: true, .. }
            | Self::Impact { .. }
            | Self::StopTracer { .. }
            | Self::RoundFinished { .. }
            | Self::ContactHealth { .. }
            | Self::AutoAimLost { .. }
            | Self::Viewpoint { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::bots::BotCombatEvent;
    use glam::Vec3;

    type Observe = fn(AvatarUpdate) -> Vec<BotCombatEvent>;

    fn observer() -> wot_screenplay::Actor<Observe> {
        wot_screenplay::Actor::named("Bot observer").who_can(observations)
    }

    fn observations(update: AvatarUpdate) -> Vec<BotCombatEvent> {
        let mut events = Vec::new();
        update.publish_bot_combat(|event| events.push(event));
        events
    }

    #[test]
    fn a_grouped_shooter_result_reaches_the_connector_once_per_visible_target() {
        let bot = observer();
        let results = [(7, 0x0060_0000), (12, 0x0063_e000)].map(|(vehicle, flags)| ShotResult {
            vehicleID: vehicle,
            hitFlags: flags,
            gunInstallationIndex: 0,
        });
        let events = bot.reads(AvatarUpdate::ShotResults(results.into()));
        assert!(matches!(
            events.as_slice(),
            [
                BotCombatEvent::ShotResult {
                    vehicle: 7,
                    hit_flags: 0x0060_0000
                },
                BotCombatEvent::ShotResult {
                    vehicle: 12,
                    hit_flags: 0x0063_e000
                }
            ]
        ));
    }

    #[test]
    fn bot_artillery_marker_contains_only_horizontal_minimap_coordinates() {
        let bot = observer();
        let marker = bot.reads(AvatarUpdate::EnemyArtilleryImpact(Vec3::new(
            211.56, 32.5, -137.33,
        )));
        assert!(matches!(
            marker.as_slice(),
            [BotCombatEvent::EnemyArtilleryImpact {
                x_metres: 212,
                z_metres: -137
            }]
        ));
    }

    #[test]
    fn bot_tracer_observes_launch_direction_and_omits_remote_impacts() {
        let bot = observer();
        let start = Vec3::new(1.0, 3.0, 2.0);
        let direction = Vec3::new(0.0, 0.6, 0.8);
        let tracer = |ricochet, speed| AvatarUpdate::Tracer {
            shooter: 7,
            id: 33,
            ricochet,
            effects: Default::default(),
            start,
            velocity: direction * speed,
            gravity: 9.81,
            range: 720.0,
        };
        for speed in [40., 800.] {
            let events = bot.reads(tracer(false, speed));
            let [
                BotCombatEvent::Tracer {
                    shooter,
                    start: observed,
                    direction: ray,
                },
            ] = events.as_slice()
            else {
                panic!("expected a tracer launch");
            };
            assert_eq!(*shooter, 7);
            assert_eq!(*observed, start.to_array());
            assert!(Vec3::from_array(*ray).abs_diff_eq(direction, 1e-6));
        }
        let endpoint = Vec3::X * 500.0;
        assert!(bot.reads(tracer(true, 400.)).is_empty());
        assert!(
            bot.reads(AvatarUpdate::StopTracer { id: 33, endpoint })
                .is_empty()
        );
        assert!(
            bot.reads(AvatarUpdate::Impact {
                id: 33,
                effects: Default::default(),
                material: 2,
                endpoint,
                direction,
                speed: 500.0,
                destructibles: vec![0x1302],
            })
            .is_empty()
        );
    }
}
