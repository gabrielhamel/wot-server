use super::*;
use crate::nrl::{NrlChange, NrlEvent};
use std::sync::Arc;
use wot_mercury::{client_formats::WgReadExt, mercury::app::entity::kind};

#[derive(Default)]
pub(super) struct Replica {
    roots: BTreeMap<u16, u32>,
    components: BTreeMap<u16, Component>,
    pending: Option<Vec<u8>>,
    pub(super) events: Vec<NrlEvent>,
}

struct Component {
    parent: u16,
    entity: u32,
    type_id: u16,
    name: Arc<str>,
    properties: Vec<Option<Value>>,
    methods: Vec<Option<usize>>,
}

impl Replica {
    pub(super) fn reset(&mut self) {
        self.roots.clear();
        self.components.clear();
        self.pending = None;
    }

    pub(super) fn contains(&self, node: u16) -> bool {
        self.components.contains_key(&node)
    }

    fn slots_available(&self, node: u16, end: u16) -> bool {
        self.roots.range(node..=end).next().is_none()
            && self
                .components
                .range(..=end)
                .next_back()
                .is_none_or(|(&start, component)| {
                    start < node
                        && usize::from(node - start)
                            > component.properties.len() + component.methods.len() + 1
                })
    }

    pub(super) fn create(&mut self, dispatch: &ScriptDispatch, data: &[u8]) -> Result<NrlChange> {
        let unknown = || NrlChange::Unknown {
            data: data.to_vec(),
        };
        let (root, component) = match data {
            [hi, lo, 0, 1, 1, a, b, c, d, 0, rest @ ..] => {
                let root = u16::from_be_bytes([*hi, *lo]);
                let entity = u32::from_le_bytes([*a, *b, *c, *d]);
                (Some((root, entity)), rest)
            }
            _ => (None, data),
        };
        let [hi, lo, ph, pl, 2, t1, t2, 0, body @ ..] = component else {
            return Ok(unknown());
        };
        let node = u16::from_be_bytes([*hi, *lo]);
        let parent = u16::from_be_bytes([*ph, *pl]);
        let entity = match root {
            Some((id, entity)) => {
                ensure!(id == parent, "NRL component parent mismatch");
                entity
            }
            None => match self.roots.get(&parent) {
                Some(entity) => *entity,
                None => return Ok(unknown()),
            },
        };
        let nrl_type = u16::from_le_bytes([*t1, *t2]);
        let Some((type_id, schema)) = dispatch.component_from_nrl_id(nrl_type) else {
            return Ok(unknown());
        };
        let name = dispatch
            .script
            .dynamic_components
            .get(
                usize::from(type_id)
                    .checked_sub(dispatch.script.entities.len() + 1)
                    .context("Invalid NRL component id")?,
            )
            .context("Missing NRL component")?
            .name
            .clone();
        let children = schema.properties.len() + schema.client_methods.len() + 1;
        let end = node
            .checked_add(u16::try_from(children)?)
            .context("NRL node overflow")?;
        ensure!(
            (root.is_none() || self.roots.len() < MAX_ROSTER + 3)
                && self.components.len() < MAX_ROSTER + 4,
            "Too many NRL components"
        );
        ensure!(
            self.slots_available(node, end)
                && (root.is_none()
                    || (!(node..=end).contains(&parent) && self.slots_available(parent, parent))),
            "Overlapping NRL slots"
        );
        let (instructions, body) = body
            .split_at_checked(children + 1)
            .context("Truncated NRL tree")?;
        if instructions.last() != Some(&0x82)
            || !instructions.iter().take(children).all(|&b| b == 1)
        {
            return Ok(unknown());
        }
        let (mask, mut values) = body
            .split_at_checked(children.div_ceil(8))
            .context("Truncated NRL mask")?;
        let present = |index: usize| {
            mask.get(index / 8)
                .is_some_and(|byte| byte & (1 << (index % 8)) != 0)
        };
        let mut properties = Vec::new();
        for (index, property) in schema.properties.iter().enumerate() {
            let value = present(index)
                .then(|| Value::read(&mut values, &property.ty))
                .transpose()
                .with_context(|| format!("Decode NRL property {}", property.name))?;
            properties.push((property.name.clone(), value));
        }
        let mut methods = Vec::new();
        let mut slots = Vec::new();
        for offset in 0..schema.client_methods.len() {
            let slot = present(schema.properties.len() + offset)
                .then(|| values.read_packed_u24())
                .transpose()?
                .map(|n| n as usize);
            let method = slot
                .map(|id| {
                    schema
                        .client_methods
                        .get(id)
                        .context("Unknown NRL method slot")
                })
                .transpose()?;
            methods.push(method.map(|m| m.name.clone()));
            slots.push(slot);
        }
        ensure!(values.is_empty(), "Trailing NRL creation bytes");
        if root.is_some() {
            self.roots.insert(parent, entity);
        }
        self.components.insert(
            node,
            Component {
                parent,
                entity,
                type_id,
                name: name.clone(),
                properties: properties.iter().map(|(_, v)| v.clone()).collect(),
                methods: slots,
            },
        );
        Ok(NrlChange::Created {
            node,
            parent,
            entity,
            nrl_type,
            component: name,
            properties,
            methods,
        })
    }

