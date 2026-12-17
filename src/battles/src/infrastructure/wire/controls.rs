use super::*;
use crate::application::bots::{BotCombatEvent, BotDevice, BotDeviceChange};
use crate::domain::{
    armor::{ArmorOutcome, ImpactSegment},
    devices::{DeviceEvent, ENGINE_AND_FUEL, TRACKS},
    vehicle::{GunRay, Shot, Tank},
};
use std::{collections::VecDeque, time::Instant};
use wot_platform::mercury::{
    app::{
        client::element::{FixedEntityProperty, VariableEntityProperty, id::ENTITY_PROPERTY},
        dispatch::PropertyDef,
    },
    net::element::ElementLength,
};
use wot_shared_kernel::ShellEffects;

mod parked;
mod siege;
pub(in crate::infrastructure) use parked::ParkedHud;

#[derive(Clone, Copy)]
pub(in crate::infrastructure) enum DamageInfoSource {
    Shot(u32),
    Ramming(u32),
    WorldCollision(u32),
    Repair,
}

impl DamageInfoSource {
    fn entity(self) -> u32 {
        match self {
            Self::Shot(id) | Self::Ramming(id) | Self::WorldCollision(id) => id,
            Self::Repair => 0,
        }
    }

    fn crew_index(self) -> u8 {
        match self {
            Self::Shot(_) => 7,
            Self::Ramming(_) => 2,
            Self::WorldCollision(_) => 17,
            Self::Repair => 19,
        }
    }

    fn device_change(self, event: DeviceEvent) -> Option<(u8, BotDeviceChange)> {
        let (damaged, destroyed) = match self {
            Self::Shot(_) => (3, 4),
            Self::Ramming(_) => (5, 6),
            Self::WorldCollision(_) => (11, 12),
            Self::Repair => (0, 1),
        };
        match event {
            DeviceEvent::Damaged => Some((damaged, BotDeviceChange::Damaged)),
            DeviceEvent::Broken => Some((destroyed, BotDeviceChange::Broken)),
            DeviceEvent::RepairedCritical => Some((15, BotDeviceChange::RepairedCritical)),
            DeviceEvent::Repaired => Some((16, BotDeviceChange::Repaired)),
            DeviceEvent::RepairRestarted => None,
        }
    }
}

pub(super) const OWN_ENTITY_NODE: u16 = 1024;
const GUN_MARKER_COMPONENT_NODE: u16 = 2048;
pub(super) const OBSERVED_ENTITY_NODE: u16 = 3072;
type Fields = BTreeMap<&'static str, WireValue>;

// One byte for the array count and 16 bytes per hit point in a Variable8 property.
const MAX_DAMAGE_STICKERS: usize = 15;

#[derive(Clone, Copy)]
struct DamageSticker {
    segment: u64,
    params: u32,
}

#[derive(Default)]
pub(in super::super) struct DamageStickers(VecDeque<DamageSticker>);

impl DamageStickers {
    pub(in super::super) fn add(&mut self, impact: ShotImpact) -> bool {
        let Some(sticker) = impact.sticker() else {
            return false;
        };
        if self
            .0
            .iter()
            .any(|previous| previous.segment == sticker.segment)
        {
            return false;
        }
        if self.0.len() == MAX_DAMAGE_STICKERS {
            self.0.pop_front();
        }
        self.0.push_back(sticker);
        true
    }

