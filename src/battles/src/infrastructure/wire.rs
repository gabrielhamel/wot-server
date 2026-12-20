//! Arena payloads encoded against the current resource bundle.

use super::*;
use glam::{Vec2, Vec3, Vec4};
use std::{io, sync::atomic::AtomicU32};
use wot_platform::client_formats::WgWriteExt;
use wot_platform::mercury::{
    app::{
        base::PreparedBasePlayer,
        client::element::{SelectEntity, arena::*},
        dispatch::{EntityDispatch, ScriptDispatch},
        entity::ScriptType,
    },
    net::{codec::Codec, element::EncodedElement},
    script::{PythonValue, StringValue, Ty, TyKind, Value as WireValue},
};

mod controls;
mod fire;
mod roster;
mod round;
mod spectator;
pub(super) use spectator::place_avatar;
mod spotting;

pub(super) use round::{round_outcome_fields, send_round_period};

pub(super) use controls::ParkedHud;
pub(super) use controls::{
    DamageInfoSource, DamageStickers, ShotImpact, pack_wheel_speed, pack_wheel_steering,
};

pub(super) struct ArenaWire {
    pub(super) dispatch: Arc<ScriptDispatch>,
    pub(super) area_type: u16,
    avatar_type: u16,
    vehicle_type: u16,
    pub(super) starting_dog_tag: [i32; 2],
    info_type: u16,
    roster_component: u16,
    roster_nrl_type: u16,
    roster_generation: AtomicU32,
    own_vehicle_type: u16,
    own_vehicle_nrl_type: u16,
    gun_marker_type: u16,
    gun_marker_nrl_type: u16,
    gun_angles_element: u8,
    siege_state_element: u8,
    engine_mode_element: u8,
    wheels_scroll_element: u8,
    wheels_steering_element: u8,
    hull_aim_element: u8,
    engine_gear_element: u8,
    gun_lock_element: u8,
    pub(super) overturn_extras: super::hazards::OverturnExtras,
    damage_stickers_element: u8,
    impact_materials: ImpactMaterials,
    pub(super) track_extras: [u8; 2],
    pub(super) consumables: HashMap<u16, crate::domain::consumables::ConsumableDefinition>,
    pub(super) crew_extras: HashMap<u32, super::consumables::CrewExtra>,
    fire: fire::FireWire,
    pub(super) observer_camera: observer_camera::CameraWire,
}

pub(super) struct ArenaEntry {
    pub(super) base_properties: WireValue,
    avatar_entity_id: u32,
    cell: CreateCellPlayer,
    own_vehicle: ArenaEntityProperties,
    own_component: NrlCreateNode,
    gun_marker: NrlCreateNode,
    info: CreateArenaEntity,
    roster: NrlCreateNode,
}

