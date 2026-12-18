//! Values addressed by generational keys: a slot index and the generation of the value
//! in it, so that a key to a removed value never reaches the value that took its slot.

/// The place of a value: its slot, and the generation of the value in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SlotKey {
    index: u32,
    generation: u32,
}

impl SlotKey {
    pub(super) fn diagnostic_id(self) -> i64 {
        // Keep the value in the signed integer range used by OTLP.
        (i64::from(self.generation & i32::MAX as u32) << 32) | i64::from(self.index)
    }
}

/// See the module documentation.
#[derive(Debug)]
pub struct Slots<T> {
    slots: Vec<Slot<T>>,
    /// The slots without a value, to take before growing.
    free: Vec<u32>,
}

#[derive(Debug)]
struct Slot<T> {
    generation: u32,
    value: Option<T>,
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
        }
    }
}

impl<T> Slots<T> {
    /// Insert a value, returning its key.
    pub fn insert(&mut self, value: T) -> SlotKey {
        match self.free.pop() {
            Some(index) => {
                let slot = &mut self.slots[index as usize];
                slot.generation = slot.generation.wrapping_add(1);
                slot.value = Some(value);
                SlotKey {
                    index,
                    generation: slot.generation,
                }
            }
            None => {
                self.slots.push(Slot {
                    generation: 0,
                    value: Some(value),
                });
                SlotKey {
                    index: (self.slots.len() - 1) as u32,
                    generation: 0,
                }
            }
        }
    }

    pub fn get(&self, key: SlotKey) -> Option<&T> {
        self.slots
            .get(key.index as usize)
            .filter(|slot| slot.generation == key.generation)
            .and_then(|slot| slot.value.as_ref())
    }

    pub fn get_mut(&mut self, key: SlotKey) -> Option<&mut T> {
        self.slots
            .get_mut(key.index as usize)
            .filter(|slot| slot.generation == key.generation)
            .and_then(|slot| slot.value.as_mut())
    }

    pub fn remove(&mut self, key: SlotKey) -> Option<T> {
        let slot = self
            .slots
            .get_mut(key.index as usize)
            .filter(|slot| slot.generation == key.generation)?;
        let value = slot.value.take()?;
        self.free.push(key.index);
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn a_removed_value_is_not_reached_through_its_slot() {
        let mut allocator = Actor::named("Allocator").who_can(Slots::default());
        let a = allocator.attempts_to(|slots| slots.insert("a"));
        assert_eq!(allocator.attempts_to(|slots| slots.remove(a)), Some("a"));
        let b = allocator.attempts_to(|slots| slots.insert("b"));
        assert_eq!(a.index, b.index, "the slot is reused");
        assert_eq!(allocator.asks(|slots| slots.get(a)), None);
        assert_eq!(allocator.asks(|slots| slots.get(b)), Some(&"b"));
    }
}
