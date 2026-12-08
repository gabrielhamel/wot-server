//! BW_CHAT2 tactical commands. Marker rendering, sound and localization belong to the client.

use super::{
    ArenaDelivery, AvatarUpdate, Battle, ParticipantId, avatar::MessengerArgs,
    battle_chat::response,
};
use crate::chat::application::TacticalPingInput;
use anyhow::Result;
use glam::{Vec2, Vec3};
use std::time::Instant;
use tracing::{Span, error, field::Empty};
use wot_platform::mercury::app::entity::Bytes;

mod commands;
mod state;
use commands::*;
use state::MarkerKey;
pub(super) use state::TacticalPings;

#[derive(Clone, Copy)]
enum Rejection {
    Invalid,
    Unavailable,
    Cooldown,
    Unknown,
}

impl Rejection {
    fn result(self) -> (&'static str, i32) {
        match self {
            Self::Invalid => ("wrong_arguments", 8),
            Self::Unavailable => ("not_allowed", 7),
            Self::Cooldown => ("cooldown", 3),
            Self::Unknown => ("unimplemented", 7),
        }
    }
}

fn valid_position(p: Vec3, [min, max]: [Vec2; 2]) -> bool {
    p.length_squared().is_finite()
        && (min.x..=max.x).contains(&p.x)
        && (min.y..=max.y).contains(&p.z)
}

struct Ping {
    args: MessengerArgs,
    private_target: Option<u32>,
}