impl ArenaWire {
    pub(super) fn bind(dispatch: Arc<ScriptDispatch>, resources: &ResourceBundle) -> Result<Self> {
        let type_id = |name: &str| {
            dispatch
                .entity_from_name(name)
                .map(|(id, _)| id)
                .with_context(|| format!("missing arena entity or component {name}"))
        };
        let roster_component = type_id("AvatarVehiclesInfo")?;
        let own_vehicle_type = type_id("OwnVehicle")?;
        let vehicle_type = type_id("Vehicle")?;
        let avatar_type = type_id("Avatar")?;
        let gun_marker_type = type_id("GunMarkerComponent")?;
        let schema = Self {
            dispatch: dispatch.clone(),
            overturn_extras: super::hazards::read_overturn_extras(resources)?,
            gun_lock_element: Self::bind_fixed_property(
                &dispatch,
                avatar_type,
                "isGunLocked",
                &WireValue::UInt8(0),
                1,
            )?,
            impact_materials: ImpactMaterials::load(resources)?,
            track_extras: controls::track_extras(resources)?,
            consumables: super::consumables::load(resources)?,
            crew_extras: super::consumables::crew_extras(resources)?,

            fire: fire::FireWire::bind(&dispatch, resources)?,
            observer_camera: observer_camera::CameraWire::bind(&dispatch, avatar_type)?,
            avatar_type,
            vehicle_type,
            starting_dog_tag: resources.starting_dog_tag()?,
            info_type: type_id("AvatarInfo")?,
            area_type: type_id("AreaDestructibles")?,
            roster_component,
            roster_generation: AtomicU32::new(1),
            own_vehicle_type,
            gun_marker_type,
            gun_marker_nrl_type: dispatch
                .component_nrl_id(gun_marker_type)
                .context("GunMarkerComponent has no client replication type")?,
            siege_state_element: Self::bind_fixed_property(
                &dispatch,
                vehicle_type,
                "siegeState",
                &WireValue::UInt8(0),
                1,
            )?,
            gun_angles_element: Self::bind_fixed_property(
                &dispatch,
                vehicle_type,
                "gunAnglesPacked",
                &WireValue::UInt16(0),
                2,
            )?,
            engine_mode_element: Self::bind_fixed_property(
                &dispatch,
                vehicle_type,
                "engineMode",
                &WireValue::Seq(vec![WireValue::UInt8(1), WireValue::UInt8(0)]),
                2,
            )?,
            wheels_scroll_element: Self::bind_wheel_property(
                &dispatch,
                vehicle_type,
                "wheelsScroll",
            )?,
            wheels_steering_element: Self::bind_wheel_property(
                &dispatch,
                vehicle_type,
                "steeringAngles",
            )?,
            damage_stickers_element: Self::bind_damage_stickers(&dispatch, vehicle_type)?,
            hull_aim_element: Self::bind_fixed_property(
                &dispatch,
                avatar_type,
                "ownVehicleAuxPhysicsData",
                &WireValue::UInt64(0),
                8,
            )?,
            engine_gear_element: Self::bind_fixed_property(
                &dispatch,
                avatar_type,
                "ownVehicleGear",
                &WireValue::UInt8(0),
                1,
            )?,
            own_vehicle_nrl_type: dispatch
                .component_nrl_id(own_vehicle_type)
                .context("OwnVehicle has no client replication type")?,
            roster_nrl_type: dispatch
                .component_nrl_id(roster_component)
                .context("AvatarVehiclesInfo has no client replication type")?,
        };
        let sample = Entrant::sample();
        schema.vehicle(&sample)?;
        schema.validate_controls()?;
        schema.sixth_sense_message(controls::OWN_ENTITY_NODE)?;
        schema.sixth_sense_message(controls::OBSERVED_ENTITY_NODE)?;
        schema.validate_scenery()?;
        schema.entry(1, 1, BattleMode::Training, &sample, &[&sample])?;
        Ok(schema)
    }

