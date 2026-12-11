use super::*;
use crate::{
    application::{VehicleCommand, VehicleControl},
    domain::vehicle::{Aim, AmmunitionCommand},
};

const AUTOROTATION_ENABLED: u8 = 2;
const ACTIVATE_EQUIPMENT: u8 = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AimDecision {
    Accepted,
    AutoAimActive,
    VehicleOverturned,
    InvalidAim,
}

impl AimDecision {
    fn label(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::AutoAimActive => "auto_aim_active",
            Self::VehicleOverturned => "vehicle_overturned",
            Self::InvalidAim => "invalid_aim",
        }
    }
}

fn record_control_outcome(
    operation: &tracing::Span,
    request: &tracing::Span,
    outcome: &'static str,
) {
    operation.record("output.outcome", outcome);
    if matches!(
        outcome,
        "unimplemented"
            | "delivery_failed"
            | "shell_damage_unavailable"
            | "shell_range_unavailable"
            | "shell_ballistics_unavailable"
    ) {
        operation.record("otel.status_code", "ERROR");
        request.record("otel.status_code", "ERROR");
    }
}

impl BattleSimulation {
    pub(super) fn vehicle_control_with_delivery(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        event: VehicleControl,
    ) {
        let (Some(wire), Some(id)) = (&self.wire, self.engagements.get(&event.participant)) else {
            return;
        };
        let Some(battle) = self.active.get_mut(id) else {
            return;
        };
        let request = tracing::Span::current();
        let now = Instant::now();
        let outcome = battle.control(delivery, wire, *id, event, now, &request);
        request.record("output.outcome", outcome);
    }
}