    pub(in super::super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(in super::super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn value(&self) -> WireValue {
        WireValue::Seq(
            self.0
                .iter()
                .map(|sticker| hit_point(sticker.segment, sticker.params))
                .collect(),
        )
    }
}

fn hit_point(segment: u64, params: u32) -> WireValue {
    WireValue::Dict(BTreeMap::from([
        ("networkID".into(), WireValue::UInt32(0)),
        ("segment".into(), WireValue::UInt64(segment)),
        ("params".into(), WireValue::UInt32(params)),
    ]))
}

#[derive(Clone, Copy)]
pub(in super::super) struct ShotImpact {
    attacker: u32,
    damage: i16,
    damage_factor: u8,
    segment: u64,
    params: u32,
    track_impact: Option<ImpactSegment>,
    pierced_screen: Option<ImpactSegment>,
    critical_effect: Option<u8>,
    effects: ShellEffects,
    outcome: ArmorOutcome,
    speed: f32,
}

impl ShotImpact {
    pub(in super::super) fn new(
        attacker: u32,
        damage: i16,
        max_health: i16,
        contact: ImpactSegment,
        outcome: ArmorOutcome,
        effects: ShellEffects,
        speed: f32,
    ) -> Self {
        let effect = match outcome {
            ArmorOutcome::Penetrated => 4,
            ArmorOutcome::Ricochet => 2,
            ArmorOutcome::Blocked
            | ArmorOutcome::ScreenBlocked
            | ArmorOutcome::Spall
            | ArmorOutcome::DirectBlast => 3,
            ArmorOutcome::ScreenPenetrated => 0,
        };
        let visual = if outcome == ArmorOutcome::Penetrated && damage == 0 {
            3
        } else {
            effect
        };
        let segment = encode_impact_segment(contact, visual);
        Self {
            attacker,
            damage,
            damage_factor: (i32::from(damage) * 255 / i32::from(max_health.max(1))).clamp(0, 255)
                as u8,
            segment,
            params: (u32::from((effects.caliber_mm * 10.0) as u16) << 8)
                | (u32::from(effects.kind) << 4)
                | u32::from(effect),
            track_impact: None,
            pierced_screen: None,
            critical_effect: None,
            effects,
            outcome,
            speed,
        }
    }

    pub(in super::super) fn on_wreck(mut self) -> Self {
        if self.outcome == ArmorOutcome::Penetrated {
            // The wreck's penetrated plate uses ARMOR_PIERCED_NO_DAMAGE in both packed fields.
            self.segment &= !0xff;
            self.params &= !0x0f;
        }
        self
    }

    fn sticker(self) -> Option<DamageSticker> {
        let id = match self.outcome {
            ArmorOutcome::Penetrated if self.damage > 0 => self.effects.pierced_sticker,
            ArmorOutcome::Ricochet
            | ArmorOutcome::Blocked
            | ArmorOutcome::ScreenBlocked
            | ArmorOutcome::DirectBlast => self.effects.resisted_sticker,
            _ => None,
        }?;
        Some(DamageSticker {
            segment: (self.segment & !0xff) | u64::from(id),
            params: self.params | (u32::from(self.effects.prefab_index) << 24),
        })
    }

    pub(in super::super) fn with_contact_feedback(
        mut self,
        track_impact: Option<ImpactSegment>,
        pierced_screen: Option<ImpactSegment>,
        reflected: bool,
    ) -> Self {
        self.track_impact = track_impact.filter(|_| self.damage == 0);
        self.pierced_screen = pierced_screen.filter(|screen| Some(*screen) != self.track_impact);
        if self.outcome == ArmorOutcome::Ricochet && (reflected || pierced_screen.is_some()) {
            const INTERMEDIATE_RICOCHET: u8 = 1;
            self.segment = (self.segment & !0xff) | u64::from(INTERMEDIATE_RICOCHET);
        }
        self
    }

    pub(in super::super) fn with_device_effect(mut self, critical_flags: u32) -> Self {
        const CRITICAL_HIT: u8 = 5;
        const ARMOR_PIERCED_DEVICE_DAMAGED: u8 = 6;
        self.critical_effect = if critical_flags & 0x0fff != 0 {
            Some(ARMOR_PIERCED_DEVICE_DAMAGED)
        } else if critical_flags != 0 {
            Some(CRITICAL_HIT)
        } else {
            None
        };
        self
    }

    fn args(self) -> Vec<WireValue> {
        let blast_damage = matches!(
            self.outcome,
            ArmorOutcome::Spall | ArmorOutcome::DirectBlast
        ) && self.damage > 0;
        let point = if let (Some(contact), Some(effect)) = (self.track_impact, self.critical_effect)
        {
            hit_point(encode_impact_segment(contact, effect), self.params & !0xf)
        } else if let Some(effect) = self.critical_effect.filter(|_| !blast_damage) {
            hit_point((self.segment & !0xff) | u64::from(effect), self.params)
        } else {
            hit_point(self.segment, self.params)
        };
        let mut points = Vec::new();
        if let Some(screen) = self.pierced_screen {
            points.push(hit_point(
                encode_impact_segment(screen, 0),
                self.params & !0xf,
            ));
        }
        points.push(point);
        if blast_damage {
            const ARMOR_PIERCED: u8 = 4;
            points.push(hit_point(
                (self.segment & !0xff) | u64::from(self.critical_effect.unwrap_or(ARMOR_PIERCED)),
                self.params,
            ));
        }
        vec![
            WireValue::Int32(self.attacker as i32),
            WireValue::Seq(points),
            WireValue::UInt8(self.effects.legacy_index),
            WireValue::UInt8(self.effects.prefab_index),
            WireValue::Int32(i32::from(self.damage)),
            WireValue::UInt8(self.damage_factor),
            WireValue::UInt8(u8::from(
                self.track_impact.is_some()
                    || matches!(
                        self.outcome,
                        ArmorOutcome::ScreenPenetrated | ArmorOutcome::ScreenBlocked
                    ),
            )),
            WireValue::Float32(self.speed),
            WireValue::UInt8(0),
        ]
    }
}

fn encode_impact_segment(contact: ImpactSegment, effect: u8) -> u64 {
    let [ax, ay, az] = contact.start;
    let [bx, by, bz] = contact.end;
    u64::from_le_bytes([effect, contact.part, ax, ay, az, bx, by, bz])
}

pub(super) fn track_extras(resources: &ResourceBundle) -> Result<[u8; 2]> {
    let definition = resources.vehicle_defaults()?;
    let extras = definition
        .get_child_element("extras")
        .context("Missing vehicle extras")?;
    let mut indices = [None; 2];
    for (index, (name, value)) in extras.iter_children_all().enumerate() {
        let side = match name.as_str() {
            "leftTrack0Health" => 0,
            "rightTrack0Health" => 1,
            _ => continue,
        };
        let class = value
            .as_element()
            .context("Missing track extra definition")?;
        anyhow::ensure!(
            class
                .value
                .as_string()
                .and_then(|class| class.split(':').next())
                .map(str::trim)
                == Some("TrackHealth"),
            "Unexpected class for {name}"
        );
        // The client reserves index zero for its implicit NoneExtra.
        indices[side] = Some(u8::try_from(index + 1)?);
    }
    Ok([
        indices[0].context("Missing left track extra")?,
        indices[1].context("Missing right track extra")?,
    ])
}

impl ArenaWire {
    pub(in super::super) fn bind_fixed_property(
        dispatch: &ScriptDispatch,
        entity_type: u16,
        name: &str,
        value: &WireValue,
        bytes: u32,
    ) -> Result<u8> {
        Self::bind_property(
            dispatch,
            entity_type,
            name,
            value,
            ElementLength::Fixed(bytes),
        )
    }

    pub(super) fn bind_wheel_property(
        dispatch: &ScriptDispatch,
        entity_type: u16,
        name: &str,
    ) -> Result<u8> {
        Self::bind_property(
            dispatch,
            entity_type,
            name,
            &WireValue::Seq(vec![WireValue::UInt8(127)]),
            ElementLength::Variable8,
        )
    }

    fn bind_property(
        dispatch: &ScriptDispatch,
        entity_type: u16,
        name: &str,
        value: &WireValue,
        length: ElementLength,
    ) -> Result<u8> {
        let properties = &dispatch
            .entity_from_id(entity_type)
            .context("Missing arena entity")?
            .properties;
        let (index, property) = properties
            .iter()
            .enumerate()
            .find(|(_, property)| &*property.name == name)
            .with_context(|| format!("Missing arena property {name}"))?;
        let (element, sub_id) = ENTITY_PROPERTY
            .from_exposed_id(u16::try_from(properties.len())?, u16::try_from(index)?);
        anyhow::ensure!(
            sub_id.is_none() && property.length == length && property.ty.is_instance(value),
            "Invalid arena property {name} framing"
        );
        Ok(element)
    }

    pub(in super::super) fn publish_gun_angles(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        entity_id: u32,
        value: u16,
    ) -> Result<()> {
        delivery.send_arena_property(
            client,
            Some(entity_id),
            self.gun_angles_element,
            FixedEntityProperty {
                element_id: self.gun_angles_element,
                bytes: value.to_le_bytes(),
            },
        )?;
        Ok(())
    }

    pub(in super::super) fn publish_hull_aim(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        direction: Vec3,
        tracks: [f32; 2],
        rpm: f32,
    ) -> Result<()> {
        let packed = pack_hull_aim(direction, tracks, rpm);
        delivery.send_arena_property(
            client,
            None,
            self.hull_aim_element,
            FixedEntityProperty {
                element_id: self.hull_aim_element,
                bytes: packed.to_le_bytes(),
            },
        )?;
        if let Some(peer) = delivery.bot(client) {
            peer.track_motion = Some(decode_track_motion(packed));
        }
        Ok(())
    }

    #[tracing::instrument(name = "battles.gun_lock", skip_all, fields(
        ddd.bounded_context.name = "battles", input.participant.id = client.0, input.aim.locked = locked,
        otel.status_code = tracing::field::Empty, output.delivered.count = tracing::field::Empty,
    ), err)]
    pub(in super::super) fn publish_gun_lock(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        locked: bool,
    ) -> Result<()> {
        let result = delivery.send_arena_property(
            client,
            None,
            self.gun_lock_element,
            FixedEntityProperty {
                element_id: self.gun_lock_element,
                bytes: [u8::from(locked)],
            },
        );
        let span = tracing::Span::current();
        span.record("output.delivered.count", u8::from(result.is_ok()));
        if result.is_err() {
            span.record("otel.status_code", "ERROR");
        }
        Ok(result?)
    }

    pub(in super::super) fn publish_engine_gear(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        gear: u8,
    ) -> Result<()> {
        delivery.send_arena_property(
            client,
            None,
            self.engine_gear_element,
            FixedEntityProperty {
                element_id: self.engine_gear_element,
                bytes: [gear],
            },
        )?;
        if let Some(peer) = delivery.bot(client) {
            peer.engine_gear = Some(gear);
        }
        Ok(())
    }

    pub(in super::super) fn publish_engine_mode(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        entity_id: u32,
        mode: [u8; 2],
    ) -> Result<()> {
        delivery.send_arena_property(
            client,
            Some(entity_id),
            self.engine_mode_element,
            FixedEntityProperty {
                element_id: self.engine_mode_element,
                bytes: mode,
            },
        )?;
        Ok(())
    }

    pub(in super::super) fn publish_wheels(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        entity_id: u32,
        steering: bool,
        values: &[u8],
    ) -> Result<()> {
        let element_id = if steering {
            self.wheels_steering_element
        } else {
            self.wheels_scroll_element
        };
        let mut bytes = Vec::with_capacity(values.len() + 1);
        bytes.write_blob_variable(values)?;
        delivery.send_arena_property(
            client,
            Some(entity_id),
            element_id,
            VariableEntityProperty { element_id, bytes },
        )?;
        Ok(())
    }

    pub(super) fn gun_marker_component(&self, dispatch: &ScriptDispatch) -> Result<NrlCreateNode> {
        let (component, _, property) = self.gun_marker_property(dispatch)?;
        anyhow::ensure!(
            property.volatile && property.ty.is_instance(&WireValue::None),
            "Invalid GunMarkerComponent.gunMarker schema"
        );
        gun_marker_value(
            &property.ty,
            GunRay {
                origin: Vec3::ZERO,
                direction: Vec3::Z,
                speed: crate::contract::BattleParameters::default().fallback_gun_ray_speed_mps,
            },
            0.005,
        )?;
        let mut data = Vec::new();
        write_component_node(
            &mut data,
            component,
            self.gun_marker_nrl_type,
            OWN_ENTITY_NODE,
            GUN_MARKER_COMPONENT_NODE,
            BTreeMap::from([("gunMarker", WireValue::None)]),
        )?;
        Ok(NrlCreateNode(data))
    }

    pub(in super::super) fn publish_gun_marker(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        ray: GunRay,
        dispersion: f32,
    ) -> Result<()> {
        let (_, node, property) = self.gun_marker_property(&self.dispatch)?;
        let value = gun_marker_value(&property.ty, ray, dispersion)?;
        let mut record = node.to_be_bytes().to_vec();
        value.write(&mut record, &property.ty)?;
        delivery.send_arena_element(client, NrlData(record))?;
        delivery.send_arena_element(client, ApplyNrlUpdate {})?;
        Ok(())
    }

    fn gun_marker_property<'a>(
        &self,
        dispatch: &'a ScriptDispatch,
    ) -> Result<(&'a EntityDispatch, u16, &'a PropertyDef)> {
        let component = dispatch
            .entity_from_id(self.gun_marker_type)
            .context("Missing GunMarkerComponent")?;
        let (index, property) = component
            .properties
            .iter()
            .enumerate()
            .find(|(_, property)| &*property.name == "gunMarker")
            .context("Missing GunMarkerComponent.gunMarker")?;
        let node = (GUN_MARKER_COMPONENT_NODE + 1)
            .checked_add(u16::try_from(index)?)
            .context("GunMarkerComponent node overflow")?;
        Ok((component, node, property))
    }

    pub(super) fn validate_controls(&self) -> Result<()> {
        let dispatch = &self.dispatch;
        let own = dispatch
            .entity_from_id(self.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        fixed_aim_value(own, Some([0.0, 0.0]))?;
        fixed_aim_value(own, None)?;
        drown_level(
            own,
            Some(DrownWarning::Danger {
                deadline: Duration::from_secs(1),
            }),
            0.0,
        )?;
        overturn_value(
            own,
            OverturnStatus::Countdown {
                start: 0.0,
                deadline: 1.0,
            },
            0.0,
        )?;
        for (name, fields) in [
            (
                "vehicleDamageInfoList",
                [
                    ("extraIndex", WireValue::UInt8(1)),
                    ("damageIndex", WireValue::UInt8(4)),
                    ("entityID", WireValue::Int32(0)),
                    ("equipmentID", WireValue::UInt16(0)),
                    ("damageExtIndex", WireValue::Int8(-1)),
                ],
            ),
            (
                "destroyedDevicesIsRepairing",
                [
                    ("extraIndex", WireValue::UInt8(1)),
                    ("progress", WireValue::UInt8(0)),
                    ("endTime", WireValue::Float32(1.0)),
                    ("timeLeft", WireValue::Float32(1.0)),
                    ("repairMode", WireValue::UInt8(0)),
                ],
            ),
        ] {
            dict(rows(property_type(own, name)?)?, fields)?;
        }
        let vehicle = dispatch
            .entity_from_id(self.vehicle_type)
            .context("Missing Vehicle")?;
        properties_by_id(
            vehicle,
            [(
                "publicStateModifiers",
                WireValue::Seq(self.track_extras.map(WireValue::UInt8).to_vec()),
            )],
        )?;
        let methods = &vehicle.client_methods;
        for (name, args) in [
            (
                "showShooting",
                vec![WireValue::UInt8(1), WireValue::Int8(0), WireValue::UInt8(0)],
            ),
            (
                "showDamageFromShot",
                ShotImpact::new(
                    1,
                    1,
                    1,
                    ImpactSegment {
                        part: 1,
                        start: [128, 128, 0],
                        end: [128, 128, 255],
                    },
                    ArmorOutcome::Penetrated,
                    ShellEffects::default(),
                    crate::contract::BattleParameters::default().fallback_gun_ray_speed_mps,
                )
                .args(),
            ),
            (
                "showRammingEffect",
                vec![
                    WireValue::Float32(0.0),
                    WireValue::Float32(0.0),
                    WireValue::Vector3(Vec3::ZERO),
                ],
            ),
            (
                "onHealthChanged",
                vec![
                    WireValue::Int16(0),
                    WireValue::Int16(1),
                    WireValue::Int32(1),
                    WireValue::UInt8(0),
                    WireValue::Int8(-1),
                ],
            ),
        ] {
            let method = methods
                .iter()
                .find(|method| &*method.name == name)
                .with_context(|| format!("Missing Vehicle.{name}"))?;
            anyhow::ensure!(
                method.args.len() == args.len()
                    && method
                        .args
                        .iter()
                        .zip(&args)
                        .all(|(ty, arg)| ty.is_instance(arg)),
                "Invalid Vehicle.{name} arguments"
            );
        }
        Ok(())
    }

    #[tracing::instrument(name = "battles.fixed_aim", skip_all, fields(
        ddd.bounded_context.name = "battles", input.entity_id = vehicle.0,
        input.participant.id = client.0, input.aim.locked = angles.is_some(),
        output.outcome = tracing::field::Empty, output.delivered.count = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    ))]
    pub(in super::super) fn publish_fixed_aim(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        vehicle: (u32, bool),
        angles: Option<[f32; 2]>,
    ) -> Result<()> {
        let span = tracing::Span::current();
        let result = (|| {
            let component = self
                .dispatch
                .entity_from_id(self.own_vehicle_type)
                .context("Missing OwnVehicle")?;
            let value = fixed_aim_value(component, angles)?;
            self.publish_vehicle_hud_properties(
                delivery,
                client,
                component,
                BTreeMap::from([("fixAngles", value)]),
                vehicle.1,
            )
        })();
        span.record("output.delivered.count", u8::from(result.is_ok()));
        if let Err(error) = &result {
            span.record("output.outcome", "delivery_failed");
            span.record("otel.status_code", "ERROR");
            error!(%error, "Could not publish fixed vehicle aim");
        } else {
            span.record(
                "output.outcome",
                if angles.is_some() {
                    "locked"
                } else {
                    "released"
                },
            );
        }
        result
    }

    pub(super) fn own_component(&self, player: &Entrant) -> Result<NrlCreateNode> {
        self.vehicle_hud_component(
            player.vehicle_id,
            OWN_ENTITY_NODE,
            &player.configured_tank(self),
            (Instant::now(), 0.0),
            None,
        )
    }

    pub(super) fn vehicle_hud_component(
        &self,
        vehicle: u32,
        node: u16,
        tank: &Tank,
        clock: (Instant, f32),
        warning: Option<DrownWarning>,
    ) -> Result<NrlCreateNode> {
        let component = self
            .dispatch
            .entity_from_id(self.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        let (now, arena_time) = clock;
        let mut fields = own_state(component, vehicle, tank, now, arena_time)?;
        if let Some(status) = tank.siege_status(now, arena_time) {
            fields.insert("siegeStateStatus", siege::status_value(component, status)?);
        }
        let damage = parked::device_states(tank);
        let (mut damaged, repairs) =
            self.device_hud_rows(component, tank, damage, DamageInfoSource::Shot(0), clock)?;
        damaged.extend(self.crew_hud_rows(
            component,
            tank.condition.injured_crew(),
            DamageInfoSource::Shot(0),
        )?);
        fields.insert("vehicleDamageInfoList", WireValue::Seq(damaged));
        fields.insert("destroyedDevicesIsRepairing", WireValue::Seq(repairs));
        if warning.is_some() {
            fields.insert(
                "drownLevel",
                drown_level(component, warning, f64::from(arena_time))?,
            );
        }
        if tank.recovery.status != OverturnStatus::Safe {
            fields.insert(
                "overturnLevel",
                overturn_value(component, tank.recovery.status, f64::from(arena_time))?,
            );
        }
        if let Some(angles) = tank.fixed_aim() {
            fields.insert("fixAngles", fixed_aim_value(component, Some(angles))?);
        }
        fields.insert("syncVehicleAttrs", synced_attributes(component, tank)?);
        fields.insert("targetingInfo", targeting_info(component, tank)?);
        component_tree(component, self.own_vehicle_nrl_type, vehicle, node, fields)
    }

    pub(in super::super) fn publish_view_range(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        tank: &Tank,
        driver_entered: bool,
    ) -> Result<()> {
        let component = self
            .dispatch
            .entity_from_id(self.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        self.publish_vehicle_hud_properties(
            delivery,
            client,
            component,
            Fields::from([("syncVehicleAttrs", synced_attributes(component, tank)?)]),
            driver_entered,
        )
    }

    pub(in super::super) fn publish_targeting_info(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        tank: &Tank,
        driver_entered: bool,
    ) -> Result<()> {
        let component = self
            .dispatch
            .entity_from_id(self.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        self.publish_vehicle_hud_properties(
            delivery,
            client,
            component,
            Fields::from([
                ("targetingInfo", targeting_info(component, tank)?),
                ("syncVehicleAttrs", synced_attributes(component, tank)?),
            ]),
            driver_entered,
        )
    }

    #[tracing::instrument(name = "battles.overturn_recovery", skip_all, fields(
        ddd.bounded_context.name = "battles", input.entity_id = vehicle.0, input.participant.id = client.0,
        input.recovery.state = status.name(), input.recovery.duration_seconds = tracing::field::Empty,
        output.outcome = tracing::field::Empty, output.delivered.count = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    ))]
    pub(in super::super) fn publish_overturn(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        vehicle: (u32, bool),
        status: OverturnStatus,
        arena_time: f64,
        outcome: &'static str,
    ) -> Result<()> {
        let span = tracing::Span::current();
        if let Some([start, deadline]) = status.countdown() {
            span.record("input.recovery.duration_seconds", deadline - start);
        }
        let result = (|| {
            let component = self
                .dispatch
                .entity_from_id(self.own_vehicle_type)
                .context("Missing OwnVehicle")?;
            let value = overturn_value(component, status, arena_time)?;
            self.publish_vehicle_hud_properties(
                delivery,
                client,
                component,
                BTreeMap::from([("overturnLevel", value)]),
                vehicle.1,
            )
        })();
        if let Err(error) = &result {
            span.record("output.outcome", "delivery_failed");
            span.record("otel.status_code", "ERROR");
            error!(%error, "Could not publish overturned vehicle state");
        } else {
            span.record("output.outcome", outcome);
        }
        span.record("output.delivered.count", u32::from(result.is_ok()));
        result
    }

    pub(in super::super) fn publish_vehicle_health(
        &self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
        vehicle: u32,
        (previous, health): (i16, i16),
        attacker: u32,
        reason: u8,
    ) -> Result<()> {
        delivery.bot_combat(
            peer,
            crate::application::bots::BotCombatEvent::HealthChanged {
                vehicle,
                previous,
                health,
                attacker: (attacker != 0).then_some(attacker),
                reason,
            },
        );
        self.vehicle_properties(
            delivery,
            peer,
            vehicle,
            [("health", WireValue::Int16(health))],
        )?;
        delivery.arena_vehicle_method(
            peer,
            vehicle,
            "onHealthChanged",
            vec![
                WireValue::Int16(health),
                WireValue::Int16(previous),
                WireValue::Int32(attacker as i32),
                WireValue::UInt8(reason),
                WireValue::Int8(-1),
            ],
        )?;
        Ok(())
    }

    pub(in super::super) fn clear_observed_hazards(
        &self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
        drowning: bool,
        overturn: bool,
        time: f64,
    ) -> Result<()> {
        let component = self
            .dispatch
            .entity_from_id(self.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        let mut fields = Fields::new();
        if drowning {
            fields.insert("drownLevel", drown_level(component, None, time)?);
        }
        if overturn {
            fields.insert(
                "overturnLevel",
                overturn_value(component, OverturnStatus::Safe, 0.0)?,
            );
        }
        send_hud_records(
            delivery,
            peer,
            OBSERVED_ENTITY_NODE,
            &hud_records(component, fields)?,
        )
    }

    #[tracing::instrument(name = "battles.drowning_warning", skip_all, fields(
        ddd.bounded_context.name = "battles", input.participant.id = client.0,
        input.drowning.level = match warning { None => "safe", Some(DrownWarning::Caution) => "caution", Some(DrownWarning::Danger { .. }) => "danger" },
        input.arena.time_seconds = time, otel.status_code = tracing::field::Empty,
    ), err)]
    pub(in super::super) fn publish_drowning(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        warning: Option<DrownWarning>,
        time: f64,
        driver_entered: bool,
    ) -> Result<()> {
        let result = (|| {
            let own = self
                .dispatch
                .entity_from_id(self.own_vehicle_type)
                .context("Missing OwnVehicle")?;
            self.publish_vehicle_hud_properties(
                delivery,
                client,
                own,
                BTreeMap::from([("drownLevel", drown_level(own, warning, time)?)]),
                driver_entered,
            )
        })();
        if result.is_err() {
            tracing::Span::current().record("otel.status_code", "ERROR");
        }
        result
    }

    pub(in super::super) fn publish_own_health(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        vehicle: u32,
        health: i16,
        reason: i8,
    ) -> Result<()> {
        self.publish_vehicle_hud_health(
            delivery,
            client,
            vehicle,
            health,
            (health <= 0).then_some(reason),
            true,
        )
    }

    pub(in super::super) fn publish_vehicle_hud_health(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        vehicle: u32,
        health: i16,
        death_reason: Option<i8>,
        driver_entered: bool,
    ) -> Result<()> {
        let component = self
            .dispatch
            .entity_from_id(self.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        self.publish_vehicle_hud_properties(
            delivery,
            client,
            component,
            BTreeMap::from([(
                "vehicleHealthInfo",
                own_health(component, vehicle, health, death_reason)?,
            )]),
            driver_entered,
        )
    }

    pub(in super::super) fn publish_own_state(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        target: &Participant,
        driver_entered: bool,
        now: Instant,
        time: f32,
    ) -> Result<()> {
        let component = self
            .dispatch
            .entity_from_id(self.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        let values = own_state(component, target.vehicle.entity_id, &target.tank, now, time)?;
        self.publish_vehicle_hud_properties(delivery, client, component, values, driver_entered)
    }

    pub(in super::super) fn publish_destroyed_vehicle_hud(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        target: &Participant,
        cancelled_repairs: [bool; 4],
        driver_entered: bool,
    ) -> Result<()> {
        let component = self
            .dispatch
            .entity_from_id(self.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        let mut fields = weapon_state(component, target.vehicle.entity_id, &target.tank, None)?;
        if cancelled_repairs.contains(&true) {
            let repairs = self.cancelled_repair_rows(component, cancelled_repairs)?;
            fields.insert("destroyedDevicesIsRepairing", WireValue::Seq(repairs));
        }
        self.publish_vehicle_hud_properties(delivery, client, component, fields, driver_entered)
    }

    fn publish_own_properties(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        component: &EntityDispatch,
        values: Fields,
    ) -> Result<()> {
        self.publish_vehicle_hud_properties(delivery, client, component, values, true)
    }

    fn publish_vehicle_hud_properties(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        component: &EntityDispatch,
        values: Fields,
        driver_entered: bool,
    ) -> Result<()> {
        let observers = delivery.observer_huds().following(client).to_vec();
        let records = hud_records(component, values)?;
        let driver_result = if driver_entered {
            send_hud_records(delivery, client, OWN_ENTITY_NODE, &records)
        } else {
            Ok(())
        };
        for observer in observers {
            if let Err(error) = send_hud_records(delivery, observer, OBSERVED_ENTITY_NODE, &records)
            {
                tracing::Span::current().record("otel.status_code", "ERROR");
                error!(%error, participant = observer.0, "Could not deliver observed vehicle HUD");
                delivery.observer_huds().follow(observer, None);
                delivery.disconnect(observer);
            }
        }
        driver_result
    }

    pub(in super::super) fn publish_broken_tracks(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        vehicle: u32,
        tank: &Tank,
    ) -> Result<()> {
        self.vehicle_properties(
            delivery,
            client,
            vehicle,
            [("publicStateModifiers", self.broken_tracks_state(tank))],
        )
    }

    pub(super) fn broken_tracks_state(&self, tank: &Tank) -> WireValue {
        let extras = TRACKS
            .into_iter()
            .zip(self.track_extras)
            .filter(|(track, _)| tank.condition.disabled(*track))
            .map(|(_, extra)| WireValue::UInt8(extra))
            .collect();
        WireValue::Seq(extras)
    }

    pub(in super::super) fn publish_crew_damage(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        crew: impl IntoIterator<Item = u32>,
        source: DamageInfoSource,
    ) -> Result<()> {
        let component = self
            .dispatch
            .entity_from_id(self.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        let updates = self.crew_hud_rows(component, crew, source)?;
        if updates.is_empty() {
            return Ok(());
        }
        self.publish_own_properties(
            delivery,
            client,
            component,
            BTreeMap::from([("vehicleDamageInfoList", WireValue::Seq(updates))]),
        )
    }

    fn crew_hud_rows(
        &self,
        component: &EntityDispatch,
        crew: impl IntoIterator<Item = u32>,
        source: DamageInfoSource,
    ) -> Result<Vec<WireValue>> {
        let damage = rows(property_type(component, "vehicleDamageInfoList")?)?;
        crew.into_iter()
            .filter_map(|id| self.crew_extras.get(&id).map(|extra| extra.index))
            .map(|extra| {
                dict(
                    damage,
                    [
                        ("extraIndex", WireValue::UInt8(extra)),
                        ("damageIndex", WireValue::UInt8(source.crew_index())),
                        ("entityID", WireValue::Int32(source.entity() as i32)),
                        ("equipmentID", WireValue::UInt16(0)),
                        ("damageExtIndex", WireValue::Int8(-1)),
                    ],
                )
            })
            .collect()
    }

    pub(in super::super) fn publish_device_damage(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        tank: &Tank,
        events: [Option<DeviceEvent>; 4],
        source: DamageInfoSource,
        clock: (Instant, f32),
    ) -> Result<()> {
        let component = self
            .dispatch
            .entity_from_id(self.own_vehicle_type)
            .context("Missing OwnVehicle")?;
        let (damage_rows, repair_rows) =
            self.device_hud_rows(component, tank, events, source, clock)?;
        if !damage_rows.is_empty() {
            self.publish_own_properties(
                delivery,
                client,
                component,
                BTreeMap::from([("vehicleDamageInfoList", WireValue::Seq(damage_rows))]),
            )?;
            for (device, event) in [
                BotDevice::LeftTrack,
                BotDevice::RightTrack,
                BotDevice::Engine,
                BotDevice::FuelTank,
            ]
            .into_iter()
            .zip(events)
            {
                if let Some((_, change)) = event.and_then(|event| source.device_change(event)) {
                    delivery.bot_combat(
                        client,
                        BotCombatEvent::DeviceChanged {
                            device,
                            change,
                            attacker: (source.entity() != 0).then_some(source.entity()),
                        },
                    );
                }
            }
        }
        self.publish_own_properties(
            delivery,
            client,
            component,
            BTreeMap::from([("destroyedDevicesIsRepairing", WireValue::Seq(repair_rows))]),
        )
    }

    fn cancelled_repair_rows(
        &self,
        component: &EntityDispatch,
        cancelled: [bool; 4],
    ) -> Result<Vec<WireValue>> {
        let repairs = rows(property_type(component, "destroyedDevicesIsRepairing")?)?;
        self.track_extras
            .into_iter()
            .chain(self.engine_and_fuel_extras())
            .zip(cancelled)
            .filter(|(_, stopped)| *stopped)
            .map(|(extra, _)| repair_row(repairs, extra, 0, 0.0, 0.0))
            .collect()
    }

    fn device_hud_rows(
        &self,
        component: &EntityDispatch,
        tank: &Tank,
        events: [Option<DeviceEvent>; 4],
        source: DamageInfoSource,
        clock: (Instant, f32),
    ) -> Result<(Vec<WireValue>, Vec<WireValue>)> {
        let damage = rows(property_type(component, "vehicleDamageInfoList")?)?;
        let repairs = rows(property_type(component, "destroyedDevicesIsRepairing")?)?;
        let mut damage_rows = Vec::new();
        let mut repair_rows = Vec::new();
        let (now, time) = clock;
        let devices = TRACKS.into_iter().chain(ENGINE_AND_FUEL);
        let extras = self
            .track_extras
            .into_iter()
            .chain(self.engine_and_fuel_extras());
        for ((device, extra), event) in devices.zip(extras).zip(events) {
            if let Some((code, _)) = event.and_then(|event| source.device_change(event)) {
                damage_rows.push(dict(
                    damage,
                    [
                        ("extraIndex", WireValue::UInt8(extra)),
                        ("damageIndex", WireValue::UInt8(code)),
                        ("entityID", id(damage, "entityID", source.entity())?),
                        ("equipmentID", WireValue::UInt16(0)),
                        ("damageExtIndex", WireValue::Int8(-1)),
                    ],
                )?);
            }
            if let Some((started, ends)) = tank.condition.repair(device) {
                let left = ends.saturating_duration_since(now).as_secs_f32();
                let total = ends.saturating_duration_since(started).as_secs_f32();
                let progress = ((1.0 - left / total.max(f32::EPSILON)) * 100.0) as u8;
                repair_rows.push(repair_row(repairs, extra, progress, time + left, left)?);
            }
        }
        Ok((damage_rows, repair_rows))
    }

    pub(in super::super) fn vehicle_properties<const N: usize>(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        entity_id: u32,
        fields: [(&str, WireValue); N],
    ) -> Result<()> {
        let schema = self
            .dispatch
            .entity_from_id(self.vehicle_type)
            .context("Missing Vehicle")?;
        let update = properties_by_id(schema, fields)?;
        delivery.send_arena_element(client, SelectEntity { entity_id })?;
        delivery.send_arena_element(client, ArenaEntityProperties(update))?;
        Ok(())
    }

    pub(in super::super) fn show_tracer(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        shooter: u32,
        shot_id: i32,
        shot: &Shot,
    ) -> Result<()> {
        delivery.send_avatar(
            client,
            AvatarUpdate::Tracer {
                shooter,
                ricochet: shot.ricocheted,
                id: shot_id,
                effects: shot.effects,
                start: shot.origin,
                velocity: shot.direction * shot.ballistics.speed,
                gravity: shot.ballistics.gravity,
                range: shot.max_distance,
            },
        )?;
        Ok(())
    }

    pub(in super::super) fn show_scene_impact(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        shot_id: i32,
        shot: &Shot,
        distance: f32,
        (material, destructibles): (Option<u32>, &[u32]),
    ) -> Result<()> {
        delivery.send_avatar(
            client,
            AvatarUpdate::Impact {
                id: shot_id,
                effects: shot.effects,
                material: self.impact_materials.effect_index(material),
                endpoint: shot.origin + shot.direction * distance,
                direction: shot.direction,
                speed: shot.ballistics.speed,
                destructibles: destructibles.to_vec(),
            },
        )?;
        Ok(())
    }

    #[tracing::instrument(name = "battles.damage_stickers", skip_all, fields(
        ddd.bounded_context.name = "battles", input.participant.id = client.0,
        input.entity_id = entity_id, input.damage_stickers.count = stickers.len()
    ), err)]
    pub(in super::super) fn publish_damage_stickers(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        entity_id: u32,
        stickers: &DamageStickers,
    ) -> Result<()> {
        let vehicle = self
            .dispatch
            .entity_from_id(self.vehicle_type)
            .context("Missing Vehicle")?;
        let ty = property_type(vehicle, "damageStickers")?;
        let mut bytes = Vec::new();
        stickers.value().write(&mut bytes, ty)?;
        delivery.send_arena_property(
            client,
            Some(entity_id),
            self.damage_stickers_element,
            VariableEntityProperty {
                element_id: self.damage_stickers_element,
                bytes,
            },
        )?;
        Ok(())
    }

    pub(super) fn bind_damage_stickers(dispatch: &ScriptDispatch, vehicle_type: u16) -> Result<u8> {
        Self::bind_property(
            dispatch,
            vehicle_type,
            "damageStickers",
            &WireValue::Seq(vec![hit_point(0, 0)]),
            ElementLength::Variable8,
        )
    }

    pub(in super::super) fn show_ammo_bay_detonation(
        &self,
        delivery: &mut impl ArenaDelivery,
        peer: ParticipantId,
        id: u32,
    ) -> Result<()> {
        delivery.arena_vehicle_method(
            peer,
            id,
            "showAmmoBayEffect",
            vec![
                WireValue::UInt8(1),
                WireValue::Float32(1.0),
                WireValue::Float32(0.0),
            ],
        )?;
        Ok(())
    }

    pub(in super::super) fn show_shot_impact(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        target: u32,
        impact: ShotImpact,
    ) -> Result<()> {
        delivery.arena_vehicle_method(client, target, "showDamageFromShot", impact.args())?;
        Ok(())
    }
}

