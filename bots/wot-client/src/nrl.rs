//! Dynamic component changes delivered by Mercury's network replication layer.
use std::sync::Arc;
use wot_mercury::mercury::script::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct NrlEvent {
    /// Zero-based index of the create or apply element in this bundle.
    pub element_index: usize,
    pub change: NrlChange,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NrlChange {
    /// Property slots start at node + 1 and method slots follow the properties.
    /// An absent property is distinct from a transmitted script `Value::None`.
    Created {
        node: u16,
        parent: u16,
        entity: u32,
        nrl_type: u16,
        component: Arc<str>,
        properties: Vec<(Arc<str>, Option<Value>)>,
        methods: Vec<Option<Arc<str>>>,
    },
    Property {
        node: u16,
        entity: u32,
        component: Arc<str>,
        name: Arc<str>,
        value: Value,
    },
    Field {
        node: u16,
        entity: u32,
        component: Arc<str>,
        property: Arc<str>,
        row: usize,
        field: Arc<str>,
        value: Value,
    },
    Method {
        node: u16,
        entity: u32,
        component: Arc<str>,
        name: Arc<str>,
        args: Vec<Value>,
    },
    /// A component or an entity root and all its children were removed.
    Unlinked { node: u16, entity: u32 },
    /// No matching live node or supported component layout.
    Unknown { data: Vec<u8> },
}