    pub(super) fn entry(
        &self,
        space_id: u32,
        arena_type: i32,
        mode: BattleMode,
        player: &Entrant,
        players: &[&Entrant],
    ) -> Result<ArenaEntry> {
        let dispatch = &self.dispatch;
        let avatar = dispatch
            .entity_from_id(self.avatar_type)
            .context("Missing Avatar")?;
        let (bonus_type, gui_type) = match mode {
            BattleMode::Random { .. } => (1, 1),
            BattleMode::Training => (2, 2),
        };
        let mut add = std::collections::BTreeSet::new();
        let mut remove = std::collections::BTreeSet::new();
        for (cap, enabled) in [
            ("COMMON_CHAT", player.parameters.global_chat_enabled),
            ("LIFT_OVER", player.parameters.auto_flip_enabled),
            ("NO_ALLY_DAMAGE", !player.parameters.friendly_fire),
            (
                "CUSTOM_ALLY_DAMAGE_EFFECT",
                !player.parameters.friendly_fire,
            ),
        ] {
            if enabled { &mut add } else { &mut remove }.insert(cap.into());
        }
        let add = wot_platform::client_formats::pickle::Value::Set(add);
        let caps = if remove.is_empty() {
            wot_platform::pickle!({"add": add})
        } else {
            let remove = wot_platform::client_formats::pickle::Value::Set(remove);
            wot_platform::pickle!({"add": add, "remove": remove})
        };
        let overrides = wot_platform::pickle!({(i32::from(bonus_type)): caps});
        let extra = match mode {
            BattleMode::Random { battle_level } => wot_platform::pickle!({
                "bonusCapsOverrides": overrides, "battleLevel": (i32::from(battle_level)), "queueType": 1
            }),
            BattleMode::Training => {
                wot_platform::pickle!({"bonusCapsOverrides": overrides, "battleLevel": 1})
            }
        };
        let base_properties = dict(
            &avatar.data_ty,
            [
                ("name", string(&player.name)),
                ("sessionID", string(&player.avatar_session_id())),
                (
                    "battleChatRestriction",
                    dict(
                        field(&avatar.data_ty, "battleChatRestriction")?,
                        [
                            ("isBattleChatDisabled", WireValue::UInt8(0)),
                            ("restrictionReasonID", WireValue::Int8(-1)),
                        ],
                    )?,
                ),
                ("arenaUniqueID", WireValue::UInt64(u64::from(space_id))),
                ("arenaTypeID", WireValue::Int32(arena_type)),
                ("arenaBonusType", WireValue::UInt8(bonus_type)),
                ("arenaGuiType", WireValue::UInt8(gui_type)),
                ("arenaExtraData", python(extra)),
                (
                    "playLimits",
                    dict(
                        field(&avatar.data_ty, "playLimits")?,
                        [
                            ("curfew", WireValue::Int32(-1)),
                            ("weeklyPlayLimit", WireValue::Int32(-1)),
                            ("dailyPlayLimit", WireValue::Int32(-1)),
                            ("sessionLimit", WireValue::Int32(-1)),
                        ],
                    )?,
                ),
            ],
        )?;
        let mut properties = Vec::new();
        dict(
            &avatar.cell_data_ty,
            [
                ("team", WireValue::UInt8(player.team)),
                (
                    "customizationDisplayType",
                    WireValue::UInt8(player.customization_display_type),
                ),
                (
                    "ownVehicleAuxPhysicsData",
                    WireValue::UInt64(controls::pack_hull_aim(
                        player.direction,
                        [0.0; 2],
                        player.parameters.engine_idle_rpm_ratio,
                    )),
                ),
                ("ownVehicleGear", WireValue::UInt8(0)),
                (
                    "playerVehicleID",
                    id(&avatar.cell_data_ty, "playerVehicleID", player.vehicle_id)?,
                ),
            ],
        )?
        .write(&mut properties, &avatar.cell_data_ty)?;
        properties.push(avatar.static_components_count);
        default_value(&avatar.cell_components_data_ty)
            .write(&mut properties, &avatar.cell_components_data_ty)?;
        let cell = CreateCellPlayer {
            space_id,
            vehicle_id: player.vehicle_id,
            position: player.position,
            direction: player.direction,
            properties,
        };
        let vehicle = dispatch
            .entity_from_id(self.vehicle_type)
            .context("Missing Vehicle")?;
        let own = properties_by_id(vehicle, [("isMyVehicle", WireValue::UInt8(1))])?;
        let info_schema = dispatch
            .entity_from_id(self.info_type)
            .context("Missing AvatarInfo")?;
        let avatar_id = info_schema
            .properties
            .iter()
            .find(|property| &*property.name == "avatarID")
            .context("AvatarInfo has no avatarID")?;
        let avatar_id = entity_id(&avatar_id.ty, player.avatar_id)?;
        let info = CreateArenaEntity {
            entity_id: player.info_id,
            type_id: self.info_type,
            position: Vec3::ZERO,
            direction: Vec3::ZERO,
            properties: properties_by_id(info_schema, [("avatarID", avatar_id)])?,
        };
        Ok(ArenaEntry {
            base_properties,
            avatar_entity_id: player.avatar_id,
            cell,
            own_vehicle: ArenaEntityProperties(own),
            own_component: self.own_component(player)?,
            gun_marker: self.gun_marker_component(dispatch)?,
            info,
            roster: self.roster(dispatch, player.info_id, players)?,
        })
    }