pub(super) fn pack_hull_aim(direction: Vec3, tracks: [f32; 2], rpm: f32) -> u64 {
    use std::f32::consts::{FRAC_PI_2, TAU};
    let pack_angle = |angle: f32, bits: u32| {
        let slots = 1u64 << bits;
        ((angle / TAU + 0.5) * slots as f32).round() as u64 & (slots - 1u64)
    };
    let pitch = ((direction.y / FRAC_PI_2 * 0.5 + 0.5).clamp(0.0, 1.0) * 4095.0).round() as u64;
    let [left, right] =
        tracks.map(|speed| (((speed + 15.0) / 45.0).clamp(0.0, 1.0) * 255.0).round() as u64);
    let rpm = ((rpm / crate::domain::parameters::MAX_RELATIVE_ENGINE_RPM).clamp(0.0, 1.0) * 255.0)
        .round() as u64;
    rpm << 56
        | right << 48
        | left << 40
        | pack_angle(direction.x, 13) << 27
        | pitch << 15
        | pack_angle(direction.z, 15)
}

fn decode_track_motion(packed: u64) -> crate::application::bots::BotTrackMotion {
    let bytes = packed.to_le_bytes();
    crate::application::bots::BotTrackMotion {
        speeds_mps: [bytes[5], bytes[6]].map(|code| f32::from(code) * (45.0 / 255.0) - 15.0),
        relative_rpm: f32::from(bytes[7])
            * (crate::domain::parameters::MAX_RELATIVE_ENGINE_RPM / 255.0),
    }
}

