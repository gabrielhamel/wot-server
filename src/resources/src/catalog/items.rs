use crate::{
    ResourceBundle,
    pxml::{Element, Value},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};
use wot_shared_kernel::ShellStun;

#[derive(Clone, Copy)]
pub enum ArtefactFamily {
    OptionalDevices,
    Equipment,
}

#[derive(Default)]
pub struct SupplySlotDefinitions {
    pub optional_devices: BTreeMap<i64, BTreeSet<String>>,
    pub consumables: BTreeSet<i64>,
    pub directives: BTreeSet<i64>,
}

pub struct ArmorDefinitions {
    pub materials: BTreeMap<String, (u32, Element)>,
    pub module_groups: BTreeMap<String, Vec<String>>,
    pub projectile_speed_factor: f32,
    pub explosion_factors: [f32; 4],
    pub stun_defaults: ShellStun,
}

pub(super) const COMMON: &str = "scripts/item_defs/vehicles/common";

impl ResourceBundle {
    pub fn artefacts(&self, family: ArtefactFamily) -> io::Result<Box<Element>> {
        let name = match family {
            ArtefactFamily::OptionalDevices => "optional_devices",
            ArtefactFamily::Equipment => "equipments",
        };
        self.read_xml(&format!("{COMMON}/{name}.xml"))
    }

    pub fn supply_slot_types(&self) -> anyhow::Result<SupplySlotDefinitions> {
        let data = self.read_xml(&format!("{COMMON}/supply_slot_types.xml"))?;
        let slots = data
            .get_child_element("slots")
            .context("Missing supply slots")?;
        let mut result = SupplySlotDefinitions::default();
        for (_, slot) in slots.iter_child_elements() {
            let Some(id) = slot.get_child_integer("id") else {
                continue;
            };
            if slot.get_child_string("type") == Some("optionalDevice")
                || slot.get_child_string("slotClass") == Some("OptionalDeviceSlot")
            {
                result.optional_devices.insert(
                    id,
                    slot.get_child_string("categories")
                        .unwrap_or_default()
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect(),
                );
            } else if let Some(meta) = slot.get_child_element("meta") {
                match meta.get_child_string("equipmentType") {
                    Some("regular") => {
                        result.consumables.insert(id);
                    }
                    Some("battleBoosters") => {
                        result.directives.insert(id);
                    }
                    _ => {}
                }
            }
        }
        Ok(result)
    }

    pub fn post_progression_trees(&self) -> io::Result<Vec<(String, i64)>> {
        let trees = self.read_xml(&format!("{COMMON}/post_progression/trees.xml"))?;
        Ok(trees
            .iter_child_elements()
            .filter_map(|(name, tree)| Some((name.to_owned(), tree.get_child_integer("id")?)))
            .collect())
    }

    pub fn material_kinds(&self) -> io::Result<Option<Box<Element>>> {
        let path = "system/data/material_kinds.xml";
        self.has_file(path).then(|| self.read_xml(path)).transpose()
    }

    pub fn vehicle_defaults(&self) -> io::Result<Box<Element>> {
        self.read_xml(&format!("{COMMON}/vehicle.xml"))
    }

    pub fn vehicle_armor_defaults(&self) -> io::Result<Option<Box<Element>>> {
        let path = format!("{COMMON}/vehicle_common.xml");
        self.has_file(&path)
            .then(|| self.read_xml(&path))
            .transpose()
    }

    pub fn armor_definitions(&self) -> anyhow::Result<Option<ArmorDefinitions>> {
        let Some(common) = self.vehicle_armor_defaults()? else {
            return Ok(None);
        };
        let defaults = common
            .get_child_element("materials")
            .context("Missing vehicle materials")?;
        let kinds = self
            .material_kinds()?
            .context("Missing system/data/material_kinds.xml")?;
        let materials: BTreeMap<_, _> = kinds
            .iter_children_all()
            .filter_map(|(_, value)| {
                let kind = value.as_element()?;
                let name = kind.get_child_string("desc")?.trim();
                let id = u32::try_from(kind.get_child_integer("id")?).ok()?;
                Some((
                    name.to_owned(),
                    (id, defaults.get_child_element(name)?.clone()),
                ))
            })
            .collect();
        ensure!(!materials.is_empty(), "Missing vehicle armor material IDs");
        let mut module_groups = BTreeMap::new();
        if let Some(groups) = common.get_child_element("moduleKind") {
            for (name, value) in groups.iter_children_all() {
                let names = value.as_string().context("Invalid moduleKind group")?;
                module_groups.insert(
                    name.to_owned(),
                    names.split_whitespace().map(str::to_owned).collect(),
                );
            }
        }
        let projectile_speed_factor = common
            .get_child_value_at(&["miscParams", "projectileSpeedFactor"])
            .and_then(Value::as_float)
            .filter(|value| (0.01..=10.0).contains(value))
            .context("Invalid projectile speed factor")?;
        let explosion_factors = [
            "explosionDamageFactor",
            "explosionDamageAbsorptionFactor",
            "explosionEdgeDamageFactor",
            "shellFragmentsDamageAbsorptionFactor",
        ]
        .map(|key| {
            common
                .get_child_value_at(&["miscParams", key])
                .and_then(Value::as_float)
                .filter(|value| (0.0..=100.0).contains(value))
                .with_context(|| format!("Invalid {key}"))
        })
        .into_iter()
        .collect::<Result<Vec<_>>>()?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Missing explosion factors"))?;
        let path = format!("{COMMON}/stun.xml");
        let stun = self
            .has_file(&path)
            .then(|| self.read_xml(&path))
            .transpose()?;
        Ok(Some(ArmorDefinitions {
            materials,
            module_groups,
            projectile_speed_factor,
            explosion_factors,
            stun_defaults: stun_defaults(stun.as_deref()),
        }))
    }
}

pub(super) fn stun_defaults(xml: Option<&Element>) -> ShellStun {
    let factor = |key, fallback, max| {
        xml.and_then(|xml| xml.get_child_float(key))
            .filter(|value| (0.0..=max).contains(value))
            .unwrap_or(fallback)
    };
    ShellStun {
        radius: 0.0,
        duration: factor("baseStunDuration", 30.0, 120.0),
        guaranteed: factor("guaranteedStunDuration", 0.45, 1.0),
        damage_coefficient: factor("damageDurationCoeff", 0.55, 1.0),
        minimum: factor("minStunDuration", 5.0, 120.0),
        turret_traverse: factor("stunFactorTurretTraverse", 0.6, 1.0),
        view_range: factor("stunFactorViewDistance", 0.75, 1.0),
        guaranteed_effect: factor("guaranteedStunEffect", 0.75, 1.0),
        damage_effect_coefficient: factor("damageEffectCoeff", 0.25, 1.0),
    }
}