impl Battle {
    #[tracing::instrument(name = "battles.control", skip_all, fields(
        ddd.bounded_context.name = "battles", input.battle.id = battle_id,
        input.participant.id = event.participant.0, input.entity_id = event.entity_id, rpc.method = %event.method, input.args.count = event.argument_count,
        input.drive.flags = tracing::field::Empty, input.ammunition.setting = tracing::field::Empty,
        input.ammunition.shell = tracing::field::Empty, input.aim.kind = tracing::field::Empty,
        input.vehicle.setting = tracing::field::Empty, input.spectator.target_id = tracing::field::Empty,
        input.spectator.first_person = tracing::field::Empty, input.camera.mode = tracing::field::Empty,
        input.camera.zoom = tracing::field::Empty, output.recipients.count = tracing::field::Empty,
        input.aim.server_marker = tracing::field::Empty, output.outcome = tracing::field::Empty,
        input.target.entity_id = tracing::field::Empty, input.aim.magnetic = tracing::field::Empty,
        otel.status_code = tracing::field::Empty
    ))]
    pub(super) fn control(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        event: VehicleControl,
        now: Instant,
        request: &tracing::Span,
    ) -> &'static str {
        let operation = tracing::Span::current();
        let Some(player) = self.players.get_mut(&event.participant) else {
            return "vehicle_unavailable";
        };
        let avatar_target = event.entity_id == player.avatar_id;
        let vehicle_target = event.entity_id == player.vehicle.entity_id;
        if let VehicleCommand::ChangeSetting { setting, .. } = event.command {
            operation.record("input.vehicle.setting", setting);
        }
        let outcome = if let VehicleCommand::Spectate {
            vehicle,
            fixed_viewpoint,
        } = event.command
            && avatar_target
        {
            operation.record("input.spectator.target_id", vehicle);
            if !fixed_viewpoint
                && player.is_live_artillery_driver()
                && event.method.as_ref() == "bindToVehicle"
                && (vehicle == 0 || vehicle == player.vehicle.entity_id)
            {
                if vehicle == 0 {
                    self.position_avatar_camera(delivery, event.participant, None)
                } else {
                    self.reattach_artillery_camera(delivery, event.participant)
                }
            } else if fixed_viewpoint {
                operation.record("otel.status_code", "ERROR");
                error!("Fixed arena viewpoints are not implemented");
                "unimplemented"
            } else {
                self.spectate(delivery, wire, event.participant, vehicle, "requested")
            }
        } else if let VehicleCommand::ObserverFirstPerson { enabled, vehicle } = event.command {
            operation.record("input.spectator.target_id", vehicle);
            operation.record("input.spectator.first_person", enabled);
            if avatar_target {
                self.set_observer_fpv(delivery, wire, event.participant, vehicle, enabled)
            } else {
                "spectator_unavailable"
            }
        } else if avatar_target && matches!(event.command, VehicleCommand::DetachObserverCamera) {
            self.position_avatar_camera(delivery, event.participant, None)
        } else if let VehicleCommand::MoveObserverCamera(position) = event.command
            && avatar_target
        {
            self.position_avatar_camera(delivery, event.participant, Some(position))
        } else if let VehicleCommand::RemoteCamera(sample) = event.command {
            operation.record("input.camera.mode", sample.mode);
            operation.record("input.camera.zoom", sample.zoom);
            if vehicle_target
                && player.entered
                && player.ready
                && !player.observer
                && player.tank.health > 0
            {
                self.relay_remote_camera(delivery, wire, event.participant, sample)
                    .label()
            } else {
                "vehicle_unavailable"
            }
        } else if let VehicleCommand::SetServerMarker(enabled) = event.command
            && avatar_target
        {
            operation.record("input.aim.server_marker", enabled);
            if enabled
                && (player.observer
                    || player.tank.health <= 0
                    || player.tank.dispersion_angle().is_none())
            {
                "vehicle_unavailable"
            } else {
                player.server_marker = enabled;
                player.last_gun_marker = None;
                player.pending_marker = enabled.then(|| operation.clone());
                "accepted"
            }
        } else if let VehicleCommand::AutoAim { target, magnetic } = event.command
            && avatar_target
        {
            operation.record("input.target.entity_id", target);
            operation.record("input.aim.magnetic", magnetic);
            self.set_auto_aim(delivery, battle_id, event.participant, target, now)
        } else if !player.ready || player.observer || player.tank.health == 0 {
            "vehicle_unavailable"
        } else {
            match event.command {
                VehicleCommand::ChangeSetting { setting: 3, value } if avatar_target => {
                    if self.round.phase != RoundPhase::Battle || now >= self.round.deadline {
                        "round_inactive"
                    } else if !matches!(value, 0 | 1) {
                        "invalid_setting_value"
                    } else {
                        let outcome = player.tank.switch_siege(value != 0, now);
                        if outcome == "accepted" {
                            player.siege_parent = Some(operation.clone());
                            if self.publish_siege(
                                delivery,
                                wire,
                                event.participant,
                                now,
                                &operation,
                            ) {
                                "accepted"
                            } else {
                                "delivery_failed"
                            }
                        } else {
                            outcome
                        }
                    }
                }
                VehicleCommand::Drive(flags) if avatar_target => {
                    operation.record("input.drive.flags", flags);
                    if !matches!(self.round.phase, RoundPhase::Battle) {
                        "round_inactive"
                    } else if player.tank.drive(flags) {
                        player.pending_drive = Some(operation.clone());
                        "accepted"
                    } else {
                        "invalid_flags"
                    }
                }
                VehicleCommand::AimRelative(offset) if avatar_target || vehicle_target => player
                    .aim(Aim::WorldPoint(player.tank.position + offset), &operation)
                    .label(),
                VehicleCommand::AimWorld(point) if avatar_target => {
                    player.aim(Aim::WorldPoint(point), &operation).label()
                }
                VehicleCommand::AimStrategic { point, zoom } if avatar_target => {
                    let sample = crate::application::RemoteCamera::strategic(
                        now.saturating_duration_since(self.started_at).as_secs_f64(),
                        point,
                        zoom,
                    );
                    operation.record("input.camera.mode", sample.mode);
                    operation.record("input.camera.zoom", zoom);
                    if !player.entered
                        || player.entry.is_some()
                        || !player
                            .tank
                            .performance
                            .as_ref()
                            .is_some_and(|profile| profile.artillery)
                    {
                        "strategic_aim_unavailable"
                    } else {
                        match player.aim(Aim::WorldPoint(point), &operation) {
                            AimDecision::Accepted => {
                                let relay = self.relay_remote_camera(
                                    delivery,
                                    wire,
                                    event.participant,
                                    sample,
                                );
                                record_control_outcome(&operation, request, relay.label());
                                return match relay {
                                    observer_camera::CameraRelay::ObserverDeliveryFailed => {
                                        AimDecision::Accepted.label()
                                    }
                                    other => other.label(),
                                };
                            }
                            rejected => rejected.label(),
                        }
                    }
                }
                VehicleCommand::AimAngles { yaw, pitch } if avatar_target || vehicle_target => {
                    player
                        .aim(Aim::HullAngles { yaw, pitch }, &operation)
                        .label()
                }
                VehicleCommand::Shoot if avatar_target => {
                    if self.round.phase == RoundPhase::Battle && now < self.round.deadline {
                        match self.fire(delivery, wire, battle_id, event.participant, now) {
                            Ok(outcome) => outcome,
                            Err(error) => {
                                operation.record("otel.status_code", "ERROR");
                                error!(%error, "Could not publish shot");
                                "delivery_failed"
                            }
                        }
                    } else {
                        "round_inactive"
                    }
                }
                VehicleCommand::ChangeSetting {
                    setting: ACTIVATE_EQUIPMENT,
                    value,
                } if avatar_target => {
                    if self.round.phase != RoundPhase::Battle || now >= self.round.deadline {
                        "round_inactive"
                    } else if let Ok(id) = u16::try_from(value) {
                        self.activate_consumable(delivery, wire, event.participant, id, now, false)
                    } else {
                        "invalid_equipment_id"
                    }
                }
                VehicleCommand::ChangeSetting {
                    setting: AUTOROTATION_ENABLED,
                    value,
                } if avatar_target && !matches!(value, 0 | 1) => "invalid_setting_value",
                VehicleCommand::ChangeSetting {
                    setting: AUTOROTATION_ENABLED,
                    ..
                } if avatar_target
                    && player
                        .tank
                        .performance
                        .as_ref()
                        .is_some_and(|vehicle| vehicle.gun.yaw_limits.is_none()) =>
                {
                    "autorotation_not_applicable"
                }
                VehicleCommand::ChangeSetting {
                    setting,
                    value: shell,
                } if avatar_target && matches!(setting, 0 | 1 | 17 | 18) => {
                    operation.record("input.ammunition.setting", setting);
                    if matches!(setting, 0 | 1) {
                        operation.record("input.ammunition.shell", shell);
                    }
                    let command = match (&self.round.phase, setting) {
                        (RoundPhase::Battle, 0) => Some(AmmunitionCommand::ChangeShell(shell)),
                        (RoundPhase::Battle, 1) => Some(AmmunitionCommand::QueueShell(shell)),
                        (RoundPhase::Battle, 17 | 18) => Some(AmmunitionCommand::ReloadMagazine),
                        (RoundPhase::Loading | RoundPhase::Countdown, 0 | 1) => {
                            Some(AmmunitionCommand::SelectInitial(shell))
                        }
                        _ => None,
                    };
                    if let Some(command) = command {
                        let time = now.saturating_duration_since(self.started_at).as_secs_f32();
                        player.advance_ammunition(delivery, wire, event.participant, now, time);
                        let outcome = player.tank.ammunition_command(now, command);
                        if matches!(outcome, "shell_change_started" | "reload_started") {
                            player.pending_reload = Some(operation.clone());
                        }
                        if let Err(error) = wire.publish_own_state(
                            delivery,
                            event.participant,
                            player,
                            true,
                            now,
                            time,
                        ) {
                            operation.record("otel.status_code", "ERROR");
                            error!(%error, "Could not publish ammunition state");
                            "delivery_failed"
                        } else {
                            outcome
                        }
                    } else {
                        "round_inactive"
                    }
                }
                _ => {
                    operation.record("otel.status_code", "ERROR");
                    error!("Arena cell operation is not implemented for this target");
                    "unimplemented"
                }
            }
        };
        record_control_outcome(&operation, request, outcome);
        outcome
    }

    pub(super) fn advance_vehicles(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        battle_id: u32,
        now: Instant,
    ) -> Vec<(u32, tracing::Span)> {
        self.advance_siege(delivery, wire, now);
        self.refresh_auto_aim(delivery, battle_id, now);
        let mut viewers = HashMap::<u32, Vec<ParticipantId>>::new();
        for (&peer, player) in self.players.iter().filter(|(_, player)| player.entered) {
            for &entity in &player.visible_vehicles {
                viewers.entry(entity).or_default().push(peer);
            }
        }
        let mut movement = Vec::new();
        let arena_time = now.saturating_duration_since(self.started_at);
        let time = arena_time.as_secs_f32();
        let seconds = TICK.as_secs_f32();
        let motions = self.advance_world_through(
            seconds,
            arena_time.as_secs_f64(),
            |battle, step| match step {
                motion::MovementStep::Start(time) => {
                    let at = battle.started_at + Duration::from_secs_f64(time);
                    battle.start_projectile_interval(delivery, wire, battle_id, at);
                }
                motion::MovementStep::End(time) => {
                    let at = battle.started_at + Duration::from_secs_f64(time);
                    battle.advance_projectiles(delivery, wire, battle_id, at);
                }
            },
        );
        if now < self.round.deadline {
            self.resolve_ramming(delivery, wire, battle_id, now, &motions);
            self.resolve_landings(delivery, wire, battle_id, now, &motions);
            self.advance_vehicle_hazards(delivery, wire, battle_id, now, &motions);
        }
        for mut motion in motions {
            let client = motion.client;
            if !motion.broken.is_empty() {
                let mut publish = || self.publish_breakages(delivery, wire, &motion.broken);
                match &motion.parent {
                    Some(parent) => parent.in_scope(publish),
                    None => publish(),
                };
            }
            let Some(player) = self.players.get_mut(&client) else {
                continue;
            };
            if motion.recovery_after_impacts
                && player.tank.health > 0
                && self.round.phase == RoundPhase::Battle
                && player.tank.recovery.status != OverturnStatus::Safe
            {
                motion.recovered =
                    self.physics
                        .place_upright(client, player, arena_time.as_secs_f64());
                motion.changed |= motion.recovered;
            }
            let movement_parent = motion.parent.as_ref();
            player.publish_gun_lock_if_changed(delivery, wire, client, movement_parent);
            if player.entered || !delivery.observer_huds().following(client).is_empty() {
                player.publish_fixed_aim_if_changed(delivery, wire, client, movement_parent);
            }
            player.publish_overturn_if_changed(
                delivery,
                wire,
                client,
                arena_time.as_secs_f64(),
                motion.recovered,
                movement_parent,
            );
            if motion.changed
                && let Some(parent) = movement_parent
            {
                movement.push((player.vehicle.entity_id, parent.clone()));
            }
            let drive = motion.drive;
            let previous_direction = motion.previous_direction;
            let previous_tracks = motion.previous_tracks;

            let tracks = player.tank.track_speeds();
            let (gear, rpm) = player.tank.engine_audio();
            let gear_changed = gear != player.last_engine_gear;
            if player.entered
                && (drive.is_some()
                    || previous_direction != player.vehicle.direction
                    || previous_tracks != tracks
                    || gear_changed)
            {
                let delivered = deliver_state(
                    movement_parent.cloned().or_else(|| self.launch.clone()),
                    "hull_aim",
                    player.avatar_id,
                    &[client],
                    |client| {
                        let span = tracing::Span::current();
                        span.record("input.engine.gear", gear);
                        span.record("input.engine.relative_rpm", rpm);
                        span.record("input.engine.gear_changed", gear_changed);
                        wire.publish_hull_aim(
                            delivery,
                            client,
                            player.vehicle.direction,
                            tracks,
                            rpm,
                        )?;
                        if gear_changed {
                            wire.publish_engine_gear(delivery, client, gear)?;
                        }
                        Ok(())
                    },
                );
                if delivered != 0 {
                    player.last_engine_gear = gear;
                }
            }
            let peers = viewers
                .get(&player.vehicle.entity_id)
                .map_or(&[][..], Vec::as_slice);
            player.publish_chassis_motion(delivery, wire, peers, movement_parent);
            if player.tank.health <= 0 || self.round.phase == RoundPhase::Finished {
                continue;
            }
            let gun = player.tank.packed_gun_angles();
            let entity_id = player.vehicle.entity_id;
            let aim = if motion.aiming {
                player.pending_aim.clone()
            } else {
                player.pending_aim.take()
            };
            player.advance_ammunition(delivery, wire, client, now, time);
            let parent = aim
                .or_else(|| player.auto_aim.as_ref().map(|lock| lock.span.clone()))
                .or(drive);
            if player.last_gun_angles != gun {
                player.last_gun_angles = gun;
                deliver_state(parent.clone(), "gun_angles", entity_id, peers, |client| {
                    wire.publish_gun_angles(delivery, client, entity_id, gun)
                });
            }
            let targeting = player.tank.targeting_modifiers();
            if !player.departed && player.last_targeting != targeting {
                let parent = player
                    .targeting_parent
                    .clone()
                    .or_else(|| movement_parent.cloned())
                    .or_else(|| self.launch.clone());
                deliver_state(parent, "targeting_info", entity_id, &[client], |client| {
                    wire.publish_targeting_info(delivery, client, &player.tank, player.entered)?;
                    player.last_targeting = targeting;
                    player.targeting_parent = None;
                    Ok(())
                });
            }
            player.publish_gun_marker_if_changed(
                delivery,
                wire,
                client,
                parent
                    .or_else(|| movement_parent.cloned())
                    .or_else(|| self.launch.clone()),
            );
        }
        movement
    }
}