pub(in super::super) fn pack_wheel_speed(speed: f32) -> u8 {
    (speed * 127.5 / 25.0 + 127.0).round().clamp(0.0, 255.0) as u8
}

pub(in super::super) fn pack_wheel_steering(angle: f32) -> u8 {
    (angle * 255.0 / std::f32::consts::PI + 127.5)
        .round()
        .clamp(0.0, 255.0) as u8
}

fn targeting_info(component: &EntityDispatch, tank: &Tank) -> Result<WireValue> {
    let profile = tank.performance.as_ref();
    let gun = profile.map(|p| &p.gun);
    let [yaw, pitch] = tank.gun_angles();
    let [turret_rate, gun_rate] = tank.traverse_rates();
    let values = [
        ("turretYaw", yaw),
        ("gunPitch", pitch),
        ("maxTurretRotationSpeed", turret_rate),
        ("maxGunRotationSpeed", gun_rate),
        ("shotDispMultiplierFactor", tank.dispersion_multiplier()),
        (
            "gunShotDispersionFactorsTurretRotation",
            gun.map_or(0.0, |gun| gun.dispersion_turret_rotation),
        ),
        (
            "chassisShotDispersionFactorsMovement",
            profile.map_or(0.0, |p| p.mobility.dispersion_movement),
        ),
        (
            "chassisShotDispersionFactorsRotation",
            profile.map_or(0.0, |p| p.mobility.dispersion_rotation),
        ),
        (
            "gunShotDispersionFactorsAfterShot",
            gun.map_or(0.0, |gun| gun.dispersion_after_shot),
        ),
        ("aimingTime", tank.aiming_time()),
    ];
    dict(
        property_type(component, "targetingInfo")?,
        values.map(|(key, value)| (key, WireValue::Float32(value))),
    )
}