    pub(super) fn vehicle(&self, player: &Entrant) -> Result<CreateArenaEntity> {
        let vehicle = self
            .dispatch
            .entity_from_id(self.vehicle_type)
            .context("Missing Vehicle")?;
        let property_type = |name| {
            vehicle
                .properties
                .iter()
                .find(|property| &*property.name == name)
                .map(|property| &property.ty)
                .with_context(|| format!("Vehicle has no {name}"))
        };
        let public_info = property_type("publicInfo")?;
        let public = dict(
            public_info,
            [
                ("name", string(&player.name)),
                (
                    "compDescr",
                    bytes(field(public_info, "compDescr")?, &player.vehicle.descriptor),
                ),
                (
                    "outfit",
                    bytes(
                        field(public_info, "outfit")?,
                        player.vehicle.outfits.for_season(player.season),
                    ),
                ),
                ("team", WireValue::UInt8(player.team)),
                (
                    "maxHealth",
                    WireValue::UInt16(u16::try_from(player.vehicle.health)?),
                ),
                (
                    "crewGroups",
                    WireValue::Seq(vec![WireValue::UInt16(0); player.vehicle.crew_size]),
                ),
            ],
        )?;
        Ok(CreateArenaEntity {
            entity_id: player.vehicle_id,
            type_id: self.vehicle_type,
            position: player.position,
            direction: player.direction,
            properties: properties_by_id(
                vehicle,
                [
                    ("publicInfo", public),
                    ("dogTag", self.battle_dog_tag(property_type("dogTag")?)?),
                    ("health", WireValue::Int16(player.initial_health())),
                    (
                        "avatarID",
                        entity_id(property_type("avatarID")?, player.avatar_id)?,
                    ),
                    (
                        "isCrewActive",
                        WireValue::UInt8(u8::from(player.initial_health() > 0)),
                    ),
                    (
                        "gunAnglesPacked",
                        WireValue::UInt16(player.initial_gun_angles()),
                    ),
                ],
            )?,
        })
    }