impl Participant {
    pub(super) fn publish_gun_marker_if_changed(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        client: ParticipantId,
        parent: Option<tracing::Span>,
    ) {
        if !self.entered || !(self.server_marker || self.auto_aim.is_some()) {
            return;
        }
        let Some(dispersion) = self.tank.dispersion_angle() else {
            return;
        };
        let ray = self.tank.gun_ray();
        let settling = self.tank.dispersion_is_settling();
        if self.last_gun_marker == Some((ray, dispersion)) {
            if !settling {
                self.pending_marker = None;
            }
            return;
        }
        let parent = self.pending_marker.clone().or(parent);
        deliver_state(
            parent.clone(),
            "gun_marker",
            self.vehicle.entity_id,
            &[client],
            |peer| {
                tracing::Span::current().record("input.gun.dispersion_radians", dispersion);
                wire.publish_gun_marker(delivery, peer, ray, dispersion)?;
                self.last_gun_marker = Some((ray, dispersion));
                self.pending_marker = if settling { parent.clone() } else { None };
                Ok(())
            },
        );
    }

    pub(super) fn publish_gun_lock_if_changed(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        client: ParticipantId,
        parent: Option<&tracing::Span>,
    ) {
        let locked = self.tank.gun_lock_active();
        if !self.entered || self.last_gun_locked == locked {
            return;
        }
        let mut publish = || wire.publish_gun_lock(delivery, client, locked);
        let result = match self.overturn_parent.as_ref().or(parent) {
            Some(parent) => parent.in_scope(publish),
            None => publish(),
        };
        if result.is_ok() {
            self.last_gun_locked = locked;
        }
    }