impl Battle {
    #[tracing::instrument(name = "battles.tactical_ping", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = battle_id, input.participant.id = sender.0,
        input.messenger.action = action, input.request_id = request, input.ping.target_id = input.target,
        output.recipients.count = Empty, output.outcome = Empty, otel.status_code = Empty,
    ), err)]
    pub(super) fn battle_ping(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        battle_id: u32,
        sender: ParticipantId,
        action: i16,
        request: u16,
        input: TacticalPingInput,
    ) -> Result<()> {
        let span = Span::current();
        let now = Instant::now();
        self.pings.expire(now);
        let ping = match self.prepare_ping(sender, action, input, now) {
            Ok(ping) => ping,
            Err(reason) => {
                let (outcome, code) = reason.result();
                span.record("output.outcome", outcome);
                span.record("output.recipients.count", 0);
                if matches!(reason, Rejection::Unknown) {
                    span.record("otel.status_code", "ERROR");
                    error!(action, request, "Unimplemented Avatar messenger action");
                }
                return response(delivery, sender, request, Some(code));
            }
        };
        let Some(player) = self.players.get(&sender) else {
            return Ok(());
        };
        let mut delivered = 0;
        let mut failed = false;
        for (&peer, recipient) in &self.players {
            if recipient.team != player.team
                || !recipient.entered
                || recipient.departed
                || recipient.entry.is_none()
                || (peer != sender
                    && ping
                        .private_target
                        .is_some_and(|id| recipient.vehicle.entity_id != id))
                || (recipient.observer
                    && (committed(action) || matches!(action, REPLY | CANCEL_REPLY)))
            {
                continue;
            }
            match delivery.send_avatar(
                peer,
                AvatarUpdate::Messenger {
                    action,
                    request: 0,
                    args: ping.args.clone(),
                },
            ) {
                Ok(()) => delivered += 1,
                Err(error) => {
                    failed = true;
                    error!(%error, participant = peer.0, "Could not deliver a tactical ping");
                    delivery.disconnect(peer);
                }
            }
        }
        span.record("output.recipients.count", delivered);
        span.record(
            "output.outcome",
            if failed {
                "delivery_failed"
            } else {
                "delivered"
            },
        );
        if failed {
            span.record("otel.status_code", "ERROR");
        }
        response(delivery, sender, request, None)
    }

    fn prepare_ping(
        &mut self,
        sender: ParticipantId,
        action: i16,
        input: TacticalPingInput,
        now: Instant,
    ) -> std::result::Result<Ping, Rejection> {
        let player = self
            .players
            .get(&sender)
            .filter(|p| p.entered && !p.departed)
            .ok_or(Rejection::Unavailable)?;
        let vehicle = player.vehicle.entity_id;
        let team = player.team;
        if (player.tank.health <= 0 || player.observer)
            && matches!(
                action,
                HELP | HELP_ME
                    | GOING_THERE
                    | SUPPORTING_ALLY
                    | ATTACKING_ENEMY
                    | ATTACKING_BASE
                    | DEFENDING_BASE
                    | REPLY
            )
            || player.observer
                && matches!(
                    action,
                    ATTACK_ENEMY | ATTENTION_TO_POSITION | ATTACK_BASE | DEFEND_BASE | CANCEL_REPLY
                )
        {
            return Err(Rejection::Unavailable);
        }
        if matches!(action, ATTACK_WITH_SPG | SPG_AIM_AREA)
            && !player
                .tank
                .performance
                .as_ref()
                .is_some_and(|profile| profile.artillery)
        {
            return Err(Rejection::Unavailable);
        }
        let target = input.target;
        let mut out = MessengerArgs {
            int64Arg1: i64::from(vehicle),
            ..Default::default()
        };
        let mut private_target = None;
        let mut reply = None;
        match action {
            HELP | NEGATIVE | AFFIRMATIVE | RELOADING | RELOAD_READY | OUT_OF_AMMO | OVERHEATED
            | CONFIRM => {}
            ATTENTION_TO_CELL if (0..100).contains(&target) => out.int32Arg1 = target,
            ATTENTION_TO_CELL => return Err(Rejection::Invalid),
            ATTENTION_TO_POSITION | GOING_THERE | SPG_AIM_AREA => {
                let position = input
                    .position
                    .filter(|&p| valid_position(p, self.map.bounds))
                    .ok_or(Rejection::Invalid)?;
                out.strArg2 = Bytes(
                    position
                        .to_array()
                        .into_iter()
                        .flat_map(f32::to_le_bytes)
                        .collect(),
                );
            }
            POSITIVE | TURN_BACK | HELP_ME | THANKS | ATTACK_ENEMY | ATTACKING_ENEMY
            | ATTACK_WITH_SPG | SUPPORTING_ALLY => {
                let target_id = u32::try_from(target).map_err(|_| Rejection::Invalid)?;
                let recipient = self
                    .players
                    .values()
                    .find(|p| p.vehicle.entity_id == target_id && !p.observer && p.tank.health > 0)
                    .ok_or(Rejection::Unavailable)?;
                let enemy = matches!(action, ATTACK_ENEMY | ATTACKING_ENEMY | ATTACK_WITH_SPG);
                if enemy == (recipient.team == team)
                    || target_id == vehicle
                    || (enemy
                        && !player.visible_vehicles.contains(&target_id)
                        && !player.minimap_positions.contains_key(&target_id))
                {
                    return Err(Rejection::Unavailable);
                }
                out.int32Arg1 = target;
                if matches!(action, POSITIVE | TURN_BACK | HELP_ME | THANKS) {
                    private_target = Some(target_id);
                }
            }
            RELOADING_CLIP | CLIP_READY if target > 0 => out.int32Arg1 = target,
            RELOADING_CLIP | CLIP_READY => return Err(Rejection::Invalid),
            ATTACK_BASE | DEFEND_BASE | ATTACKING_BASE | DEFENDING_BASE => {
                if !self.map.base_ids.contains(&target) {
                    return Err(Rejection::Invalid);
                }
                let base_team = target >> 4;
                let defending = matches!(action, DEFEND_BASE | DEFENDING_BASE);
                if base_team != 0 && (base_team == i32::from(team)) != defending {
                    return Err(Rejection::Unavailable);
                }
                out.int32Arg1 = target;
            }
            REPLY | CANCEL_REPLY => {
                let answered = replied_action(&input.marker).ok_or(Rejection::Invalid)?;
                let authored =
                    answered == PREBATTLE_WAYPOINT && self.has_prebattle_marker(team, target);
                let key = self
                    .pings
                    .reply_key(
                        sender,
                        vehicle,
                        MarkerKey {
                            team,
                            action: answered,
                            target,
                            private_pair: None,
                        },
                        action == CANCEL_REPLY,
                        authored,
                    )
                    .ok_or(Rejection::Unavailable)?;
                private_target = key.other_recipient(vehicle);
                out.int32Arg1 = target;
                out.strArg1 = Bytes(input.marker);
                reply = Some(key);
            }
            CLEAR => {
                let target_id = u32::try_from(target).map_err(|_| Rejection::Invalid)?;
                let target_player = self
                    .players
                    .values()
                    .find(|p| p.vehicle.entity_id == target_id)
                    .ok_or(Rejection::Unavailable)?;
                if target_player.tank.health > 0 {
                    return Err(Rejection::Unavailable);
                }
                if !matches!(
                    input.marker.as_slice(),
                    b"VEHICLE_MARKER_TYPE" | b"BASE_MARKER_TYPE" | b"LOCATION_MARKER_TYPE"
                ) {
                    return Err(Rejection::Invalid);
                }
                out.int32Arg1 = target;
                out.strArg1 = Bytes(input.marker);
            }
            // Only the arena creates named prebattle waypoints. The remaining actions
            // belong to Frontline, events, map training and server-issued commendations.
            PREBATTLE_WAYPOINT | 32..=35 | 50 | 52..=73 | 81..=87 => {
                return Err(Rejection::Unavailable);
            }
            _ => return Err(Rejection::Unknown),
        }
        if matches!(
            action,
            SPG_AIM_AREA | ATTACK_WITH_SPG | RELOADING | RELOADING_CLIP | OVERHEATED
        ) {
            let spg_empty =
                matches!(action, SPG_AIM_AREA | ATTACK_WITH_SPG) && input.seconds == -1.0;
            if !spg_empty && !(0.0..=f64::from(i32::MAX)).contains(&input.seconds) {
                return Err(Rejection::Invalid);
            }
            out.floatArg1 = input.seconds;
        }
        if !self.pings.permit(sender, now) {
            return Err(Rejection::Cooldown);
        }
        if location(action) {
            out.int32Arg1 = self
                .pings
                .next_location_id()
                .ok_or(Rejection::Unavailable)?;
        }
        if let Some(key) = reply {
            self.pings
                .set_commitment(sender, (action == REPLY).then_some(key));
        } else if action == CLEAR {
            if out.strArg1.0 == b"VEHICLE_MARKER_TYPE" {
                self.pings.clear_vehicle(team, target);
            }
        } else if location(action)
            || vehicle_marker(action)
            || matches!(
                action,
                ATTACK_BASE | ATTACKING_BASE | DEFEND_BASE | DEFENDING_BASE
            )
        {
            let marker_target = if matches!(action, HELP | HELP_ME | RELOADING | TURN_BACK | THANKS)
            {
                i32::try_from(vehicle).map_err(|_| Rejection::Invalid)?
            } else {
                out.int32Arg1
            };
            let key = MarkerKey {
                team,
                action,
                target: marker_target,
                private_pair: private_target.map(|target| [vehicle, target]),
            };
            self.pings.record_marker(sender, vehicle, key, now);
        }
        Ok(Ping {
            args: out,
            private_target,
        })
    }
}

#[cfg(test)]
mod tests;
