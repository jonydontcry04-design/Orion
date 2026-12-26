//! Handles the guest holds for objects the runtime owns. A handle is a slot
//! number and a generation packed in 32 bits, so a handle that was closed is
//! refused even after its slot is reused. Zero is never a handle.

const SLOT_BITS: u32 = 20;
const SLOT_MASK: u32 = (1 << SLOT_BITS) - 1;
const MAX_GENERATION: u32 = (1 << (32 - SLOT_BITS)) - 1;

struct Slot<T> {
    generation: u32,
    value: Option<T>,
}

pub struct HandleTable<T> {
    slots: Vec<Slot<T>>,
    free: Vec<u32>,
    live: usize,
    limit: usize,
}

impl<T> HandleTable<T> {
    pub fn new(limit: usize) -> Self {
        Self { slots: Vec::new(), free: Vec::new(), live: 0, limit: limit.min(SLOT_MASK as usize) }
    }

    /// `None` when the table is full.
    pub fn insert(&mut self, value: T) -> Option<u32> {
        if self.live >= self.limit {
            return None;
        }
        let slot = match self.free.pop() {
            Some(slot) => slot,
            None => {
                self.slots.push(Slot { generation: 1, value: None });
                self.slots.len() as u32 - 1
            }
        };
        let entry = &mut self.slots[slot as usize];
        entry.value = Some(value);
        self.live += 1;
        Some(entry.generation << SLOT_BITS | (slot + 1))
    }

    fn slot_of(&self, handle: u32) -> Option<usize> {
        let slot = (handle & SLOT_MASK).checked_sub(1)? as usize;
        let entry = self.slots.get(slot)?;
        (entry.generation == handle >> SLOT_BITS && entry.value.is_some()).then_some(slot)
    }

    pub fn get(&self, handle: u32) -> Option<&T> {
        self.slots[self.slot_of(handle)?].value.as_ref()
    }

    pub fn get_mut(&mut self, handle: u32) -> Option<&mut T> {
        let slot = self.slot_of(handle)?;
        self.slots[slot].value.as_mut()
    }

    pub fn remove(&mut self, handle: u32) -> Option<T> {
        let slot = self.slot_of(handle)?;
        let entry = &mut self.slots[slot];
        let value = entry.value.take();
        self.live -= 1;
        // A slot whose generations are used up is retired, never reused.
        if entry.generation < MAX_GENERATION {
            entry.generation += 1;
            self.free.push(slot as u32);
        }
        value
    }

    pub fn len(&self) -> usize {
        self.live
    }

    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// Empties the table, giving back everything still open.
    pub fn drain(&mut self) -> Vec<T> {
        self.live = 0;
        self.free.clear();
        self.slots.drain(..).filter_map(|s| s.value).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_handle_is_refused_even_after_its_slot_is_reused() {
        let mut table = HandleTable::new(8);
        let first = table.insert("a").unwrap();
        assert_ne!(first, 0);
        assert_eq!(table.remove(first), Some("a"));
        let second = table.insert("b").unwrap();
        assert_ne!(first, second);
        assert_eq!(table.get(first), None);
        assert_eq!(table.get(second), Some(&"b"));
        assert_eq!(table.remove(first), None);
    }

    #[test]
    fn zero_and_garbage_are_not_handles_and_the_limit_holds() {
        let mut table = HandleTable::new(2);
        assert_eq!(table.get(0), None);
        assert_eq!(table.get(u32::MAX), None);
        let a = table.insert(1).unwrap();
        table.insert(2).unwrap();
        assert_eq!(table.insert(3), None);
        table.remove(a);
        assert!(table.insert(3).is_some());
        assert_eq!(table.len(), 2);
        assert_eq!(table.drain().len(), 2);
        assert!(table.is_empty());
    }
}
