use super::*;
use wot_mercury::{client_formats::WgReadExt, mercury::app::entity::kind};

impl World<'_> {
    pub(super) fn create_component(&mut self, data: &[u8]) -> Result<()> {
        // Compound node creation carries an entity header followed by its component.
        let [_, _, _, _, 1, entity @ ..] = data else {
            return Ok(());
        };
        let mut entity = entity;
        let entity_id = entity.read_u32()?;
        let [0, hi, lo, _, _, 2, t1, t2, 0, body @ ..] = entity else {
            return Ok(());
        };
        let Some((id, schema)) = self
            .dispatch
            .component_from_nrl_id(u16::from_le_bytes([*t1, *t2]))
        else {
            return Ok(());
        };
        let own = self
            .dispatch
            .entity_from_name("OwnVehicle")
            .is_some_and(|(own, _)| own == id)
            && entity_id == self.seat.bot_id;
        let roster = self
            .dispatch
            .entity_from_name("AvatarVehiclesInfo")
            .is_some_and(|(roster, _)| roster == id);
        let first = u16::from_be_bytes([*hi, *lo])
            .checked_add(1)
            .context("Invalid NRL component node")?;
        if own {
            self.own_node = Some(first);
        } else if roster {
            self.roster_node = Some(first);
        } else {
            return Ok(());
        }
        let children = schema.properties.len() + schema.client_methods.len() + 1;
        let (instructions, body) = body
            .split_at_checked(children + 1)
            .context("Truncated NRL tree")?;
        ensure!(
            instructions.last() == Some(&0x82),
            "Unsupported NRL property mask"
        );
        let (mask, mut values) = body
            .split_at_checked(children.div_ceil(8))
            .context("Truncated NRL mask")?;
        for (index, property) in schema.properties.iter().enumerate() {
            if mask
                .get(index / 8)
                .is_some_and(|byte| byte & (1 << (index % 8)) != 0)
            {
                let value = Value::read(&mut values, &property.ty)
                    .with_context(|| format!("Decode NRL property {}", property.name))?;
                if own {
                    self.hud(&property.name, value)?;
                } else if property.name.as_ref() == "vehiclesInfo" {
                    self.initial_roster(value)?;
                }
            }
        }
        Ok(())
    }

    fn initial_roster(&mut self, value: Value) -> Result<()> {
        let Value::Seq(rows) = value else {
            bail!("Missing vehiclesInfo")
        };
        ensure!(
            !rows.is_empty() && rows.len() <= MAX_ROSTER,
            "Invalid roster count"
        );
        self.roster = rows
            .into_iter()
            .map(|row| {
                let descriptor = bytes(field(&row, "compDescr")?)?;
                let vehicle_type_id =
                    loadout(&descriptor).and_then(|loadout| loadout.vehicle_type_id);
                let name = String::from_utf8_lossy(&bytes(field(&row, "name")?)?).into_owned();
                ensure!(name.len() <= 1024, "Roster name too long");
                Ok(RosterEntry {
                    vehicle: number(&row, "vehicleID")?,
                    vehicle_type_id,
                    name,
                    team: number(&row, "team")?,
                    ready: number::<u8>(&row, "isAvatarReady")? != 0,
                    destroyed: number::<u8>(&row, "isAlive")? == 0 && vehicle_type_id.is_some(),
                })
            })
            .collect::<Result<_>>()?;
        self.dirty = true;
        Ok(())
    }

    pub(super) fn update_component(&mut self, data: &[u8]) -> Result<()> {
        let [hi, lo, body @ ..] = data else {
            bail!("Incomplete NRL update")
        };
        let node = u16::from_be_bytes([*hi, *lo]);
        for (name, start) in [
            ("OwnVehicle", self.own_node),
            ("AvatarVehiclesInfo", self.roster_node),
        ] {
            let Some(index) = start
                .and_then(|first| node.checked_sub(first))
                .map(usize::from)
            else {
                continue;
            };
            let Some((_, schema)) = self.dispatch.entity_from_name(name) else {
                continue;
            };
            let Some(property) = schema.properties.get(index) else {
                continue;
            };
            if name == "OwnVehicle" {
                let mut input = if property.volatile {
                    body
                } else {
                    record(body, 0)?
                };
                let value = Value::read(&mut input, &property.ty)?;
                self.hud(&property.name, value)?;
            } else if property.name.as_ref() == "vehiclesInfo" {
                let patch = record(body, 2)?;
                self.roster_change(patch, schema.properties.len(), index, &property.ty)?;
            }
            break;
        }
        Ok(())
    }

    fn roster_change(&mut self, patch: &[u8], count: usize, index: usize, ty: &Ty) -> Result<()> {
        let TyKind::Array(array) = kind(ty) else {
            bail!("Invalid roster array")
        };
        let TyKind::Dict(fields) = kind(&array.ty) else {
            bail!("Invalid roster dictionary")
        };
        let mut reader = Path { patch, bit: 0 };
        ensure!(
            reader.read(1)? == 1 && reader.index(count)? == index && reader.read(1)? == 1,
            "Invalid roster field path"
        );
        let row = reader.index(self.roster.len())?;
        ensure!(reader.read(1)? == 0, "Invalid roster subfield path");
        let field = reader.index(fields.properties.len())?;
        let definition = fields
            .properties
            .get(field)
            .context("Invalid roster field")?;
        let mut input = patch
            .get(reader.bit.div_ceil(8)..)
            .context("Invalid roster update")?;
        let value = Value::read(&mut input, &definition.ty)?;
        let entry = self.roster.get_mut(row).context("Missing roster entry")?;
        match definition.name.as_ref() {
            "isAvatarReady" => entry.ready = integer::<u8>(&value)? != 0,
            "isAlive" => entry.destroyed = integer::<u8>(&value)? == 0,
            "position" => {
                let Value::Seq(position) = value else {
                    bail!("Invalid minimap position")
                };
                let [Value::Int16(x), Value::Int16(z)] = position.as_slice() else {
                    bail!("Invalid minimap coordinates")
                };
                let vehicle = entry.vehicle;
                if [*x, *z] == [i16::MIN; 2] {
                    self.minimap.remove(&vehicle);
                } else {
                    let contact = self
                        .minimap
                        .entry(vehicle)
                        .or_insert_with(|| MinimapContact {
                            vehicle,
                            ..Default::default()
                        });
                    contact.x_metres = i32::from(*x);
                    contact.z_metres = i32::from(*z);
                }
            }
            _ => return Ok(()),
        }
        self.dirty = true;
        Ok(())
    }

    fn hud(&mut self, name: &str, value: Value) -> Result<()> {
        match (name, value) {
            ("vehicleAmmoList", Value::Seq(rows)) => {
                self.driver.shells.clear();
                for row in rows {
                    let shell: i32 = number(&row, "compactDescr")?;
                    if shell & 15 == 10 {
                        self.driver.shells.push(Shells {
                            shell,
                            remaining: number(&row, "quantity")?,
                            loaded: number(&row, "quantityInClip")?,
                        });
                    }
                }
            }
            ("vehicleSettings", Value::Seq(rows)) => {
                for row in rows {
                    if number::<u8>(&row, "code")? == 0 {
                        self.driver.selected_shell = number(&row, "value")?;
                    }
                }
            }
            ("vehicleGunReloadTime", reload) => {
                let left = float(&reload, "timeLeft")?;
                let end = float(&reload, "endTime")?;
                self.driver.reload_timers = vec![Timer {
                    ends_at_ms: (left > 0.).then_some((end * 1000.).round() as u64),
                }];
            }
            ("vehicleHealthInfo", health) => self.driver.health = number(&health, "health")?,
            ("fixAngles", Value::None) => self.fixed = None,
            ("fixAngles", angles) => {
                self.fixed = Some(Angles {
                    yaw: float(&angles, "turretYaw")?,
                    pitch: float(&angles, "gunPitch")?,
                })
            }
            _ => return Ok(()),
        }
        self.dirty = true;
        Ok(())
    }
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