    pub(super) fn publish_fixed_aim_if_changed(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        client: ParticipantId,
        movement_parent: Option<&tracing::Span>,
    ) {
        let angles = self.tank.fixed_aim();
        if self.last_fixed_aim == angles {
            return;
        }
        let mut publish = || {
            wire.publish_fixed_aim(
                delivery,
                client,
                (self.vehicle.entity_id, self.entered),
                angles,
            )
        };
        let result = match self.overturn_parent.as_ref().or(movement_parent) {
            Some(parent) => parent.in_scope(publish),
            None => publish(),
        };
        if result.is_ok() {
            self.last_fixed_aim = angles;
        }
    }

    pub(super) fn publish_overturn_if_changed(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        client: ParticipantId,
        arena_time: f64,
        recovered: bool,
        movement_parent: Option<&tracing::Span>,
    ) {
        if self.tank.is_tipped() && self.overturn_parent.is_none() {
            self.overturn_parent = movement_parent.cloned();
        }
        let status = self.tank.recovery.status;
        self.pending_recovery_completion =
            status == OverturnStatus::Safe && (recovered || self.pending_recovery_completion);
        if !self.entered && delivery.observer_huds().following(client).is_empty() {
            self.last_overturn_status = status;
        }
        if self.last_overturn_status != status {
            let outcome = match status {
                OverturnStatus::Safe if self.pending_recovery_completion => "recovered",
                OverturnStatus::Safe => "cancelled",
                OverturnStatus::OnSide { countdown: None } => "on_side",
                OverturnStatus::OnSide { countdown: Some(_) }
                | OverturnStatus::Countdown { .. } => "started",
                OverturnStatus::Blocked => "blocked",
            };
            let mut publish = || {
                wire.publish_overturn(
                    delivery,
                    client,
                    (self.vehicle.entity_id, self.entered),
                    status,
                    arena_time,
                    outcome,
                )
            };
            let result = match self.overturn_parent.as_ref().or(movement_parent) {
                Some(parent) => parent.in_scope(publish),
                None => publish(),
            };
            if result.is_ok() {
                self.last_overturn_status = status;
            }
        }
        if self.last_overturn_status == status {
            self.pending_recovery_completion = false;
            if !self.tank.is_tipped() || self.tank.health <= 0 {
                self.overturn_parent = None;
            }
        }
    }

