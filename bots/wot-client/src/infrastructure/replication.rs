use crate::{
    NativeBundle, NativeElement,
    domain::*,
    loadout::{Models, loadout},
};
use anyhow::{Context, Result, bail, ensure};
use glam::Vec3;
use std::{
    collections::{BTreeMap, HashSet},
    io::Read,
};
use wot_mercury::{
    client_formats::pickle,
    mercury::{
        app::{
            client::element::{self as client, arena::*},
            dispatch::{EntityDispatch, MethodCall, ScriptDispatch},
            entity::{Bytes, ScriptType},
        },
        net::{
            bundle::{Bundle, ElementReader, NextElementReader},
            codec::Codec,
            element::SimpleElement,
        },
        script::{Ty, TyKind, Value},
    },
};

mod components;
mod entities;
mod nodes;

const MAX_ROSTER: usize = 256;
const MAX_FRAGMENTS: usize = 65_536;

struct Vehicle {
    status: VehicleContact,
    pose: Pose,
    pitch: [f32; 2],
}

impl Vehicle {
    fn new(id: u32) -> Self {
        Self {
            status: VehicleContact {
                vehicle: id,
                ..Default::default()
            },
            pose: Pose {
                vehicle: id,
                ..Default::default()
            },
            pitch: [0.; 2],
        }
    }

    fn set_position(&mut self, position: Vec3, direction: Vec3) {
        self.pose.position = Some(position);
        [self.pose.roll, self.pose.pitch, self.pose.yaw] = direction.to_array();
    }

    fn set_angles(&mut self, packed: u16) {
        let [min, max] = self.pitch;
        self.pose.gun_yaw =
            std::f32::consts::TAU * f32::from(packed >> 6) / 1024.0 - std::f32::consts::PI;
        self.pose.gun_pitch = min + f32::from(packed & 63) / 63.0 * (max - min);
    }
}

pub(crate) struct World<'a> {
    dispatch: &'a ScriptDispatch,
    models: Option<&'a Models>,
    pub avatar: u32,
    pub seat: Seat,
    pub tick: u32,
    map: i32,
    selected: Option<u32>,
    vehicle_type: u16,
    area_type: u16,
    vehicles: BTreeMap<u32, Vehicle>,
    areas: BTreeMap<u32, u16>,
    scenery: HashSet<DestroyedFragment>,
    new_fragments: Vec<DestroyedFragment>,
    loadout: Option<Loadout>,
    roster: Vec<RosterEntry>,
    minimap: BTreeMap<u32, MinimapContact>,
    driver: OwnVehicle,
    single_shot: bool,
    fixed: Option<Angles>,
    phase: RoundPhase,
    clock: Option<PeriodClock>,
    result: Option<RoundResult>,
    nrl: nodes::Replica,
    own_node: Option<u16>,
    roster_node: Option<u16>,
    previous: Option<State>,
    dirty: bool,
    ended: bool,
    native: Option<Vec<NativeElement>>,
}

impl<'a> World<'a> {
    pub fn new(dispatch: &'a ScriptDispatch, models: Option<&'a Models>) -> Result<Self> {
        Ok(Self {
            dispatch,
            models,
            avatar: 0,
            seat: Seat::default(),
            tick: 0,
            map: 0,
            selected: None,
            vehicle_type: dispatch
                .entity_from_name("Vehicle")
                .context("Missing Vehicle")?
                .0,
            area_type: dispatch
                .entity_from_name("AreaDestructibles")
                .context("Missing AreaDestructibles")?
                .0,
            vehicles: BTreeMap::new(),
            areas: BTreeMap::new(),
            scenery: HashSet::new(),
            new_fragments: vec![],
            loadout: None,
            roster: vec![],
            minimap: BTreeMap::new(),
            driver: OwnVehicle::default(),
            single_shot: false,
            fixed: None,
            phase: RoundPhase::Loading,
            clock: None,
            result: None,
            nrl: nodes::Replica::default(),
            own_node: None,
            roster_node: None,
            previous: None,
            dirty: false,
            ended: false,
            native: None,
        })
    }

    pub fn started(&self) -> bool {
        self.previous.is_some()
    }

    pub fn finished(&self) -> bool {
        self.ended
    }

    pub async fn receive(&mut self, wire: Bundle) -> Result<NativeBundle> {
        self.native = Some(Vec::new());
        let observations = self.update(&wire).await;
        let elements = self.native.take().context("Missing native event buffer")?;
        Ok(NativeBundle {
            seat: self.seat,
            tick: self.tick,
            elements,
            nrl: self.take_nrl_events(),
            observations: observations?,
            wire,
        })
    }