fn gun_marker_value(ty: &Ty, ray: GunRay, dispersion: f32) -> Result<WireValue> {
    dict(
        ty,
        [
            ("gunPosition", WireValue::Vector3(ray.origin)),
            ("shotVector", WireValue::Vector3(ray.direction * ray.speed)),
            ("dispersion", WireValue::Float32(dispersion)),
        ],
    )
}

fn property_type<'a>(component: &'a EntityDispatch, name: &str) -> Result<&'a Ty> {
    component
        .properties
        .iter()
        .find(|p| &*p.name == name)
        .map(|p| &p.ty)
        .with_context(|| format!("Missing property {name}"))
}

fn repair_row(ty: &Ty, extra: u8, progress: u8, end: f32, left: f32) -> Result<WireValue> {
    dict(
        ty,
        [
            ("extraIndex", WireValue::UInt8(extra)),
            ("progress", WireValue::UInt8(progress)),
            ("endTime", WireValue::Float32(end)),
            ("timeLeft", WireValue::Float32(left)),
            ("repairMode", WireValue::UInt8(0)),
        ],
    )
}

fn rows(ty: &Ty) -> Result<&Ty> {
    match unalias(ty) {
        TyKind::Array(array) => Ok(&array.ty),
        _ => anyhow::bail!("Expected array for {}", ty.name()),
    }
}