    fn battle_dog_tag(&self, ty: &Ty) -> Result<WireValue> {
        let tag = field(ty, "dogTag")?;
        let TyKind::Array(components) = unalias(field(tag, "components")?) else {
            anyhow::bail!("Expected an array of dog tag components");
        };
        let components = self
            .starting_dog_tag
            .iter()
            .map(|&id| {
                dict(
                    &components.ty,
                    [
                        ("id", WireValue::Int32(id)),
                        ("progress", WireValue::Float32(0.0)),
                        ("grade", WireValue::Int8(0)),
                    ],
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let starting = dict(tag, [("components", WireValue::Seq(components))])?;
        dict(
            ty,
            [("dogTag", starting.clone()), ("defaultDogTag", starting)],
        )
    }

    fn roster(
        &self,
        dispatch: &ScriptDispatch,
        info_id: u32,
        players: &[&Entrant],
    ) -> Result<NrlCreateNode> {
        let component = dispatch
            .entity_from_id(self.roster_component)
            .context("Missing roster component")?;
        let property = component
            .properties
            .iter()
            .find(|property| &*property.name == "vehiclesInfo")
            .context("Missing vehiclesInfo property")?;
        let TyKind::Array(rows) = unalias(&property.ty) else {
            anyhow::bail!("vehiclesInfo is not an array");
        };
        let roster = players
            .iter()
            .map(|player| {
                dict(
                    &rows.ty,
                    [
                        ("vehicleID", id(&rows.ty, "vehicleID", player.vehicle_id)?),
                        (
                            "isAlive",
                            WireValue::UInt8(u8::from(player.initial_health() > 0)),
                        ),
                        ("isAvatarReady", WireValue::UInt8(0)),
                        (
                            "compDescr",
                            bytes(field(&rows.ty, "compDescr")?, &player.vehicle.descriptor),
                        ),
                        ("name", string(&player.name)),
                        ("fakeName", string(&player.name)),
                        ("team", WireValue::Int8(i8::try_from(player.team)?)),
                        (
                            "prebattleID",
                            id(
                                &rows.ty,
                                "prebattleID",
                                player.tactical_unit.map_or(0, |unit| {
                                    u32::from(u16::from_be_bytes([player.team, unit.get()]))
                                }),
                            )?,
                        ),
                        (
                            "accountDBID",
                            WireValue::UInt64(u64::try_from(player.account_id)?),
                        ),
                        ("avatarSessionID", string(&player.avatar_session_id())),
                        ("maxHealth", WireValue::Int16(player.vehicle.health)),
                        ("badges", python(wot_platform::pickle!(([], [])))),
                        ("ranked", WireValue::Seq(vec![WireValue::UInt16(0); 2])),
                        (
                            "position",
                            WireValue::Seq(vec![WireValue::Int16(i16::MIN); 2]),
                        ),
                        (
                            "isPrebattleCreator",
                            WireValue::UInt8(u8::from(player.is_host)),
                        ),
                    ],
                )
            })
            .collect::<Result<Vec<_>>>()?;
        component_tree(
            component,
            self.roster_nrl_type,
            info_id,
            roster::ROSTER_ENTITY_NODE,
            BTreeMap::from([("vehiclesInfo", WireValue::Seq(roster))]),
        )
    }
}

fn component_tree(
    component: &EntityDispatch,
    nrl_type: u16,
    entity_id: u32,
    entity_node: u16,
    values: BTreeMap<&str, WireValue>,
) -> Result<NrlCreateNode> {
    let component_node = entity_node
        .checked_add(1)
        .context("Invalid component node")?;
    let mut data = Vec::new();
    write_entity_node(&mut data, entity_id, entity_node)?;
    data.push(0); // another create-node instruction
    write_component_node(
        &mut data,
        component,
        nrl_type,
        entity_node,
        component_node,
        values,
    )?;
    Ok(NrlCreateNode(data))
}

fn write_entity_node(data: &mut Vec<u8>, entity_id: u32, node: u16) -> Result<()> {
    data.extend(node.to_be_bytes());
    data.extend(1u16.to_be_bytes());
    data.push(1); // entity node
    data.write_u32(entity_id)?;
    Ok(())
}

fn write_component_node(
    data: &mut Vec<u8>,
    component: &EntityDispatch,
    nrl_type: u16,
    entity_node: u16,
    component_node: u16,
    values: BTreeMap<&str, WireValue>,
) -> Result<()> {
    let child_count = component.properties.len() + component.client_methods.len() + 1;
    anyhow::ensure!(
        child_count < usize::from(u16::MAX - component_node),
        "Too many component nodes"
    );
    data.extend(component_node.to_be_bytes());
    data.extend(entity_node.to_be_bytes());
    data.push(2); // dynamic component node
    data.write_u16(nrl_type)?;
    data.write_u8(0)?; // unnamed instance
    let mut mask = vec![0u8; child_count.div_ceil(8)];
    for index in 0..child_count {
        data.push(1);
        if component
            .properties
            .get(index)
            .is_none_or(|p| values.contains_key(&*p.name))
            && let Some(byte) = mask.get_mut(index / 8)
        {
            *byte |= 1 << (index % 8);
        }
    }
    data.push(0x82);
    data.extend(mask);
    for property in &component.properties {
        if let Some(value) = values.get(&*property.name) {
            anyhow::ensure!(
                property.ty.is_instance(value),
                "Invalid component property {}",
                property.name
            );
            value.write(data, &property.ty)?;
        }
    }
    for index in 0..component.client_methods.len() {
        data.write_packed_u24(u32::try_from(index)?)?;
    }
    Ok(())
}

pub(super) struct EntryBootstrap {
    pub(super) avatar: PreparedBasePlayer<avatar::Avatar>,
    pub(super) space: Vec<EncodedElement>,
    pub(super) own_vehicle: EncodedElement,
    pub(super) components: Vec<EncodedElement>,
}

impl ArenaEntry {
    #[cfg(test)]
    pub(super) fn empty_for_test(avatar_entity_id: u32, vehicle: &CreateArenaEntity) -> Self {
        Self {
            base_properties: WireValue::None,
            avatar_entity_id,
            cell: CreateCellPlayer {
                space_id: 1,
                vehicle_id: vehicle.entity_id,
                position: vehicle.position,
                direction: vehicle.direction,
                properties: Vec::new(),
            },
            info: CreateArenaEntity {
                entity_id: avatar_entity_id + 2,
                ..vehicle.clone()
            },
            own_vehicle: ArenaEntityProperties(Vec::new()),
            own_component: NrlCreateNode(Vec::new()),
            roster: NrlCreateNode(Vec::new()),
            gun_marker: NrlCreateNode(Vec::new()),
        }
    }

    pub(super) fn encode(
        &self,
        dispatch: &ScriptDispatch,
        geometry: String,
        address: std::net::SocketAddrV4,
    ) -> Result<EntryBootstrap> {
        let avatar = PreparedBasePlayer::encode(
            dispatch,
            self.avatar_entity_id,
            self.base_properties.clone(),
        )?;
        let mut space = vec![EncodedElement::encode(self.cell.clone(), &())?];
        // Space metadata records observed alongside the geometry mapping.
        for record in [
            &[0, 0, 0, 0, 0, 1, 0, 0, 0][..],
            &[2, 0, 0, 0, 0, 0],
            &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        ] {
            let mut data = self.cell.space_id.to_le_bytes().to_vec();
            data.extend(record);
            space.push(EncodedElement::encode(SpaceProperty(data), &())?);
        }
        space.push(EncodedElement::encode(
            GeometryMapping {
                space_id: self.cell.space_id,
                entry_id: address.into(),
                path: geometry,
            },
            &(),
        )?);
        let components = vec![
            EncodedElement::encode(
                EnterArenaEntity {
                    entity_id: self.info.entity_id,
                    alias: u8::MAX,
                },
                &(),
            )?,
            EncodedElement::encode(self.info.clone(), &())?,
            EncodedElement::encode(self.roster.clone(), &())?,
            EncodedElement::encode(self.own_component.clone(), &())?,
            EncodedElement::encode(self.gun_marker.clone(), &())?,
            // CreateCellPlayer assumes local Avatar control and filters out server poses.
            EncodedElement::encode(
                ControlEntity {
                    entity_id: self.avatar_entity_id,
                    is_locally_controlled: false,
                },
                &(),
            )?,
        ];
        Ok(EntryBootstrap {
            avatar,
            space,
            own_vehicle: EncodedElement::encode(self.own_vehicle.clone(), &())?,
            components,
        })
    }
}

pub(super) fn publish_entity(
    delivery: &mut impl ArenaDelivery,
    client: ParticipantId,
    entity: CreateArenaEntity,
) -> io::Result<()> {
    delivery.send_arena_element(
        client,
        EnterArenaEntity {
            entity_id: entity.entity_id,
            alias: u8::MAX,
        },
    )?;
    delivery.send_arena_element(client, entity)
}

pub(super) fn properties_by_id<'a>(
    dispatch: &EntityDispatch,
    fields: impl IntoIterator<Item = (&'a str, WireValue), IntoIter: ExactSizeIterator>,
) -> Result<Vec<u8>> {
    let fields = fields.into_iter();
    let mut data = vec![u8::try_from(fields.len())?];
    for (name, value) in fields {
        let (index, property) = dispatch
            .properties
            .iter()
            .enumerate()
            .find(|(_, property)| &*property.name == name)
            .with_context(|| format!("Missing arena property {name}"))?;
        anyhow::ensure!(
            property.ty.is_instance(&value),
            "Invalid type for arena property {name}"
        );
        data.push(u8::try_from(index)?);
        value
            .write(&mut data, &property.ty)
            .with_context(|| format!("Encode {name}"))?;
    }
    Ok(data)
}

fn dict<const N: usize>(ty: &Ty, overrides: [(&str, WireValue); N]) -> Result<WireValue> {
    let TyKind::Dict(schema) = unalias(ty) else {
        anyhow::bail!("{} must be a fixed dictionary", ty.name());
    };
    let mut fields = schema
        .properties
        .iter()
        .map(|property| {
            (
                property.name.clone(),
                property
                    .default
                    .clone()
                    .unwrap_or_else(|| default_value(&property.ty)),
            )
        })
        .collect::<BTreeMap<_, _>>();
    for (name, value) in overrides {
        let property = field(ty, name)?;
        anyhow::ensure!(
            property.is_instance(&value),
            "Invalid type for arena field {name}"
        );
        fields.insert(name.into(), value);
    }
    Ok(WireValue::Dict(fields))
}

fn field<'a>(ty: &'a Ty, name: &str) -> Result<&'a Ty> {
    let TyKind::Dict(schema) = unalias(ty) else {
        anyhow::bail!("{} must be a fixed dictionary", ty.name());
    };
    schema
        .properties
        .iter()
        .find(|p| &*p.name == name)
        .map(|p| &p.ty)
        .with_context(|| format!("Missing arena field {name}"))
}

fn id(ty: &Ty, name: &str, value: u32) -> Result<WireValue> {
    entity_id(field(ty, name)?, value)
}

fn entity_id(ty: &Ty, value: u32) -> Result<WireValue> {
    anyhow::ensure!(EntityId::check(ty), "Unsupported arena entity ID type");
    Ok(EntityId(value).into_value(ty))
}

fn bytes(ty: &Ty, value: &[u8]) -> WireValue {
    wot_platform::mercury::app::entity::Bytes(value.to_vec()).into_value(ty)
}

fn string(value: &str) -> WireValue {
    WireValue::String(StringValue::String(value.to_owned()))
}

fn python(value: Value) -> WireValue {
    WireValue::Python(PythonValue::Decoded(value))
}

fn unalias(ty: &Ty) -> &TyKind {
    match ty.kind() {
        TyKind::Alias(inner) => unalias(inner),
        kind => kind,
    }
}

fn default_value(ty: &Ty) -> WireValue {
    match unalias(ty) {
        TyKind::Int8 => WireValue::Int8(0),
        TyKind::Int16 => WireValue::Int16(0),
        TyKind::Int32 => WireValue::Int32(0),
        TyKind::Int64 => WireValue::Int64(0),
        TyKind::UInt8 => WireValue::UInt8(0),
        TyKind::UInt16 => WireValue::UInt16(0),
        TyKind::UInt32 => WireValue::UInt32(0),
        TyKind::UInt64 => WireValue::UInt64(0),
        TyKind::Float32 => WireValue::Float32(0.0),
        TyKind::Float64 => WireValue::Float64(0.0),
        TyKind::Vector2 => WireValue::Vector2(Vec2::ZERO),
        TyKind::Vector3 => WireValue::Vector3(Vec3::ZERO),
        TyKind::Vector4 => WireValue::Vector4(Vec4::ZERO),
        TyKind::String => string(""),
        TyKind::Python => python(wot_platform::pickle!({})),
        TyKind::Mailbox => WireValue::Mailbox,
        TyKind::Dict(schema) if schema.allow_none => WireValue::None,
        TyKind::Dict(schema) => WireValue::Dict(
            schema
                .properties
                .iter()
                .map(|property| {
                    (
                        property.name.clone(),
                        property
                            .default
                            .clone()
                            .unwrap_or_else(|| default_value(&property.ty)),
                    )
                })
                .collect(),
        ),
        TyKind::Array(sequence) | TyKind::Tuple(sequence) => WireValue::Seq(
            (0..sequence.size.unwrap_or_default())
                .map(|_| default_value(&sequence.ty))
                .collect(),
        ),
        TyKind::Alias(_) => unreachable!("alias resolved"),
    }
}

#[derive(Default)]
struct ImpactMaterials {
    ground: u8,
    by_kind: HashMap<u32, u8>,
}

impl ImpactMaterials {
    fn load(resources: &ResourceBundle) -> Result<Self> {
        let Some(materials) = resources.material_kinds()? else {
            return Ok(Self::default());
        };
        let mut names = Vec::new();
        let mut by_kind = HashMap::new();
        for (_, value) in materials.iter_children_all() {
            let Some(material) = value.as_element() else {
                continue;
            };
            let Some(name) = material
                .get_child_string("effect_material")
                .map(str::trim)
                .filter(|name| !name.is_empty())
            else {
                continue;
            };
            let index = if let Some(index) = names.iter().position(|&existing| existing == name) {
                index
            } else {
                names.push(name);
                names.len() - 1
            };
            let kind = material
                .get_child_integer("id")
                .context("Missing collision material ID")?;
            by_kind.insert(u32::try_from(kind)?, u8::try_from(index)?);
        }
        let ground = names
            .iter()
            .position(|&name| name == "ground")
            .context("Missing ground impact material")?;
        Ok(Self {
            ground: u8::try_from(ground)?,
            by_kind,
        })
    }