    pub async fn update(&mut self, bundle: &Bundle) -> Result<Vec<Message>> {
        self.nrl.events.clear();
        let mut reader = bundle.element_reader();
        let mut ticked = false;
        let mut messages = vec![];
        let mut elements = 0;
        while let Some(next) = reader.next_element() {
            elements += 1;
            ensure!(
                elements <= wot_mercury::mercury::net::limits::MAX_ELEMENTS_PER_BUNDLE,
                "Oversized arena bundle"
            );
            let NextElementReader::Element(element) = next else {
                bail!("Unexpected arena reply")
            };
            let id = element.id();
            let decoded = match id {
                client::id::UPDATE_FREQUENCY_NOTIFICATION => {
                    let update = element
                        .read_simple::<client::UpdateFrequencyNotification>()?
                        .element;
                    ensure!(update.frequency == 10, "Unsupported server tick rate");
                    self.tick = update.game_time;
                    NativeElement::UpdateFrequency(update)
                }
                client::id::SET_GAME_TIME => {
                    let time = element.read_simple::<client::SetGameTime>()?.element;
                    self.tick = time.game_time;
                    NativeElement::SetGameTime(time)
                }
                client::id::TICK_SYNC => {
                    let sync = element.read_simple::<client::TickSync>()?.element;
                    let delta = sync.tick.wrapping_sub(self.tick as u8);
                    self.tick = self.tick.saturating_add(u32::from(delta));
                    ticked = true;
                    NativeElement::TickSync(sync)
                }
                client::id::CREATE_BASE_PLAYER => {
                    let base = element
                        .read::<client::CreateBasePlayer<'static>, _>(self.dispatch)?
                        .element;
                    ensure!(
                        self.dispatch
                            .entity_from_name("Avatar")
                            .is_some_and(|(id, _)| id == base.entity_type_id),
                        "Expected battle Avatar"
                    );
                    self.avatar = base.entity_id;
                    self.map = number(base.entity_data.as_ref(), "arenaTypeID")?;
                    NativeElement::CreateBasePlayer(base)
                }
                CreateCellPlayer::ID => {
                    let cell = element.read_simple::<CreateCellPlayer>()?.element;
                    self.create_cell_player(cell)?
                }
                CreateArenaEntity::ID => {
                    let entity = element.read_simple::<CreateArenaEntity>()?.element;
                    let properties = self.create_entity(&entity).await?;
                    NativeElement::CreateArenaEntity { entity, properties }
                }
                LeaveArenaEntity::ID => {
                    let entity = element.read_simple::<LeaveArenaEntity>()?.element;
                    self.vehicles.remove(&entity.entity_id);
                    self.areas.remove(&entity.entity_id);
                    self.dirty = true;
                    NativeElement::LeaveArenaEntity(entity)
                }
                VehiclePosition::ID => {
                    let pose = element.read_simple::<VehiclePosition>()?.element;
                    if let Some(vehicle) = self.vehicles.get_mut(&pose.entity_id) {
                        vehicle.set_position(pose.position, pose.direction);
                    }
                    NativeElement::VehiclePosition(pose)
                }
                client::id::SELECT_ENTITY => {
                    let selected = element.read_simple::<client::SelectEntity>()?.element;
                    self.selected = Some(selected.entity_id);
                    NativeElement::SelectEntity(selected)
                }
                client::id::SELECT_PLAYER_ENTITY => {
                    element.read_simple::<client::SelectPlayerEntity>()?;
                    self.selected = None;
                    NativeElement::SelectPlayerEntity
                }
                NrlCreateNode::ID => {
                    let data = element.read_simple::<NrlCreateNode>()?.element;
                    let change = self.nrl.create(self.dispatch, &data.0)?;
                    self.apply_component(elements - 1, change)?;
                    NativeElement::NrlCreateNode(data)
                }
                NrlData::ID => {
                    let data = element.read_simple::<NrlData>()?.element;
                    self.nrl.stage(&data.0)?;
                    NativeElement::NrlData(data)
                }
                ArenaEntityProperties::ID => {
                    let data = element.read_simple::<ArenaEntityProperties>()?.element.0;
                    let entity_id = self
                        .selected
                        .context("Missing target for arena properties")?;
                    let kind = if self.areas.contains_key(&entity_id) {
                        self.area_type
                    } else {
                        self.vehicle_type
                    };
                    let properties = self.properties(entity_id, kind, &data).await?;
                    NativeElement::ArenaEntityProperties {
                        entity_id,
                        properties,
                    }
                }
                client::id::RESOURCE_HEADER => NativeElement::ResourceHeader(
                    element.read_simple::<client::ResourceHeader>()?.element,
                ),
                client::id::RESOURCE_FRAGMENT => NativeElement::ResourceFragment(
                    element.read_simple::<client::ResourceFragment>()?.element,
                ),
                ResetEntities::ID => {
                    let reset = element.read_simple::<ResetEntities>()?.element;
                    self.nrl.reset();
                    self.ended = true;
                    NativeElement::ResetEntities(reset)
                }
                GeometryMapping::ID => NativeElement::GeometryMapping(
                    element.read_simple::<GeometryMapping>()?.element,
                ),
                ControlEntity::ID => {
                    NativeElement::ControlEntity(element.read_simple::<ControlEntity>()?.element)
                }
                AvatarPosition::ID => {
                    NativeElement::AvatarPosition(element.read_simple::<AvatarPosition>()?.element)
                }
                SpaceProperty::ID => {
                    NativeElement::SpaceProperty(element.read_simple::<SpaceProperty>()?.element)
                }
                EnterArenaEntity::ID => NativeElement::EnterArenaEntity(
                    element.read_simple::<EnterArenaEntity>()?.element,
                ),
                SetVehicle::ID => {
                    NativeElement::SetVehicle(element.read_simple::<SetVehicle>()?.element)
                }
                ApplyNrlUnlink::ID => {
                    element.read_simple::<ApplyNrlUnlink>()?;
                    let change = self.nrl.unlink()?;
                    self.apply_component(elements - 1, change)?;
                    NativeElement::ApplyNrlUnlink
                }
                ApplyNrlUpdate::ID => {
                    element.read_simple::<ApplyNrlUpdate>()?;
                    let change = self.nrl.update(self.dispatch)?;
                    self.apply_component(elements - 1, change)?;
                    NativeElement::ApplyNrlUpdate
                }
                _ if client::id::ENTITY_PROPERTY.contains(id) => self.property(element).await?,
                _ if client::id::ENTITY_METHOD.contains(id) => {
                    self.method(element, &mut messages)?
                }
                _ => bail!("Unrecognized arena element {id:#x}"),
            };
            if let Some(native) = &mut self.native {
                native.push(decoded);
            }
        }
        if self.previous.is_none() {
            if self.avatar != 0
                && self.own_node.is_some()
                && self.roster_node.is_some()
                && self.vehicles.contains_key(&self.seat.bot_id)
            {
                let state = self.state();
                messages.push(Message::BattleStarted(BattleStarted {
                    map_id: self.map,
                    loadout: self.loadout.take(),
                    state: Some(state.clone()),
                    poses: Some(self.poses()),
                    destroyed_fragments: std::mem::take(&mut self.new_fragments),
                }));
                self.previous = Some(state);
            }
        } else {
            if self.dirty {
                let state = self.state();
                if self.previous.as_ref() != Some(&state) {
                    self.previous = Some(state.clone());
                    messages.push(Message::StateChanged(StateChanged {
                        tick: self.tick,
                        state: Some(state),
                    }));
                }
            }
            if !self.new_fragments.is_empty() {
                messages.push(Message::SceneryChanged(SceneryChanged {
                    tick: self.tick,
                    fragments: std::mem::take(&mut self.new_fragments),
                }));
            }
            if ticked && !self.ended {
                messages.push(Message::Poses(self.poses()));
            }
        }
        self.dirty = false;
        if self.ended {
            messages.push(Message::BattleEnded);
        }
        Ok(messages)
    }