fn synced_attributes(component: &EntityDispatch, tank: &Tank) -> Result<WireValue> {
    dict(
        property_type(component, "syncVehicleAttrs")?,
        [
            (
                "circularVisionRadius",
                WireValue::UInt16(tank.view_range() as u16),
            ),
            ("gunPiercing", WireValue::Float32(1.0)),
            ("gunShotsSpeed", WireValue::Float32(1.0)),
        ],
    )
}

fn fixed_aim_value(component: &EntityDispatch, angles: Option<[f32; 2]>) -> Result<WireValue> {
    let ty = property_type(component, "fixAngles")?;
    anyhow::ensure!(
        ty.is_instance(&WireValue::None),
        "OwnVehicle.fixAngles must allow release"
    );
    let Some([yaw, pitch]) = angles else {
        return Ok(WireValue::None);
    };
    dict(
        ty,
        [
            ("turretYaw", WireValue::Float32(yaw)),
            ("gunPitch", WireValue::Float32(pitch)),
        ],
    )
}

fn overturn_value(
    component: &EntityDispatch,
    status: OverturnStatus,
    arena_time: f64,
) -> Result<WireValue> {
    let (level, start, end) = match status {
        OverturnStatus::Safe => (0, arena_time, arena_time),
        OverturnStatus::OnSide { countdown: None } => (1, arena_time, arena_time),
        OverturnStatus::OnSide {
            countdown: Some([start, deadline]),
        } => (1, start.max(arena_time).min(deadline), deadline),
        OverturnStatus::Countdown { start, deadline } => {
            (2, start.max(arena_time).min(deadline), deadline)
        }
        OverturnStatus::Blocked => (3, arena_time, arena_time),
    };
    dict(
        property_type(component, "overturnLevel")?,
        [
            ("level", WireValue::UInt8(level)),
            (
                "times",
                WireValue::Seq(vec![WireValue::Float64(start), WireValue::Float64(end)]),
            ),
        ],
    )
}