    pub(super) fn advance_ammunition(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        client: ParticipantId,
        now: Instant,
        time: f32,
    ) {
        if self.tank.advance_ammunition(now) {
            let reload = if self.tank.reload_timers().iter().any(Option::is_some) {
                self.pending_reload.clone()
            } else {
                self.pending_reload.take()
            };
            if self.entered || !delivery.observer_huds().following(client).is_empty() {
                let entity = self.vehicle.entity_id;
                deliver_state(reload, "ammunition", entity, &[client], |client| {
                    wire.publish_own_state(delivery, client, self, self.entered, now, time)
                });
            }
        }
    }

    fn aim(&mut self, aim: Aim, span: &tracing::Span) -> AimDecision {
        span.record(
            "input.aim.kind",
            match aim {
                Aim::WorldPoint(_) => "world_point",
                Aim::HullAngles { .. } => "hull_angles",
            },
        );
        if self.auto_aim.is_some() {
            AimDecision::AutoAimActive
        } else if self.tank.gun_locked_by_overturn() {
            AimDecision::VehicleOverturned
        } else if self.tank.aim_at(aim) {
            self.pending_aim = Some(span.clone());
            AimDecision::Accepted
        } else {
            AimDecision::InvalidAim
        }
    }
}

impl Participant {
    fn publish_chassis_motion(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peers: &[ParticipantId],
        drive: Option<&tracing::Span>,
    ) {
        let entity_id = self.vehicle.entity_id;
        let engine_mode = self.tank.engine_mode();
        if engine_mode != self.last_engine_mode {
            deliver_state(drive.cloned(), "engine_mode", entity_id, peers, |client| {
                wire.publish_engine_mode(delivery, client, entity_id, engine_mode)
            });
            self.last_engine_mode = engine_mode;
        }

        let mut scroll = Vec::new();
        let mut steering = Vec::new();
        for (speed, angle) in self.tank.wheel_motion() {
            scroll.push(wire::pack_wheel_speed(speed));
            if let Some(angle) = angle {
                steering.push(wire::pack_wheel_steering(angle));
            }
        }
        for (index, (kind, values)) in [("wheels_scroll", scroll), ("steering_angles", steering)]
            .into_iter()
            .enumerate()
        {
            if values != self.last_wheels[index] {
                deliver_state(drive.cloned(), kind, entity_id, peers, |client| {
                    wire.publish_wheels(delivery, client, entity_id, index == 1, &values)
                });
                self.last_wheels[index] = values;
            }
        }
    }
}