    fn state(&self) -> State {
        let mut own = self.driver.clone();
        if self.single_shot
            && own.health > 0
            && own
                .reload_timers
                .iter()
                .all(|timer| timer.ends_at_ms.is_none())
            && own.shells.iter().all(|shell| shell.loaded == 0)
            && let Some(shell) = own
                .shells
                .iter_mut()
                .find(|shell| shell.shell == own.selected_shell && shell.remaining > 0)
        {
            // Single-shot guns always report zero quantityInClip.
            shell.loaded = 1;
        }
        State {
            phase: self.phase,
            clock: self.clock,
            result: self.result,
            roster: self.roster.clone(),
            own: Some(own),
            visible: self
                .vehicles
                .values()
                .filter(|v| v.status.vehicle != self.seat.bot_id)
                .map(|v| v.status.clone())
                .collect(),
            minimap: self
                .minimap
                .values()
                .filter(|contact| !self.vehicles.contains_key(&contact.vehicle))
                .copied()
                .collect(),
        }
    }

    fn poses(&self) -> Poses {
        Poses {
            tick: self.tick,
            own_fixed_aim: self.fixed,
            own: self
                .vehicles
                .get(&self.seat.bot_id)
                .map(|vehicle| vehicle.pose),
            visible: self
                .vehicles
                .values()
                .filter(|v| v.status.vehicle != self.seat.bot_id)
                .map(|v| v.pose)
                .collect(),
        }
    }

