use super::*;

#[derive(Clone, PartialEq)]
pub(in crate::infrastructure) struct ParkedHud {
    health: i16,
    death_reason: Option<i8>,
    rounds: Vec<(i32, u16, u16)>,
    shells: [i32; 2],
    reload: [Option<Instant>; 2],
    base_reload_times: [f32; 3],
    equipment: Vec<(u16, Option<Instant>)>,
    devices: [Option<DeviceEvent>; 4],
    repairs: [Option<(Instant, Instant)>; 4],
    crew: Vec<u32>,
    drowning: Option<DrownWarning>,
    overturn: OverturnStatus,
    fixed_aim: Option<[f32; 2]>,
    targeting: [f32; 4],
    view_range: u16,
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

impl Battle {
    pub(in crate::infrastructure) fn publish_parked_collision_damage(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        victim: ParticipantId,
        criticals: &crate::domain::devices::Criticals,
        source: DamageInfoSource,
        clock: (Instant, f32),
    ) {
        let events = criticals.hud_events();
        if !events.iter().any(Option::is_some) && criticals.injured_crew.is_empty() {
            return;
        }
        let Some(target) = self.players.get(&victim).filter(|target| target.departed) else {
            return;
        };
        let entity = target.vehicle.entity_id;
        let viewers: Vec<_> = self
            .players
            .iter()
            .filter_map(|(&peer, viewer)| {
                (viewer.entered && viewer.spectating == Some(entity) && viewer.parked_hud.is_some())
                    .then_some(peer)
            })
            .collect();
        for viewer in viewers {
            let [Some(target), Some(observer)] = self.players.get_disjoint_mut([&victim, &viewer])
            else {
                continue;
            };
            let Some(previous) = observer.parked_hud.as_mut() else {
                continue;
            };
            let mut current = previous.clone();
            for (slot, (event, state)) in events
                .into_iter()
                .zip(device_states(&target.tank))
                .enumerate()
            {
                if event.is_some() {
                    current.devices[slot] = state;
                }
            }
            for &id in &criticals.injured_crew {
                if let Err(index) = current.crew.binary_search(&id) {
                    current.crew.insert(index, id);
                }
            }
            if let Err(error) =
                current.publish_changes((previous, source), wire, delivery, viewer, target, clock)
            {
                tracing::Span::current().record("otel.status_code", "ERROR");
                error!(%error, participant = viewer.0, "Parked collision HUD delivery failed");
                delivery.disconnect(viewer);
            } else {
                *previous = current;
            }
        }
    }
}

impl ParkedHud {
    pub(in crate::infrastructure) fn capture(target: &Participant) -> Self {
        let tank = &target.tank;
        let [left, right] = TRACKS;
        let [engine, fuel] = ENGINE_AND_FUEL;
        Self {
            health: target.visible_health(),
            death_reason: target.death.map(|death| death.reason as i8),
            rounds: tank.rounds().collect(),
            shells: tank.shell_settings(),
            reload: tank.reload_timers().map(|timer| timer.map(|r| r.deadline)),
            base_reload_times: tank.base_reload_times(),
            equipment: tank
                .consumables
                .iter()
                .map(|item| (item.quantity, item.ready_at))
                .collect(),
            devices: device_states(tank),
            repairs: [left, right, engine, fuel].map(|device| tank.condition.repair(device)),
            crew: tank.condition.injured_crew().collect(),
            drowning: target.drown_warning(),
            overturn: tank.recovery.status,
            fixed_aim: tank.fixed_aim(),
            targeting: tank.targeting_modifiers(),
            view_range: tank.view_range() as u16,
        }
    }

    #[tracing::instrument(name = "battles.parked_vehicle_hud", skip_all, fields(
        ddd.bounded_context.name = "battles", input.entity_id = target.vehicle.entity_id,
        input.participant.id = viewer.0, output.properties.count = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    ), err)]
    pub(in crate::infrastructure) fn publish_changes(
        &self,
        previous: (&Self, DamageInfoSource),
        wire: &ArenaWire,
        delivery: &mut impl ArenaDelivery,
        viewer: ParticipantId,
        target: &Participant,
        clock: (Instant, f32),
    ) -> Result<()> {
        let (previous, source) = previous;
        let component = wire
            .dispatch
            .entity_from_id(wire.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        let vehicle = target.vehicle.entity_id;
        let tank = &target.tank;
        let (now, time) = clock;
        let mut fields = if (previous.death_reason.is_none() && self.death_reason.is_some())
            || previous.rounds != self.rounds
            || previous.shells != self.shells
            || previous.base_reload_times != self.base_reload_times
            || previous.reload != self.reload
            || previous.equipment != self.equipment
        {
            weapon_state(
                component,
                vehicle,
                tank,
                (tank.health > 0).then_some((now, time)),
            )?
        } else {
            Fields::new()
        };
        if previous.health != self.health || previous.death_reason != self.death_reason {
            fields.insert(
                "vehicleHealthInfo",
                own_health(component, vehicle, self.health, self.death_reason)?,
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
        let (mut damage, mut repairs) =
            wire.device_hud_rows(component, tank, events, source, clock)?;
        if previous.repairs != self.repairs {
            if self.death_reason.is_some() {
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
                source,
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
                DamageInfoSource::Repair,
            )?,
        );
        if !damage.is_empty() {
            fields.insert("vehicleDamageInfoList", WireValue::Seq(damage));
        }
        if previous.drowning != self.drowning {
            fields.insert(
                "drownLevel",
                drown_level(component, self.drowning, f64::from(time))?,
            );
        }
        if previous.overturn != self.overturn {
            fields.insert(
                "overturnLevel",
                overturn_value(component, self.overturn, f64::from(time))?,
            );
        }
        if previous.view_range != self.view_range {
            fields.insert("syncVehicleAttrs", synced_attributes(component, tank)?);
        }
        if previous.targeting != self.targeting {
            fields.insert("targetingInfo", targeting_info(component, tank)?);
        }
        if previous.fixed_aim != self.fixed_aim {
            fields.insert("fixAngles", fixed_aim_value(component, self.fixed_aim)?);
        }
        tracing::Span::current().record("output.properties.count", fields.len());
        let fatal_health = if self.death_reason.is_some() {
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