fn deliver_state(
    parent: Option<tracing::Span>,
    name: &'static str,
    entity_id: u32,
    peers: &[ParticipantId],
    mut send: impl FnMut(ParticipantId) -> Result<()>,
) -> usize {
    let mut deliver = || {
        let span = tracing::Span::current();
        let mut delivered = 0;
        for &client in peers {
            match send(client) {
                Ok(()) => delivered += 1,
                Err(error) => {
                    span.record("otel.status_code", "ERROR");
                    error!(%error, "Vehicle state delivery failed");
                }
            }
        }
        span.record("output.delivered.count", delivered);
        delivered
    };
    match parent {
        Some(parent) => {
            let span = tracing::info_span!(parent: &parent, "battles.replication",
                "ddd.bounded_context.name" = "battles", "input.entity_id" = entity_id,
                "input.replication.kind" = name, "output.recipients.count" = peers.len(),
                "input.gun.dispersion_radians" = tracing::field::Empty,
                "input.engine.gear" = tracing::field::Empty,
                "input.engine.relative_rpm" = tracing::field::Empty,
                "input.engine.gear_changed" = tracing::field::Empty,
                "output.delivered.count" = tracing::field::Empty, "otel.status_code" = tracing::field::Empty);
            span.in_scope(deliver)
        }
        None => deliver(),
    }
}
