use super::*;
use crate::NativeProperty;
use wot_mercury::mercury::{
    app::dispatch::PropertyDef,
    net::element::{Element, ElementLength},
};

struct Property(Value);

impl Element<PropertyDef> for Property {
    fn read_length(property: &PropertyDef, _: u8) -> std::io::Result<ElementLength> {
        Ok(property.length)
    }
    fn read(
        reader: &mut dyn Read,
        property: &PropertyDef,
        _: usize,
        _: u8,
    ) -> std::io::Result<Self> {
        Value::read(reader, &property.ty).map(Self)
    }
    fn write_length(&self, _: &PropertyDef) -> std::io::Result<ElementLength> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    fn write(&self, _: &mut dyn std::io::Write, _: &PropertyDef) -> std::io::Result<u8> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

impl World<'_> {
    pub(super) fn create_cell_player(&mut self, player: CreateCellPlayer) -> Result<NativeElement> {
        let (_, avatar) = self
            .dispatch
            .entity_from_name("Avatar")
            .context("Missing Avatar")?;
        let mut input = player.properties.as_slice();
        let properties = Value::read(&mut input, &avatar.cell_data_ty)?;
        let (&count, mut input) = input
            .split_first()
            .context("Missing Avatar component count")?;
        ensure!(
            count == avatar.static_components_count,
            "Invalid Avatar component count"
        );
        let static_components = Value::read(&mut input, &avatar.cell_components_data_ty)?;
        ensure!(input.is_empty(), "Trailing Avatar cell data");
        self.seat.battle_id = player.space_id;
        self.seat.bot_id = player.vehicle_id;
        Ok(NativeElement::CreateCellPlayer {
            player,
            properties,
            static_components,
        })
    }

    pub(super) async fn create_entity(
        &mut self,
        creation: &CreateArenaEntity,
    ) -> Result<Vec<NativeProperty>> {
        let id = creation.entity_id;
        if creation.type_id == self.vehicle_type {
            ensure!(
                self.vehicles.len() < MAX_ROSTER,
                "Too many visible vehicles"
            );
            let mut vehicle = Vehicle::new(id);
            vehicle.set_position(creation.position, creation.direction);
            self.vehicles.insert(id, vehicle);
            self.dirty = true;
        } else if creation.type_id == self.area_type {
            let chunk = |coord: f32| -> Result<u16> {
                let cell = (coord / 100.0).floor() + 127.0;
                ensure!((0.0..=255.0).contains(&cell), "Invalid scenery chunk");
                Ok(cell as u16)
            };
            let index = (chunk(creation.position.x)? << 8) | chunk(creation.position.z)?;
            ensure!(self.areas.len() < 4096, "Scenery area limit");
            self.areas.insert(id, index);
        }
        self.properties(id, creation.type_id, &creation.properties)
            .await
    }

    pub(super) async fn properties(
        &mut self,
        id: u32,
        kind: u16,
        bytes: &[u8],
    ) -> Result<Vec<NativeProperty>> {
        let area = self.areas.get(&id).copied();
        let schema = self
            .dispatch
            .entity_from_id(kind)
            .context("Missing entity schema")?;
        let (&count, mut input) = bytes.split_first().context("Missing property count")?;
        let mut packed = None;
        let mut properties = Vec::new();
        for _ in 0..count {
            let (&slot, rest) = input.split_first().context("Missing property slot")?;
            input = rest;
            let property = schema
                .properties
                .get(usize::from(slot))
                .context("Invalid property")?;
            let value = Value::read(&mut input, &property.ty)?;
            match (area, property.name.as_ref()) {
                (Some(chunk), name) => self.scenery_records(chunk, name, &value)?,
                (None, _) if kind != self.vehicle_type => (),
                (None, "gunAnglesPacked") => packed = Some(integer(&value)?),
                (None, name) => self.vehicle_property(id, name, &value).await?,
            }
            if self.native.is_some() {
                properties.push(NativeProperty {
                    slot: u16::from(slot),
                    name: property.name.clone(),
                    value,
                });
            }
        }
        ensure!(input.is_empty(), "Trailing property bytes");
        if let Some(angles) = packed
            && let Some(v) = self.vehicles.get_mut(&id)
        {
            v.set_angles(angles);
        }
        Ok(properties)
    }

    pub(super) async fn property(
        &mut self,
        element: ElementReader<'_, '_>,
    ) -> Result<NativeElement> {
        let properties = &self.selected_schema()?.properties;
        let index = client::id::ENTITY_PROPERTY
            .to_exposed_id_checked(u16::try_from(properties.len())?, element.id())
            .context("Unsupported property sub-slot")?;
        let property = properties
            .get(usize::from(index))
            .context("Invalid property slot")?;
        let value = element.read::<Property, _>(property)?.element.0;
        if let Some(id) = self.selected {
            self.vehicle_property(id, &property.name, &value).await?;
        } else if property.name.as_ref() == "isGunLocked" {
            self.driver.gun_locked = integer::<u8>(&value)? != 0;
            self.dirty = true;
        }
        Ok(NativeElement::EntityProperty {
            entity_id: self.selected.unwrap_or(self.avatar),
            property: NativeProperty {
                slot: index,
                name: property.name.clone(),
                value,
            },
        })
    }

    async fn vehicle_property(&mut self, id: u32, name: &str, value: &Value) -> Result<()> {
        let Some(vehicle) = self.vehicles.get_mut(&id) else {
            return Ok(());
        };
        match name {
            "publicInfo" => {
                let descriptor = bytes(field(value, "compDescr")?)?;
                if id == self.seat.bot_id {
                    self.loadout = loadout(&descriptor);
                }
                if let Some(model) = VehicleAppearance::from_descriptor(&descriptor) {
                    if let Some(models) = self.models {
                        vehicle.pitch = models.pitch(model).await?;
                    }
                    vehicle.status.appearance = Some(model);
                }
                self.dirty = true;
            }
            "gunAnglesPacked" => vehicle.set_angles(integer(value)?),
            "health" => self.health(id, integer(value)?),
            "publicStateModifiers" => {
                if let (Some(models), Value::Seq(extras)) = (self.models, value) {
                    vehicle.status.broken_tracks = models
                        .tracks
                        .iter()
                        .map(|&code| extras.contains(&Value::UInt8(code)))
                        .collect();
                    self.dirty = true;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn scenery_records(&mut self, chunk: u16, name: &str, records: &Value) -> Result<()> {
        let Value::Seq(records) = records else {
            bail!("Invalid scenery records")
        };
        for record in records {
            let Value::Seq(record) = record else {
                bail!("Invalid scenery fragment")
            };
            let [
                Value::UInt8(hi),
                Value::UInt8(lo),
                Value::UInt8(payload),
                ..,
            ] = record.as_slice()
            else {
                bail!("Invalid scenery bytes")
            };
            let part = match name {
                "destroyedModules" => u32::from(payload >> 1),
                "destroyedFragiles" => 1,
                "fallenColumns" => 2,
                "fallenTrees" => 3,
                _ => continue,
            };
            let native = (u32::from(chunk) << 16) | u32::from(u16::from_be_bytes([*hi, *lo]));
            let fragment = DestroyedFragment { native, part };
            if self.scenery.insert(fragment) {
                ensure!(self.scenery.len() <= MAX_FRAGMENTS, "Scenery history limit");
                self.new_fragments.push(fragment);
            }
        }
        Ok(())
    }
}
