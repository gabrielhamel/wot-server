//! Ordered battle traffic after Mercury reassembly and duplicate suppression.
use crate::{Message, NrlEvent, Seat};
use std::sync::Arc;
use wot_mercury::mercury::{
    app::client::element::{self as client, arena::*},
    net::bundle::Bundle,
};
pub use wot_mercury::mercury::{app::dispatch::MethodCall, script::Value};

/// One server bundle. The seat can still be incomplete during arena entry.
/// The derived observations never replace or filter the underlying elements.
pub struct NativeBundle {
    pub seat: Seat,
    pub tick: u32,
    pub elements: Vec<NativeElement>,
    pub nrl: Vec<NrlEvent>,
    pub observations: Vec<Message>,
    pub(crate) wire: Bundle,
}

impl NativeBundle {
    /// Original decrypted Mercury packets in bundle order, including their framing.
    /// Login and BaseApp ticket exchanges are outside the battle stream.
    pub fn packets(&self) -> impl Iterator<Item = &[u8]> {
        self.wire.iter().map(|packet| packet.slice())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NativeProperty {
    pub slot: u16,
    pub name: Arc<str>,
    pub value: Value,
}

/// Exactly one entry per element, including selection and NRL apply boundaries.
/// Method arguments use the active resource bundle's script types.
#[derive(Clone, Debug)]
pub enum NativeElement {
    UpdateFrequency(client::UpdateFrequencyNotification),
    SetGameTime(client::SetGameTime),
    TickSync(client::TickSync),
    CreateBasePlayer(client::CreateBasePlayer<'static>),
    CreateCellPlayer {
        player: CreateCellPlayer,
        properties: Value,
        static_components: Value,
    },
    GeometryMapping(GeometryMapping),
    SpaceProperty(SpaceProperty),
    EnterArenaEntity(EnterArenaEntity),
    CreateArenaEntity {
        entity: CreateArenaEntity,
        properties: Vec<NativeProperty>,
    },
    ControlEntity(ControlEntity),
    SetVehicle(SetVehicle),
    AvatarPosition(AvatarPosition),
    VehiclePosition(VehiclePosition),
    LeaveArenaEntity(LeaveArenaEntity),
    SelectEntity(client::SelectEntity),
    SelectPlayerEntity,
    EntityMethod {
        entity_id: u32,
        call: MethodCall,
    },
    EntityProperty {
        entity_id: u32,
        property: NativeProperty,
    },
    ArenaEntityProperties {
        entity_id: u32,
        properties: Vec<NativeProperty>,
    },
    NrlCreateNode(NrlCreateNode),
    NrlData(NrlData),
    ApplyNrlUpdate,
    ApplyNrlUnlink,
    ResourceHeader(client::ResourceHeader),
    ResourceFragment(client::ResourceFragment),
    ResetEntities(ResetEntities),
}
