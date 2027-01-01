use super::*;
use crate::domain::{
    consumables::{
        ActiveVehicleEffects, Consumable, ConsumableDefinition, ConsumableEffect, ConsumableKind,
        ConsumableRejection,
    },
    devices::{DeviceEvent, ENGINE_AND_FUEL, TRACKS},
};
use wot_resources::catalog::ArtefactFamily;
use wot_shared_kernel::Device;

const EQUIPMENT_DESCRIPTOR_TYPE: i32 = 11;

pub(super) fn load(resources: &ResourceBundle) -> Result<HashMap<u16, ConsumableDefinition>> {
    let xml = resources.artefacts(ArtefactFamily::Equipment)?;
    let mut definitions = HashMap::new();
    for (_, value) in xml.iter_children_all() {
        let Some(entry) = value.as_element() else {
            continue;
        };
        let tags = entry.get_child_string("tags").unwrap_or_default();
        if entry.get_child_string("type").unwrap_or("regular") != "regular"
            || tags
                .split_whitespace()
                .any(|tag| matches!(tag, "builtin" | "notForRegularSlot" | "notForSale"))
        {
            continue;
        }
        let kind = tags.split_whitespace().find_map(|tag| match tag {
            "repairkit" => Some(ConsumableKind::Repair),
            "medkit" => Some(ConsumableKind::Medical),
            "extinguisher" => Some(ConsumableKind::Extinguisher),
            _ => None,
        });
        let (Some(kind), Some(id), Some(script)) = (
            kind,
            entry
                .get_child_integer("id")
                .and_then(|id| u16::try_from(id).ok()),
            entry.get_child_element("script"),
        ) else {
            continue;
        };
        let reuse = script.get_child_integer("reuseCount").unwrap_or_default();
        let cooldown = script
            .get_child_integer("cooldownSeconds")
            .unwrap_or_default();
        definitions.insert(
            id,
            ConsumableDefinition {
                id,
                kind,
                cooldown: u16::try_from(cooldown.clamp(0, i64::from(i16::MAX)))?,
                quantity: u16::try_from(reuse.saturating_add(1).clamp(1, i64::from(u16::MAX)))?,
                reusable: reuse == -1,
                automatic: script.get_child_boolean("autoactivate") == Some(true),
            },
        );
    }
    Ok(definitions)
}

pub(super) struct CrewExtra {
    pub index: u8,
    pub injury_flag: u32,
}

pub(super) fn crew_extras(resources: &ResourceBundle) -> Result<HashMap<u32, CrewExtra>> {
    let armor = resources.armor_definitions()?;
    let vehicle = resources.vehicle_defaults()?;
    let extras = vehicle
        .get_child_element("extras")
        .context("Missing vehicle extras")?;
    let mut indices = HashMap::new();
    for (id, material) in armor.materials.values() {
        let Some(extra) = material.get_child_string("extra") else {
            continue;
        };
        let role = extras
            .iter_children_all()
            .enumerate()
            .find_map(|(index, (name, value))| {
                (name == extra).then_some(())?;
                Some((
                    u8::try_from(index + 1).ok()?,
                    value.as_element()?.get_child_string("tankmanRole")?,
                ))
            });
        if let Some((index, role)) = role {
            let injury_flag = match role {
                "commander" => 1 << 24,
                "driver" => 1 << 25,
                "radioman" => 1 << 26,
                "gunner" => 1 << 27,
                "loader" => 1 << 28,
                _ => 0,
            };
            indices.insert(*id, CrewExtra { index, injury_flag });
        }
    }
    Ok(indices)
}

impl ArenaWire {
    pub(super) fn installed_consumables(&self, descriptors: &[i32]) -> Vec<Consumable> {
        descriptors
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(slot, descriptor)| {
                if descriptor & 0xff != EQUIPMENT_DESCRIPTOR_TYPE {
                    return None;
                }
                let id = (descriptor >> 8) as u16;
                self.consumables
                    .get(&id)
                    .map(|&definition| {
                        u8::try_from(slot + 1)
                            .map(|slot| Consumable::new(definition, descriptor, slot))
                    })?
                    .ok()
            })
            .collect()
    }
}