    fn effect_index(&self, kind: Option<u32>) -> u8 {
        kind.and_then(|kind| self.by_kind.get(&kind).copied())
            .unwrap_or(self.ground)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_platform::mercury::script;

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn chat_tactical_units_have_team_scoped_native_roster_ids() {
        let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(std::path::Path::new(&path)).unwrap();
        let dispatch = Arc::new(ScriptDispatch::new(script::load(&resources).unwrap()));
        let client = wot_screenplay::Actor::named("Arena client")
            .who_can(ArenaWire::bind(dispatch.clone(), &resources).unwrap());
        let entrants = [(1, 0), (1, 1), (1, 1), (2, 1), (1, 2)].map(|(team, unit)| {
            let mut entrant = Entrant::sample();
            entrant.team = team;
            entrant.tactical_unit = std::num::NonZeroU8::new(unit);
            entrant
        });
        let peers = entrants.iter().collect::<Vec<_>>();
        let node = client
            .asks(|wire| wire.roster(&dispatch, 3, &peers))
            .unwrap();
        let schema = dispatch
            .entity_from_id(client.asks(|wire| wire.roster_component))
            .unwrap();
        let children = schema.properties.len() + schema.client_methods.len() + 1;
        // Two create-node headers, child presence bytes, marker and initial-property mask.
        let mut properties = &node.0[19 + children + children.div_ceil(8)..];
        let property = schema
            .properties
            .iter()
            .find(|p| p.name.as_ref() == "vehiclesInfo")
            .unwrap();
        let WireValue::Seq(rows) = WireValue::read(&mut properties, &property.ty).unwrap() else {
            panic!("expected roster rows")
        };
        let ids = rows
            .iter()
            .map(|row| {
                let WireValue::Dict(row) = row else {
                    panic!("expected roster row")
                };
                row["prebattleID"].as_i64().unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(ids[0], 0);
        assert!(ids[1] > 0);
        assert_eq!(ids[1], ids[2]);
        assert_ne!(ids[1], ids[3]);
        assert_ne!(ids[1], ids[4]);
    }

    #[test]
    #[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
    fn vehicle_creation_carries_locked_outfit_in_public_info() {
        let path = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let resources = ResourceBundle::open(std::path::Path::new(&path)).unwrap();
        let dispatch = Arc::new(ScriptDispatch::new(script::load(&resources).unwrap()));
        let client = wot_screenplay::Actor::named("Arena client")
            .who_can(ArenaWire::bind(dispatch.clone(), &resources).unwrap());
        let mut player = Entrant::sample();
        // CustomizationOutfit with the First Warrior style marker.
        player.vehicle.outfits.summer = vec![4, 16, 0xda, 7];
        let vehicle = client.asks(|wire| wire.vehicle(&player)).unwrap();
        let schema = dispatch.entity_from_id(vehicle.type_id).unwrap();
        let mut properties = &vehicle.properties[1..];
        let property_id = u8::read(&mut properties, &()).unwrap();
        let property = &schema.properties[usize::from(property_id)];
        assert_eq!(&*property.name, "publicInfo");
        let WireValue::Dict(info) = WireValue::read(&mut properties, &property.ty).unwrap() else {
            panic!("Expected vehicle public information");
        };
        assert_eq!(
            info["outfit"],
            WireValue::String(StringValue::Raw(player.vehicle.outfits.summer))
        );
    }
}