    fn selected_schema(&self) -> Result<&'a EntityDispatch> {
        let name = if self.selected.is_some() {
            "Vehicle"
        } else {
            "Avatar"
        };
        Ok(self
            .dispatch
            .entity_from_name(name)
            .context("Unknown arena entity")?
            .1)
    }

    fn method(
        &mut self,
        element: ElementReader<'_, '_>,
        messages: &mut Vec<Message>,
    ) -> Result<NativeElement> {
        let methods = &self.selected_schema()?.client_methods;
        let call = element
            .read::<client::EntityMethod, _>(methods.as_slice())?
            .element
            .call;
        if let MethodCall::Known { name, args, .. } = &call {
            match (self.selected, name.as_ref(), args.as_slice()) {
                (Some(id), "showShooting", _) if id == self.seat.bot_id => {
                    messages.push(Message::Fired)
                }
                (Some(id), "onHealthChanged", [hp, ..]) => self.health(id, integer(hp)?),
                (None, "onVehicleHealthChanged", [vehicle, hp, ..]) => {
                    self.health(integer(vehicle)?, integer(hp)?)
                }
                (None, "updateArena", [Value::UInt8(3), data]) => {
                    let compressed = bytes(data)?;
                    let (phase, clock) = period(&compressed)?;
                    self.phase = phase;
                    self.clock = Some(clock);
                    self.dirty = true;
                }
                (None, "onRoundFinished", [winner, reason]) => {
                    self.phase = RoundPhase::Finished;
                    self.clock = None;
                    self.result = Some(RoundResult {
                        winner: integer(winner)?,
                        reason: integer(reason)?,
                    });
                    self.dirty = true;
                }
                _ => {}
            }
        }
        Ok(NativeElement::EntityMethod {
            entity_id: self.selected.unwrap_or(self.avatar),
            call,
        })
    }

    fn health(&mut self, vehicle: u32, health: i32) {
        if let Some(v) = self.vehicles.get_mut(&vehicle) {
            v.status.health = health;
        }
        if let Some(contact) = self.minimap.get_mut(&vehicle) {
            contact.health = health;
        }
        if vehicle == self.seat.bot_id {
            self.driver.health = health;
        }
        self.dirty = true;
    }
}

fn period(compressed: &[u8]) -> Result<(RoundPhase, PeriodClock)> {
    let decoder = flate2::read::ZlibDecoder::new(compressed);
    let pickle::Value::Tuple(data) = pickle::from_reader(decoder.take(4096))? else {
        bail!("Expected arena period")
    };
    let [pickle::Value::I64(id), pickle::Value::F64(end), duration, _] = data.as_slice() else {
        bail!("Invalid arena clock")
    };
    let phase = match id {
        2 => RoundPhase::Countdown,
        3 => RoundPhase::Active,
        4 => RoundPhase::Finished,
        _ => bail!("Unexpected arena phase"),
    };
    let length = match duration {
        pickle::Value::I64(seconds) => *seconds as f64,
        pickle::Value::F64(seconds) => *seconds,
        _ => bail!("Invalid period duration"),
    };
    ensure!(
        end.is_finite() && length.is_finite() && length >= 0.,
        "Invalid arena clock"
    );
    Ok((
        phase,
        PeriodClock {
            ends_at_seconds: *end,
            duration_seconds: length,
        },
    ))
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a Value> {
    let Value::Dict(fields) = value else {
        bail!("Expected a dictionary for {name}")
    };
    fields.get(name).with_context(|| format!("Missing {name}"))
}

fn number<T: TryFrom<i64>>(value: &Value, name: &str) -> Result<T> {
    integer(field(value, name)?).with_context(|| format!("Invalid integer field {name}"))
}

fn integer<T: TryFrom<i64>>(value: &Value) -> Result<T> {
    value
        .as_i64()
        .and_then(|v| T::try_from(v).ok())
        .context("Invalid integer")
}

fn float(value: &Value, name: &str) -> Result<f32> {
    let Value::Float32(value) = field(value, name)? else {
        bail!("Invalid float {name}")
    };
    ensure!(value.is_finite(), "Invalid float {name}");
    Ok(*value)
}

fn bytes(value: &Value) -> Result<Vec<u8>> {
    Bytes::from_value(value.clone())
        .map(|b| b.0)
        .context("Invalid byte sequence")
}

#[cfg(test)]
mod tests;