    pub(super) fn stage(&mut self, data: &[u8]) -> Result<()> {
        ensure!(self.pending.is_none(), "Unapplied NRL data");
        self.pending = Some(data.to_vec());
        Ok(())
    }

    pub(super) fn unlink(&mut self) -> Result<NrlChange> {
        let data = self.pending.take().context("Missing NRL unlink data")?;
        let node = u16::from_be_bytes(data.as_slice().try_into().context("Invalid NRL unlink")?);
        let entity = if let Some(entity) = self.roots.remove(&node) {
            self.components.retain(|_, c| c.parent != node);
            entity
        } else if let Some(component) = self.components.remove(&node) {
            component.entity
        } else {
            return Ok(NrlChange::Unknown { data });
        };
        Ok(NrlChange::Unlinked { node, entity })
    }

    pub(super) fn update(&mut self, dispatch: &ScriptDispatch) -> Result<NrlChange> {
        let data = self.pending.take().context("Missing NRL update data")?;
        let [hi, lo, body @ ..] = data.as_slice() else {
            bail!("Incomplete NRL update")
        };
        let node = u16::from_be_bytes([*hi, *lo]);
        let Some((&start, live)) = self.components.range_mut(..node).next_back() else {
            return Ok(NrlChange::Unknown { data });
        };
        let index = usize::from(node - start - 1);
        let schema = dispatch
            .entity_from_id(live.type_id)
            .context("Missing NRL schema")?;
        let entity = live.entity;
        let component = live.name.clone();
        if let Some(property) = schema.properties.get(index) {
            let name = property.name.clone();
            let slot = live
                .properties
                .get_mut(index)
                .context("Missing NRL property slot")?;
            if !property.volatile && body.first() == Some(&2) {
                let (row, field, value) = patch_field(
                    record(body, 2)?,
                    schema.properties.len(),
                    index,
                    &property.ty,
                    slot,
                )?;
                return Ok(NrlChange::Field {
                    node,
                    entity,
                    component,
                    property: name,
                    row,
                    field,
                    value,
                });
            }
            let mut input = if property.volatile {
                body
            } else if body.first().is_some_and(|&kind| kind != 0) {
                return Ok(NrlChange::Unknown { data });
            } else {
                record(body, 0)?
            };
            let value = Value::read(&mut input, &property.ty)?;
            ensure!(input.is_empty(), "Trailing NRL property bytes");
            *slot = Some(value.clone());
            Ok(NrlChange::Property {
                node,
                entity,
                component,
                name,
                value,
            })
        } else {
            let offset = index - schema.properties.len();
            let Some(method) = live
                .methods
                .get(offset)
                .copied()
                .flatten()
                .and_then(|id| schema.client_methods.get(id))
            else {
                return Ok(NrlChange::Unknown { data });
            };
            let mut input = body;
            let args = method.read_args(&mut input)?;
            ensure!(input.is_empty(), "Trailing NRL method bytes");
            Ok(NrlChange::Method {
                node,
                entity,
                component,
                name: method.name.clone(),
                args,
            })
        }
    }
}

fn patch_field(
    patch: &[u8],
    count: usize,
    index: usize,
    ty: &Ty,
    slot: &mut Option<Value>,
) -> Result<(usize, Arc<str>, Value)> {
    let (TyKind::Array(array), Some(Value::Seq(rows))) = (kind(ty), slot) else {
        bail!("Missing NRL array for patch")
    };
    let TyKind::Dict(fields) = kind(&array.ty) else {
        bail!("Invalid NRL dictionary")
    };
    let mut reader = Path { patch, bit: 0 };
    ensure!(
        reader.read(1)? == 1 && reader.index(count)? == index && reader.read(1)? == 1,
        "Invalid NRL field path"
    );
    let row = reader.index(rows.len())?;
    ensure!(reader.read(1)? == 0, "Invalid NRL subfield path");
    let field = reader.index(fields.properties.len())?;
    let definition = fields.properties.get(field).context("Invalid NRL field")?;
    let mut input = patch
        .get(reader.bit.div_ceil(8)..)
        .context("Invalid NRL update")?;
    let value = Value::read(&mut input, &definition.ty)?;
    ensure!(input.is_empty(), "Trailing NRL patch bytes");
    let Some(Value::Dict(entry)) = rows.get_mut(row) else {
        bail!("Missing NRL dictionary")
    };
    entry.insert(definition.name.clone(), value.clone());
    Ok((row, definition.name.clone(), value))
}

fn record(data: &[u8], expected: u8) -> Result<&[u8]> {
    let mut body = data;
    ensure!(body.read_u8()? == expected, "Unexpected NRL record type");
    let len = body.read_packed_u24()? as usize;
    ensure!(len == body.len(), "Invalid NRL record length");
    Ok(body)
}

struct Path<'a> {
    patch: &'a [u8],
    bit: usize,
}

impl Path<'_> {
    fn index(&mut self, count: usize) -> Result<usize> {
        let width = usize::BITS - count.saturating_sub(1).leading_zeros();
        let value = self.read(width)?;
        ensure!(value < count, "Index outside NRL path");
        Ok(value)
    }

    fn read(&mut self, width: u32) -> Result<usize> {
        let mut value = 0;
        for _ in 0..width {
            let byte = self.patch.get(self.bit / 8).context("Truncated NRL path")?;
            value = (value << 1) | usize::from((byte >> (7 - self.bit % 8)) & 1);
            self.bit += 1;
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests;
