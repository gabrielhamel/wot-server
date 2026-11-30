use super::super::vehicle_damage::VehicleDeath;
use super::*;
use std::sync::atomic::Ordering;

pub(super) const ROSTER_ENTITY_NODE: u16 = 2;

impl ArenaWire {
    pub(in super::super) fn roster_ready(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        count: usize,
        row: usize,
        ready: bool,
    ) -> Result<()> {
        self.roster_fields(
            delivery,
            client,
            count,
            row,
            [("isAvatarReady", WireValue::UInt8(u8::from(ready)))],
        )
    }

    pub(in super::super) fn roster_position(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        count: usize,
        row: usize,
        position: [i16; 2],
    ) -> Result<()> {
        self.roster_fields(
            delivery,
            client,
            count,
            row,
            [(
                "position",
                WireValue::Seq(position.into_iter().map(WireValue::Int16).collect()),
            )],
        )
    }

    pub(in super::super) fn roster_death(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        count: usize,
        row: usize,
        death: VehicleDeath,
    ) -> Result<()> {
        let schema = self
            .dispatch
            .entity_from_id(self.roster_component)
            .context("Missing roster component")?;
        let roster = schema
            .properties
            .iter()
            .find(|property| &*property.name == "vehiclesInfo")
            .context("Missing vehiclesInfo")?;
        let TyKind::Array(array) = unalias(&roster.ty) else {
            anyhow::bail!("vehiclesInfo is not an array");
        };
        let ty = field(&array.ty, "deathInfo")?;
        let death_info = dict(
            ty,
            [
                ("victimID", id(ty, "victimID", death.victim)?),
                ("killerID", id(ty, "killerID", death.attacker)?),
                ("reasonID", WireValue::Int8(i8::try_from(death.reason)?)),
                ("equipmentID", WireValue::Int16(0)),
                ("numVehiclesAffected", WireValue::Int16(1)),
            ],
        )?;
        self.roster_fields(
            delivery,
            client,
            count,
            row,
            [
                ("deathInfo", death_info),
                ("isAlive", WireValue::UInt8(0)),
                (
                    "position",
                    WireValue::Seq(vec![WireValue::Int16(i16::MIN); 2]),
                ),
            ],
        )
    }

    fn roster_fields(
        &self,
        delivery: &mut impl ArenaDelivery,
        client: ParticipantId,
        count: usize,
        row: usize,
        values: impl IntoIterator<Item = (&'static str, WireValue)>,
    ) -> Result<()> {
        let schema = self
            .dispatch
            .entity_from_id(self.roster_component)
            .context("Missing roster component")?;
        let (index, roster) = schema
            .properties
            .iter()
            .enumerate()
            .find(|(_, property)| &*property.name == "vehiclesInfo")
            .context("Missing vehiclesInfo")?;
        let TyKind::Array(array) = unalias(&roster.ty) else {
            anyhow::bail!("vehiclesInfo is not an array");
        };
        let TyKind::Dict(fields) = unalias(&array.ty) else {
            anyhow::bail!("Roster entry is not a dictionary");
        };
        anyhow::ensure!(row < count, "Invalid roster row");
        let node = ROSTER_ENTITY_NODE + 2 + u16::try_from(index)?;
        let mut records = Vec::new();
        let generation = self.roster_generation.fetch_add(1, Ordering::Relaxed);
        for (name, value) in values
            .into_iter()
            .chain([("__generation", WireValue::UInt32(generation))])
        {
            let (field, def) = fields
                .properties
                .iter()
                .enumerate()
                .find(|(_, p)| &*p.name == name)
                .with_context(|| format!("Missing roster field {name}"))?;
            anyhow::ensure!(
                def.ty.is_instance(&value),
                "Unexpected roster field type for {name}"
            );
            let mut path = pack_path([
                (1, 1),
                (index, index_width(schema.properties.len())),
                (1, 1),
                (row, index_width(count)),
                (0, 1),
                (field, index_width(fields.properties.len())),
            ]);
            value.write(&mut path, &def.ty)?;
            let mut record = node.to_be_bytes().to_vec();
            record.push(2);
            record.write_blob_variable(&path)?;
            records.push(record);
        }
        for record in records {
            delivery.send_arena_element(client, NrlData(record))?;
            delivery.send_arena_element(client, ApplyNrlUpdate {})?;
        }
        Ok(())
    }
}

fn index_width(count: usize) -> u32 {
    usize::BITS - count.saturating_sub(1).leading_zeros()
}

fn pack_path(fields: [(usize, u32); 6]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut current = 0;
    let mut used = 0;
    for (value, width) in fields {
        for shift in (0..width).rev() {
            current |= (((value >> shift) & 1) as u8) << (7 - used);
            used += 1;
            if used == 8 {
                bytes.push(current);
                current = 0;
                used = 0;
            }
        }
    }
    if used != 0 {
        bytes.push(current);
    }
    bytes
}
