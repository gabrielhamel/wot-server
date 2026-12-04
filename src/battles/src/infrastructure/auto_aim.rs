use super::{avatar::AvatarUpdate, *};
use crate::domain::{auto_aim::target_point, vehicle::Aim};
use tracing::Span;

pub(super) struct AutoAimLock {
    target: ParticipantId,
    entity_id: u32,
    pub(super) span: Span,
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum LockLoss {
    Invalid = 1,
    KilledByPlayer = 2,
    KilledByOthers = 4,
    Unreachable = 8,
}

impl LockLoss {
    fn outcome(self) -> &'static str {
        match self {
            Self::Invalid => "invalid_target",
            Self::KilledByPlayer => "target_killed_by_player",
            Self::KilledByOthers => "target_killed_by_others",
            Self::Unreachable => "target_unreachable",
        }
    }
}

impl Battle {
    pub(super) fn set_auto_aim(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        battle_id: u32,
        client: ParticipantId,
        entity_id: u32,
        now: Instant,
    ) -> &'static str {
        if entity_id == 0 {
            let Some(player) = self.players.get_mut(&client) else {
                return "vehicle_unavailable";
            };
            return if player.clear_auto_aim("released").is_some() {
                "released"
            } else {
                "already_released"
            };
        }

        let Some(player) = self.players.get(&client) else {
            return "vehicle_unavailable";
        };
        let target = self
            .players
            .iter()
            .find_map(|(&id, target)| (target.vehicle.entity_id == entity_id).then_some(id));
        let aim = match target {
            Some(target) => self
                .auto_aim_point(player, target, now)
                .map(|point| (target, point)),
            None => Err(LockLoss::Invalid),
        };
        let Some(player) = self.players.get_mut(&client) else {
            return "vehicle_unavailable";
        };
        let rejection = match aim {
            Ok((target, point)) if player.tank.aim_at(Aim::WorldPoint(point)) => {
                if player
                    .auto_aim
                    .as_ref()
                    .is_some_and(|lock| lock.target == target)
                {
                    return "already_locked";
                }
                let span = tracing::info_span!(
                    "battles.auto_aim",
                    ddd.bounded_context.name = "battles",
                    input.battle.id = battle_id,
                    input.participant.id = client.0,
                    input.entity_id = player.vehicle.entity_id,
                    input.target.entity_id = entity_id,
                    output.outcome = tracing::field::Empty
                );
                if let Some(previous) = player.auto_aim.replace(AutoAimLock {
                    target,
                    entity_id,
                    span,
                }) {
                    previous.span.record("output.outcome", "switched");
                }
                player.last_gun_marker = None;
                player.pending_aim = None;
                return "locked";
            }
            Ok(_) => LockLoss::Invalid,
            Err(reason) => reason,
        };
        drop(player.clear_auto_aim("lock_rejected"));
        if player.entered && !publish_lock_loss(delivery, battle_id, client, entity_id, rejection) {
            return "delivery_failed";
        }
        rejection.outcome()
    }

    fn auto_aim_point(
        &self,
        player: &Participant,
        target: ParticipantId,
        now: Instant,
    ) -> Result<Vec3, LockLoss> {
        if !player.entered
            || !player.has_combat_vehicle()
            || player.tank.health <= 0
            || player.tank.performance.is_none()
            || player.tank.gun_locked_by_overturn()
        {
            return Err(LockLoss::Invalid);
        }
        let target = self
            .players
            .get(&target)
            .filter(|target| target.has_combat_vehicle() && target.team != player.team)
            .ok_or(LockLoss::Invalid)?;
        if target.tank.health <= 0 {
            return Err(
                if target
                    .death
                    .is_some_and(|death| death.attacker == player.vehicle.entity_id)
                {
                    LockLoss::KilledByPlayer
                } else {
                    LockLoss::KilledByOthers
                },
            );
        }
        if !matches!(self.round.phase, RoundPhase::Countdown | RoundPhase::Battle)
            || (self.round.phase == RoundPhase::Battle && now >= self.round.deadline)
        {
            return Err(LockLoss::Invalid);
        }
        if !player.visible_vehicles.contains(&target.vehicle.entity_id) {
            return Err(LockLoss::Unreachable);
        }
        Ok(target_point(&target.tank))
    }

    pub(super) fn refresh_auto_aim(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        battle_id: u32,
        now: Instant,
    ) {
        let updates: Vec<_> = self
            .players
            .iter()
            .filter_map(|(&client, player)| {
                let lock = player.auto_aim.as_ref()?;
                Some((client, self.auto_aim_point(player, lock.target, now)))
            })
            .collect();
        for (client, aim) in updates {
            let Some(player) = self.players.get_mut(&client) else {
                continue;
            };
            let reason = match aim {
                Ok(point) if player.tank.aim_at(Aim::WorldPoint(point)) => continue,
                Ok(_) => LockLoss::Invalid,
                Err(reason) => reason,
            };
            if let Some(lock) = player.clear_auto_aim(reason.outcome())
                && player.entered
            {
                lock.span.in_scope(|| {
                    publish_lock_loss(delivery, battle_id, client, lock.entity_id, reason);
                });
            }
        }
    }
}

impl Participant {
    pub(super) fn clear_auto_aim(&mut self, outcome: &'static str) -> Option<AutoAimLock> {
        let lock = self.auto_aim.take()?;
        lock.span.record("output.outcome", outcome);
        self.pending_aim = None;
        self.last_gun_marker = None;
        self.pending_marker = None;
        let [yaw, pitch] = self.tank.gun_angles();
        self.tank.aim_at(Aim::HullAngles { yaw, pitch });
        Some(lock)
    }
}

#[tracing::instrument(name = "battles.auto_aim_lost", skip_all, fields(
    ddd.bounded_context.name = "battles",
    input.battle.id = battle_id, input.participant.id = client.0,
    input.target.entity_id = target, input.aim.loss_reason = reason.outcome(),
    output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty,
))]
fn publish_lock_loss(
    delivery: &mut impl ArenaDelivery,
    battle_id: u32,
    client: ParticipantId,
    target: u32,
    reason: LockLoss,
) -> bool {
    let span = Span::current();
    match delivery.send_avatar(
        client,
        AvatarUpdate::AutoAimLost {
            reason: reason as u8,
        },
    ) {
        Ok(()) => {
            span.record("output.outcome", "enqueued");
            true
        }
        Err(error) => {
            span.record("output.outcome", "delivery_failed");
            span.record("otel.status_code", "ERROR");
            error!(%error, "Auto-aim loss delivery failed");
            delivery.disconnect(client);
            false
        }
    }
}
