use super::{ArmorPath, Shot, Surface};
use crate::domain::{
    devices::{DEVICE_STRIKE_CAPACITY, DeviceStrike},
    parameters::BattleParameters,
};
use std::collections::BTreeMap;
use wot_shared_kernel::{Device, ExplosiveShell};

#[derive(Default)]
pub(crate) struct BlastDevices(BTreeMap<Device, (Surface, u16)>);

impl BlastDevices {
    pub fn sample(
        &mut self,
        path: &ArmorPath,
        shell: ExplosiveShell,
        nominal_damage: f32,
        internal_reach: f32,
        protected: wot_shared_kernel::MaterialMask,
    ) {
        self.sample_surfaces(
            path.surfaces.iter().copied(),
            shell,
            nominal_damage,
            internal_reach,
            protected,
        );
    }

    pub(super) fn sample_surfaces(
        &mut self,
        surfaces: impl Iterator<Item = Surface>,
        shell: ExplosiveShell,
        nominal_damage: f32,
        internal_reach: f32,
        protected: wot_shared_kernel::MaterialMask,
    ) {
        let mut absorbed_mm = 0.0;
        let mut entered = false;
        let mut passed = Vec::new();
        for surface in surfaces {
            let distance = surface.distance;
            if distance > shell.artillery_radius || (entered && distance > internal_reach) {
                break;
            }
            let plate = surface.plate;
            let key = (surface.segment.part, surface.material);
            if plate.once && passed.contains(&key) {
                continue;
            }
            if plate.once {
                passed.push(key);
            }
            if plate.damage_factor > 0.0 && plate.device.is_none() {
                if entered {
                    break;
                }
                entered = true;
                absorbed_mm += surface.blast_armor_mm;
                continue;
            }
            if let Some(device) = plate
                .device
                .filter(|_| !protected.contains(surface.material))
            {
                let falloff = 1.0 - (1.0 - shell.edge_factor) * distance / shell.artillery_radius;
                let damage = (nominal_damage * shell.splash_factor * falloff
                    - (absorbed_mm + plate.thickness_mm) * shell.armor_absorption)
                    .round() as u16;
                if damage > 0
                    && self
                        .0
                        .get(&device.device)
                        .is_none_or(|(_, previous)| damage > *previous)
                {
                    self.0.insert(device.device, (surface, damage));
                }
            }
            absorbed_mm += plate.thickness_mm;
        }
    }

    pub fn strikes(
        self,
        shot: &Shot,
        parameters: &BattleParameters,
    ) -> [Option<DeviceStrike>; DEVICE_STRIKE_CAPACITY] {
        let mut strikes = [None; DEVICE_STRIKE_CAPACITY];
        self.add_strikes(shot, parameters, &mut strikes);
        strikes
    }

    pub(super) fn add_strikes(
        self,
        shot: &Shot,
        parameters: &BattleParameters,
        strikes: &mut [Option<DeviceStrike>],
    ) {
        for (_, (surface, damage)) in self.0 {
            shot.record_device_damage(surface, true, damage, strikes, parameters);
        }
    }
}