fn hud_records(component: &EntityDispatch, mut values: Fields) -> Result<Vec<(u16, Vec<u8>)>> {
    let mut records = Vec::new();
    for (index, property) in component.properties.iter().enumerate() {
        let Some(value) = values.remove(&*property.name) else {
            continue;
        };
        let offset = 2 + u16::try_from(index)?;
        let mut record = Vec::new();
        if property.volatile {
            value.write(&mut record, &property.ty)?;
        } else {
            let mut body = Vec::new();
            value.write(&mut body, &property.ty)?;
            record.push(0);
            record.write_blob_variable(&body)?;
        }
        records.push((offset, record));
    }
    Ok(records)
}

fn send_hud_records(
    delivery: &mut impl ArenaDelivery,
    peer: ParticipantId,
    root: u16,
    records: &[(u16, Vec<u8>)],
) -> Result<()> {
    for (offset, record) in records {
        let node = root
            .checked_add(*offset)
            .context("OwnVehicle node overflow")?;
        let mut data = node.to_be_bytes().to_vec();
        data.extend_from_slice(record);
        delivery.send_arena_element(peer, NrlData(data))?;
        delivery.send_arena_element(peer, ApplyNrlUpdate {})?;
    }
    Ok(())
}

fn own_state(
    component: &EntityDispatch,
    vehicle_id: u32,
    tank: &Tank,
    now: Instant,
    time: f32,
) -> Result<Fields> {
    let mut fields = weapon_state(
        component,
        vehicle_id,
        tank,
        (tank.health > 0).then_some((now, time)),
    )?;
    fields.insert(
        "vehicleHealthInfo",
        own_health(
            component,
            vehicle_id,
            tank.health,
            (tank.health <= 0).then_some(0),
        )?,
    );
    Ok(fields)
}

