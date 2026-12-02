use std::time::{Duration, Instant};
use wot_shared_kernel::Device;

#[derive(Default)]
pub(crate) struct ActiveVehicleEffects {
    pub stunned: bool,
    pub on_fire: bool,
}

pub(crate) struct ConsumableActivation {
    pub effect: ConsumableEffect,
    pub cooldown_started: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ConsumableEffect {
    ModulesRepaired(Vec<Device>),
    CrewTreated {
        restored: Vec<Device>,
        stun_removed: bool,
    },
    FireExtinguished,
}

impl ConsumableEffect {
    pub fn restored_devices(&self) -> &[Device] {
        match self {
            Self::ModulesRepaired(restored) | Self::CrewTreated { restored, .. } => restored,
            Self::FireExtinguished => &[],
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ConsumableRejection {
    VehicleUnavailable,
    NotInstalled,
    NotReady,
    NoEffect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConsumableKind {
    Repair,
    Medical,
    Extinguisher,
}

#[derive(Clone, Copy)]
pub(crate) struct ConsumableDefinition {
    pub id: u16,
    pub kind: ConsumableKind,
    pub cooldown: u16,
    pub quantity: u16,
    pub reusable: bool,
    pub automatic: bool,
}

pub(crate) struct Consumable {
    pub definition: ConsumableDefinition,
    pub descriptor: i32,
    pub slot: u8,
    pub ready_at: Option<Instant>,
    pub quantity: u16,
}

impl Consumable {
    pub fn new(definition: ConsumableDefinition, descriptor: i32, slot: u8) -> Self {
        Self {
            definition,
            descriptor,
            slot,
            ready_at: None,
            quantity: definition.quantity,
        }
    }

    pub fn ready(&self) -> bool {
        self.ready_at.is_none() && self.quantity > 0
    }

    pub fn finish_cooldown_if_due(&mut self, now: Instant) -> bool {
        self.ready_at.take_if(|end| *end <= now).is_some()
    }

    pub(super) fn consume(&mut self, now: Instant) {
        if !self.definition.reusable {
            self.quantity = self.quantity.saturating_sub(1);
        }
        if self.quantity > 0 && self.definition.cooldown > 0 {
            self.ready_at = Some(now + Duration::from_secs(u64::from(self.definition.cooldown)));
        }
    }
}
