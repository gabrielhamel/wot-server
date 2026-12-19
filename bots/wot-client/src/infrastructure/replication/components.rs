use super::*;
use crate::nrl::{NrlChange, NrlEvent};

impl World<'_> {
    pub(crate) fn take_nrl_events(&mut self) -> Vec<NrlEvent> {
        std::mem::take(&mut self.nrl.events)
    }

    pub(super) fn apply_component(
        &mut self,
        element_index: usize,
        change: NrlChange,
    ) -> Result<()> {
        match &change {
            NrlChange::Created {
                node,
                entity,
                component,
                properties,
                ..
            } if component.as_ref() == "OwnVehicle" && *entity == self.seat.bot_id => {
                self.own_node = Some(*node);
                for (name, value) in properties {
                    if let Some(value) = value {
                        self.hud(name, value)?;
                    }
                }
            }
            NrlChange::Created {
                node,
                component,
                properties,
                ..
            } if component.as_ref() == "AvatarVehiclesInfo" => {
                self.roster_node = Some(*node);
                for (name, value) in properties {
                    if name.as_ref() == "vehiclesInfo"
                        && let Some(rows) = value
                    {
                        self.initial_roster(rows)?;
                    }
                }
            }
            NrlChange::Property {
                entity,
                component,
                name,
                value,
                ..
            } if component.as_ref() == "OwnVehicle" && *entity == self.seat.bot_id => {
                self.hud(name, value)?;
            }
            NrlChange::Property {
                component,
                name,
                value,
                ..
            } if component.as_ref() == "AvatarVehiclesInfo" && name.as_ref() == "vehiclesInfo" => {
                self.initial_roster(value)?;
            }
            NrlChange::Field {
                component,
                property,
                row,
                field,
                value,
                ..
            } if component.as_ref() == "AvatarVehiclesInfo"
                && property.as_ref() == "vehiclesInfo" =>
            {
                self.roster_change(*row, field, value)?;
            }
            NrlChange::Unlinked { .. } => {
                if self.own_node.is_some_and(|node| !self.nrl.contains(node)) {
                    self.own_node = None;
                    self.driver = OwnVehicle::default();
                    self.single_shot = false;
                    self.fixed = None;
                    self.dirty = true;
                }
                if self
                    .roster_node
                    .is_some_and(|node| !self.nrl.contains(node))
                {
                    self.roster_node = None;
                    self.roster.clear();
                    self.minimap.clear();
                    self.dirty = true;
                }
            }
            _ => {}
        }
        self.nrl.events.push(NrlEvent {
            element_index,
            change,
        });
        Ok(())
    }

    fn initial_roster(&mut self, value: &Value) -> Result<()> {
        let Value::Seq(rows) = value else {
            bail!("Missing vehiclesInfo")
        };
        ensure!(
            !rows.is_empty() && rows.len() <= MAX_ROSTER,
            "Invalid roster count"
        );
        self.roster = rows
            .iter()
            .map(|row| {
                let descriptor = bytes(field(row, "compDescr")?)?;
                let vehicle_type_id =
                    loadout(&descriptor).and_then(|loadout| loadout.vehicle_type_id);
                let name = String::from_utf8_lossy(&bytes(field(row, "name")?)?).into_owned();
                ensure!(name.len() <= 1024, "Roster name too long");
                Ok(RosterEntry {
                    vehicle: number(row, "vehicleID")?,
                    vehicle_type_id,
                    name,
                    team: number(row, "team")?,
                    ready: number::<u8>(row, "isAvatarReady")? != 0,
                    destroyed: number::<u8>(row, "isAlive")? == 0 && vehicle_type_id.is_some(),
                })
            })
            .collect::<Result<_>>()?;
        self.dirty = true;
        Ok(())
    }

    fn roster_change(&mut self, row: usize, name: &str, value: &Value) -> Result<()> {
        let entry = self.roster.get_mut(row).context("Missing roster entry")?;
        match name {
            "isAvatarReady" => entry.ready = integer::<u8>(value)? != 0,
            "isAlive" => entry.destroyed = integer::<u8>(value)? == 0,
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

    fn hud(&mut self, name: &str, value: &Value) -> Result<()> {
        match (name, value) {
            ("vehicleAmmoList", Value::Seq(rows)) => {
                self.driver.shells.clear();
                for row in rows {
                    let shell: i32 = number(row, "compactDescr")?;
                    if shell & 15 == 10 {
                        self.driver.shells.push(Shells {
                            shell,
                            remaining: number(row, "quantity")?,
                            loaded: number(row, "quantityInClip")?,
                        });
                    }
                }
            }
            ("vehicleSettings", Value::Seq(rows)) => {
                for row in rows {
                    if number::<u8>(row, "code")? == 0 {
                        self.driver.selected_shell = number(row, "value")?;
                    }
                }
            }
            ("vehicleGunReloadTime" | "vehicleClipReloadTime", reload) => {
                let left = float(reload, "timeLeft")?;
                let end = float(reload, "endTime")?;
                let clip = name == "vehicleClipReloadTime";
                if !clip {
                    self.single_shot = float(reload, "clipTime")? == 0.;
                }
                self.driver.reload_timers.resize(2, Timer::default());
                let timer = self
                    .driver
                    .reload_timers
                    .get_mut(usize::from(clip))
                    .context("Missing reload timer")?;
                timer.ends_at_ms = (left > 0.).then_some((end * 1000.).round() as u64);
            }
            ("vehicleHealthInfo", health) => self.driver.health = number(health, "health")?,
            ("fixAngles", Value::None) => self.fixed = None,
            ("fixAngles", angles) => {
                self.fixed = Some(Angles {
                    yaw: float(angles, "turretYaw")?,
                    pitch: float(angles, "gunPitch")?,
                })
            }
            _ => return Ok(()),
        }
        self.dirty = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_mercury::mercury::script::{Entity, Interface, Script};

    fn test_dispatch() -> ScriptDispatch {
        let entities = ["Vehicle", "AreaDestructibles"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| Entity {
                id: index + 1,
                parent: None,
                from_extension: None,
                interface: Interface {
                    name: name.into(),
                    implements: vec![],
                    properties: vec![],
                    temp_properties: vec![],
                    client_methods: vec![],
                    base_methods: vec![],
                    cell_methods: vec![],
                },
            })
            .collect();
        ScriptDispatch::new(Script {
            entities,
            ..Default::default()
        })
    }

    fn driver(dispatch: &ScriptDispatch) -> World<'_> {
        let mut world = World::new(dispatch, None).unwrap();
        world.driver.health = 100;
        world.driver.selected_shell = 10;
        world.driver.shells.push(Shells {
            shell: 10,
            remaining: 20,
            loaded: 0,
        });
        world
    }

    fn timer(interval: f32, left: f32) -> Value {
        Value::Dict(BTreeMap::from([
            ("clipTime".into(), Value::Float32(interval)),
            ("timeLeft".into(), Value::Float32(left)),
            ("endTime".into(), Value::Float32(10.0 + left)),
        ]))
    }

    #[test]
    fn magazine_refill_survives_gun_cooldown_and_keeps_real_round_counts() {
        let dispatch = test_dispatch();
        let mut world = driver(&dispatch);
        world.hud("vehicleClipReloadTime", &timer(2., 8.)).unwrap();
        world.hud("vehicleGunReloadTime", &timer(2., 2.)).unwrap();
        let own = world.state().own.unwrap();
        assert_eq!(own.reload_timers[0].ends_at_ms, Some(12_000));
        assert_eq!(own.reload_timers[1].ends_at_ms, Some(18_000));
        world.hud("vehicleGunReloadTime", &timer(2., 0.)).unwrap();
        let own = world.state().own.unwrap();
        assert_eq!(own.reload_timers[0].ends_at_ms, None);
        assert_eq!(own.reload_timers[1].ends_at_ms, Some(18_000));
        assert_eq!(own.shells[0].loaded, 0);
        world.driver.shells[0].loaded = 2;
        assert_eq!(world.state().own.unwrap().shells[0].loaded, 2);
        world.driver.shells[0].loaded = 0;
        world.hud("vehicleClipReloadTime", &timer(2., 0.)).unwrap();
        assert_eq!(world.state().own.unwrap().shells[0].loaded, 0);
    }

    #[test]
    fn single_shot_requires_an_idle_gun_and_available_ammunition() {
        let dispatch = test_dispatch();
        let mut world = driver(&dispatch);
        let loaded = |world: &World<'_>| world.state().own.unwrap().shells[0].loaded;
        assert_eq!(loaded(&world), 0);
        world.hud("vehicleGunReloadTime", &timer(0., 4.)).unwrap();
        world.hud("vehicleClipReloadTime", &timer(0., 0.)).unwrap();
        assert_eq!(loaded(&world), 0);
        world.hud("vehicleGunReloadTime", &timer(0., 0.)).unwrap();
        assert_eq!(loaded(&world), 1);
        assert_eq!(world.driver.shells[0].loaded, 0);
        world.driver.shells[0].remaining = 0;
        assert_eq!(loaded(&world), 0);
    }
}