fn weapon_state(
    component: &EntityDispatch,
    vehicle_id: u32,
    tank: &Tank,
    clock: Option<(Instant, f32)>,
) -> Result<Fields> {
    let ammunition = rows(property_type(component, "vehicleAmmoList")?)?;
    let gun = tank
        .performance
        .as_ref()
        .map(|profile| &profile.gun.loading);
    let has_magazine = gun.is_some_and(|gun| gun.capacity > 1);
    let mut ammo = tank
        .rounds()
        .map(|(shell, count, loaded)| {
            dict(
                ammunition,
                [
                    ("compactDescr", WireValue::Int32(shell)),
                    ("quantity", WireValue::UInt16(count)),
                    (
                        "quantityInClip",
                        WireValue::UInt16(if has_magazine { loaded } else { 0 }),
                    ),
                ],
            )
        })
        .collect::<Result<Vec<_>>>()?;
    for item in &tank.consumables {
        const UNAVAILABLE: u16 = 2;
        const READY: u16 = 3;
        const COOLDOWN: u16 = 6;
        const EXHAUSTED: u16 = 255;
        let (stage, end_time) = match (clock, item.ready_at) {
            _ if item.quantity == 0 => (EXHAUSTED, 0.0),
            (None, _) => (UNAVAILABLE, 0.0),
            (Some((now, time)), Some(deadline)) => (
                COOLDOWN,
                time + deadline.saturating_duration_since(now).as_secs_f32(),
            ),
            (Some(_), None) => (READY, 0.0),
        };
        let previous_stage = if stage == COOLDOWN || stage == EXHAUSTED {
            READY
        } else {
            stage
        };
        ammo.push(dict(
            ammunition,
            [
                ("compactDescr", WireValue::Int32(item.descriptor)),
                ("quantity", WireValue::UInt16(item.quantity)),
                ("quantityInClip", WireValue::UInt16(stage)),
                ("previousStage", WireValue::UInt16(previous_stage)),
                ("endTime", WireValue::Float32(end_time)),
                (
                    "totalTime",
                    WireValue::Int16(if clock.is_some() {
                        i16::try_from(item.definition.cooldown)?
                    } else {
                        0
                    }),
                ),
                ("index", WireValue::UInt8(item.slot)),
            ],
        )?);
    }
    let setting = rows(property_type(component, "vehicleSettings")?)?;
    let settings = [0, 1]
        .into_iter()
        .zip(tank.shell_settings())
        .map(|(code, shell)| {
            dict(
                setting,
                [
                    ("code", WireValue::UInt8(code)),
                    ("value", WireValue::Int32(shell)),
                    ("vehicleID", id(setting, "vehicleID", vehicle_id)?),
                ],
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let (reload_time, clip_time_value) = reload_state(component, tank, clock)?;
    Ok(BTreeMap::from([
        ("vehicleAmmoList", WireValue::Seq(ammo)),
        ("vehicleSettings", WireValue::Seq(settings)),
        ("vehicleGunReloadTime", reload_time),
        ("vehicleClipReloadTime", clip_time_value),
    ]))
}

fn reload_state(
    component: &EntityDispatch,
    tank: &Tank,
    clock: Option<(Instant, f32)>,
) -> Result<(WireValue, WireValue)> {
    let reload_ty = property_type(component, "vehicleGunReloadTime")?;
    let clip_reload_ty = property_type(component, "vehicleClipReloadTime")?;
    let Some((now, time)) = clock else {
        return Ok((dict(reload_ty, [])?, dict(clip_reload_ty, [])?));
    };
    let [gun_reload, clip_reload] = tank.reload_timers();
    let [base_reload_time, clip_time, first_round_time] = tank.base_reload_times();
    let reload_left = gun_reload.map_or(0.0, |timer| timer.remaining(now));
    let base_time = gun_reload.map_or(base_reload_time, |timer| timer.seconds);
    let reload_time = dict(
        reload_ty,
        [
            ("baseTime", WireValue::Float32(base_time)),
            ("timeLeft", WireValue::Float32(reload_left)),
            ("endTime", WireValue::Float32(time + reload_left)),
            ("clipTime", WireValue::Float32(clip_time)),
        ],
    )?;
    let refill_left = clip_reload.map_or(0.0, |timer| timer.remaining(now));
    let clip_time_value = dict(
        clip_reload_ty,
        [
            (
                "baseTime",
                WireValue::Float32(clip_reload.map_or(0.0, |timer| timer.seconds)),
            ),
            ("timeLeft", WireValue::Float32(refill_left)),
            ("endTime", WireValue::Float32(time + refill_left)),
            ("firstTime", WireValue::Float32(first_round_time)),
            ("clipTime", WireValue::Float32(clip_time)),
        ],
    )?;
    Ok((reload_time, clip_time_value))
}

fn drown_level(
    component: &EntityDispatch,
    warning: Option<DrownWarning>,
    time: f64,
) -> Result<WireValue> {
    let (level, times) = match warning {
        None => (0, [time, 0.0]),
        Some(DrownWarning::Caution) => (1, [time, 0.0]),
        Some(DrownWarning::Danger { deadline }) => (2, [time, deadline.as_secs_f64()]),
    };
    dict(
        property_type(component, "drownLevel")?,
        [
            ("level", WireValue::UInt8(level)),
            (
                "times",
                WireValue::Seq(times.into_iter().map(WireValue::Float64).collect()),
            ),
        ],
    )
}

fn own_health(
    component: &EntityDispatch,
    vehicle_id: u32,
    health: i16,
    death_reason: Option<i8>,
) -> Result<WireValue> {
    let health_ty = property_type(component, "vehicleHealthInfo")?;
    dict(
        health_ty,
        [
            ("id", id(health_ty, "id", vehicle_id)?),
            ("health", WireValue::Int16(health)),
            ("deathReasonID", WireValue::Int8(death_reason.unwrap_or(-1))),
            ("deathReasonExtID", WireValue::Int8(-1)),
            (
                "isCrewActive",
                WireValue::UInt8(u8::from(death_reason.is_none())),
            ),
        ],
    )
}

#[cfg(test)]
mod impact_tests {
    use super::*;

    #[test]
    fn bot_hull_motion_has_only_the_resolution_of_native_aux_physics_data() {
        let tracks = [1.761, -2.467];
        let rpm = 0.743;
        let direction = Vec3::new(0.1, 0.2, 0.3);
        let packed = pack_hull_aim(direction, tracks, rpm);
        let bot = wot_screenplay::Actor::named("Bot driver").who_can(packed);
        let motion = bot.asks(|&aim| decode_track_motion(aim));
        let (decoded_tracks, decoded_rpm) = (motion.speeds_mps, motion.relative_rpm);
        assert_ne!(tracks, decoded_tracks);
        assert_ne!(rpm, decoded_rpm);
        assert_eq!(
            packed,
            pack_hull_aim(direction, decoded_tracks, decoded_rpm)
        );
        let motion = decode_track_motion(pack_hull_aim(direction, [-100., 100.], 100.));
        assert_eq!(motion.speeds_mps, [-15., 30.]);
        assert_eq!(
            motion.relative_rpm,
            crate::domain::parameters::MAX_RELATIVE_ENGINE_RPM
        );
    }

    fn penetration(x: u8, damage: i16, effects: ShellEffects) -> ShotImpact {
        ShotImpact::new(
            1,
            damage,
            10,
            ImpactSegment {
                part: 1,
                start: [x, 128, 0],
                end: [x, 128, 255],
            },
            ArmorOutcome::Penetrated,
            effects,
            crate::contract::BattleParameters::default().fallback_gun_ray_speed_mps,
        )
    }

    #[test]
    fn retains_distinct_penetrations_up_to_the_wire_limit() {
        let mut observer =
            wot_screenplay::Actor::named("Damage observer").who_can(DamageStickers::default());
        let mut effects = ShellEffects::default();
        let impact = penetration(128, 1, effects);
        assert!(!observer.attempts_to(|marks| marks.add(impact)));
        effects.pierced_sticker = Some(0);
        assert!(!observer.attempts_to(|marks| marks.add(penetration(128, 0, effects))));

        for index in 0..=MAX_DAMAGE_STICKERS {
            let impact = penetration(128 + index as u8, 1, effects);
            assert!(observer.attempts_to(|marks| marks.add(impact)));
            assert!(!observer.attempts_to(|marks| marks.add(impact)));
        }
        assert_eq!(observer.asks(|marks| marks.len()), MAX_DAMAGE_STICKERS);
        let first = penetration(128, 1, effects);
        assert!(observer.attempts_to(|marks| marks.add(first)));
        assert_eq!(observer.asks(|marks| marks.len()), MAX_DAMAGE_STICKERS);
    }
}