impl Battle {
    #[tracing::instrument(name = "battles.activate_consumable", skip_all, fields(
        ddd.bounded_context.name = "battles", input.participant.id = peer.0,
        input.equipment.id = id, input.equipment.automatic = automatic,
        output.devices.count = tracing::field::Empty, output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    ))]
    pub(super) fn activate_consumable(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        id: u16,
        now: Instant,
        automatic: bool,
    ) -> &'static str {
        let span = tracing::Span::current();
        let outcome = self.apply_consumable(delivery, wire, peer, id, now);
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                span.record("otel.status_code", "ERROR");
                error!(%error, "Consumable state delivery failed");
                delivery.disconnect(peer);
                "delivery_failed"
            }
        };
        span.record("output.outcome", outcome);
        outcome
    }

    fn apply_consumable(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        id: u16,
        now: Instant,
    ) -> Result<&'static str> {
        let Some(player) = self.players.get_mut(&peer) else {
            return Ok("vehicle_unavailable");
        };
        let active = ActiveVehicleEffects {
            stunned: player.pending_stun.is_some(),
            on_fire: player.active_fire.is_some(),
        };
        let activation = match player
            .track_targeting_change(None, |tank| tank.activate_consumable(id, active, now))
        {
            Ok(activation) => activation,
            Err(ConsumableRejection::VehicleUnavailable) => return Ok("vehicle_unavailable"),
            Err(ConsumableRejection::NotInstalled) => return Ok("consumable_unavailable"),
            Err(ConsumableRejection::NotReady) => return Ok("consumable_not_ready"),
            Err(ConsumableRejection::NoEffect) => return Ok("consumable_no_effect"),
        };
        if let Some(item) = player
            .tank
            .consumables
            .iter()
            .find(|item| item.definition.id == id)
            && !player.score.used_consumables.contains(&item.descriptor)
        {
            player.score.used_consumables.push(item.descriptor);
        }
        if activation.cooldown_started && player.entered {
            player
                .consumable_activations
                .insert(id, tracing::Span::current());
        }
        let restored = activation.effect.restored_devices();
        tracing::Span::current().record("output.devices.count", restored.len());
        let events = [TRACKS[0], TRACKS[1], ENGINE_AND_FUEL[0], ENGINE_AND_FUEL[1]]
            .map(|device| restored.contains(&device).then_some(DeviceEvent::Repaired));
        for (parent, event) in player.device_hud_repair_parents.iter_mut().zip(events) {
            if event.is_some() {
                *parent = None;
            }
        }
        match &activation.effect {
            ConsumableEffect::ModulesRepaired(_) => player.device_repair_parent = None,
            ConsumableEffect::CrewTreated {
                stun_removed: true, ..
            } => {
                player.pending_stun = None;
                player.spotting_parent = Some(tracing::Span::current());
            }
            ConsumableEffect::CrewTreated {
                stun_removed: false,
                ..
            } => (),
            ConsumableEffect::FireExtinguished => player.active_fire = None,
        }
        self.publish_consumable_effect(delivery, wire, peer, &activation.effect, events, now)?;
        Ok("consumable_activated")
    }

    fn publish_consumable_effect(
        &self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        peer: ParticipantId,
        effect: &ConsumableEffect,
        events: [Option<DeviceEvent>; 4],
        now: Instant,
    ) -> Result<()> {
        let player = self
            .players
            .get(&peer)
            .context("Consumable user disappeared")?;
        let entity = player.vehicle.entity_id;
        let row = player.roster_row;
        let time = now.saturating_duration_since(self.started_at).as_secs_f32();
        for (&recipient, viewer) in self.players.iter().filter(|(_, viewer)| viewer.entered) {
            if viewer.visible_vehicles.contains(&entity) {
                if matches!(effect, ConsumableEffect::FireExtinguished)
                    && (recipient == peer || viewer.fire_roots.contains(&row))
                    && let Err(error) = wire.publish_fire_stop(delivery, recipient, row)
                {
                    report_delivery_error(delivery, recipient, error);
                }
                if matches!(
                    effect,
                    ConsumableEffect::CrewTreated {
                        stun_removed: true,
                        ..
                    }
                ) && let Err(error) = wire.vehicle_properties(
                    delivery,
                    recipient,
                    entity,
                    [("stunInfo", ScriptValue::Float64(0.0))],
                ) {
                    report_delivery_error(delivery, recipient, error);
                }
                if events[..2].iter().any(Option::is_some)
                    && let Err(error) =
                        wire.publish_broken_tracks(delivery, recipient, entity, &player.tank)
                {
                    report_delivery_error(delivery, recipient, error);
                }
            }
        }
        if player.entered {
            if events.iter().any(Option::is_some) {
                wire.publish_device_damage(
                    delivery,
                    peer,
                    &player.tank,
                    events,
                    wire::DamageInfoSource::Repair,
                    (now, time),
                )?;
            }
            wire.publish_crew_damage(
                delivery,
                peer,
                effect
                    .restored_devices()
                    .iter()
                    .copied()
                    .filter_map(|device| {
                        if let Device::Crew(id) = device {
                            Some(id)
                        } else {
                            None
                        }
                    }),
                wire::DamageInfoSource::Repair,
            )?;
            wire.publish_own_state(delivery, peer, player, player.entered, now, time)?;
        }
        Ok(())
    }

    pub(super) fn advance_consumables(
        &mut self,
        delivery: &mut impl ArenaDelivery,
        wire: &ArenaWire,
        now: Instant,
    ) {
        let time = now.saturating_duration_since(self.started_at).as_secs_f32();
        for (&peer, player) in &mut self.players {
            if player.tank.health <= 0 {
                continue;
            }
            let mut ready = Vec::new();
            for item in &mut player.tank.consumables {
                if item.finish_cooldown_if_due(now)
                    && let Some(parent) = player.consumable_activations.remove(&item.definition.id)
                {
                    ready.push((item.definition.id, parent));
                }
            }
            for (id, parent) in ready {
                let span = tracing::info_span!(parent: &parent, "battles.consumable_ready",
                    ddd.bounded_context.name = "battles", input.participant.id = peer.0,
                    input.equipment.id = id, otel.status_code = tracing::field::Empty);
                span.in_scope(|| {
                    if let Err(error) =
                        wire.publish_own_state(delivery, peer, player, player.entered, now, time)
                    {
                        report_delivery_error(delivery, peer, error);
                    }
                });
            }
        }
    }
}

fn report_delivery_error(
    delivery: &mut impl ArenaDelivery,
    recipient: ParticipantId,
    error: anyhow::Error,
) {
    tracing::Span::current().record("otel.status_code", "ERROR");
    error!(%error, "Consumable state delivery failed");
    delivery.disconnect(recipient);
}
