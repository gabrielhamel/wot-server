use super::*;

#[derive(Clone, PartialEq)]
pub(in crate::infrastructure) struct ParkedHud {
    health: i16,
    rounds: Vec<(i32, u16, u16)>,
    shells: [i32; 2],
    reload: [Option<Instant>; 2],
    equipment: Vec<(u16, Option<Instant>)>,
    devices: [Option<DeviceEvent>; 4],
    repairs: [Option<(Instant, Instant)>; 4],
    crew: Vec<u32>,
    drowning: Option<Duration>,
    overturn: OverturnStatus,
    fixed_aim: Option<[f32; 2]>,
    targeting: [f32; 4],
}

pub(super) fn device_states(tank: &Tank) -> [Option<DeviceEvent>; 4] {
    let [left, right] = TRACKS;
    let [engine, fuel] = ENGINE_AND_FUEL;
    [left, right, engine, fuel].map(|device| {
        tank.condition
            .damage_state(device)
            .and_then(|state| state.change())
    })
}

impl ParkedHud {
    pub(in crate::infrastructure) fn capture(target: &Participant) -> Self {
        let tank = &target.tank;
        let [left, right] = TRACKS;
        let [engine, fuel] = ENGINE_AND_FUEL;
        Self {
            health: target.visible_health(),
            rounds: tank.rounds().collect(),
            shells: tank.shell_settings(),
            reload: tank.reload_timers().map(|timer| timer.map(|r| r.deadline)),
            equipment: tank
                .consumables
                .iter()
                .map(|item| (item.quantity, item.ready_at))
                .collect(),
            devices: device_states(tank),
            repairs: [left, right, engine, fuel].map(|device| tank.condition.repair(device)),
            crew: tank.condition.injured_crew().collect(),
            drowning: target.drowning.as_ref().map(|state| state.deadline),
            overturn: tank.recovery.status,
            fixed_aim: tank.fixed_aim(),
            targeting: tank.targeting_modifiers(),
        }
    }

    #[tracing::instrument(name = "battles.parked_vehicle_hud", skip_all, fields(
        ddd.bounded_context.name = "battles", input.entity_id = target.vehicle.entity_id,
        input.participant.id = viewer.0, output.properties.count = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    ), err)]
    pub(in crate::infrastructure) fn publish_changes(
        &self,
        previous: &Self,
        wire: &ArenaWire,
        delivery: &mut impl ArenaDelivery,
        viewer: ParticipantId,
        target: &Participant,
        clock: (Instant, f32),
    ) -> Result<()> {
        let component = wire
            .dispatch
            .entity_from_id(wire.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        let vehicle = target.vehicle.entity_id;
        let tank = &target.tank;
        let (now, time) = clock;
        let mut fields = if (previous.health > 0 && self.health <= 0)
            || previous.rounds != self.rounds
            || previous.shells != self.shells
            || previous.reload != self.reload
            || previous.equipment != self.equipment
        {
            own_state(component, vehicle, tank, now, time)?
        } else {
            Fields::new()
        };
        if previous.health != self.health {
            fields.insert(
                "vehicleHealthInfo",
                own_health(
                    component,
                    vehicle,
                    self.health,
                    target.death.map_or(0, |death| death.reason as i8),
                )?,
            );
        }
        let events = std::array::from_fn(|i| match (previous.devices[i], self.devices[i]) {
            (Some(DeviceEvent::Broken), Some(DeviceEvent::Damaged)) => {
                Some(DeviceEvent::RepairedCritical)
            }
            (Some(_), None) => Some(DeviceEvent::Repaired),
            (before, after) if before != after => after,
            _ => None,
        });
        let (mut damage, mut repairs) = wire.device_hud_rows(component, tank, events, 0, clock)?;
        if previous.repairs != self.repairs {
            if self.health <= 0 {
                repairs.extend(wire.cancelled_repair_rows(
                    component,
                    previous.repairs.map(|repair| repair.is_some()),
                )?);
            }
            fields.insert("destroyedDevicesIsRepairing", WireValue::Seq(repairs));
        }
        damage.extend(
            wire.crew_hud_rows(
                component,
                self.crew
                    .iter()
                    .copied()
                    .filter(|id| !previous.crew.contains(id)),
                0,
                false,
            )?,
        );
        damage.extend(
            wire.crew_hud_rows(
                component,
                previous
                    .crew
                    .iter()
                    .copied()
                    .filter(|id| !self.crew.contains(id)),
                0,
                true,
            )?,
        );
        if !damage.is_empty() {
            fields.insert("vehicleDamageInfoList", WireValue::Seq(damage));
        }
        if previous.drowning != self.drowning {
            let (level, times) = self.drowning.map_or((0, [0.0; 2]), |end| {
                (2, [f64::from(time), end.as_secs_f64()])
            });
            fields.insert("drownLevel", drown_level(component, level, times)?);
        }
        if previous.overturn != self.overturn {
            fields.insert(
                "overturnLevel",
                overturn_value(component, self.overturn, f64::from(time))?,
            );
        }
        if previous.targeting != self.targeting {
            fields.insert("targetingInfo", targeting_info(component, tank)?);
        }
        if previous.fixed_aim != self.fixed_aim {
            fields.insert("fixAngles", fixed_aim_value(component, self.fixed_aim)?);
        }
        tracing::Span::current().record("output.properties.count", fields.len());
        let fatal_health = if self.health <= 0 {
            fields.remove_entry("vehicleHealthInfo")
        } else {
            None
        };
        let mut records = hud_records(component, fields)?;
        if let Some(health) = fatal_health {
            records.extend(hud_records(component, Fields::from([health]))?);
        }
        send_hud_records(delivery, viewer, OBSERVED_ENTITY_NODE, &records).inspect_err(|_| {
            tracing::Span::current().record("otel.status_code", "ERROR");
        })
    }
}
