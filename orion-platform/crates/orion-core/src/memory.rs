//! Memory the guest asks the runtime for. Every block is its own region of
//! committed pages, counted against a budget the profile sets; a request that
//! would pass the budget is refused, never granted and reclaimed later.
//!
//! The module also answers the question every service asks before it touches
//! a pointer a guest handed it: is this range really readable (or writable)?

use std::collections::BTreeMap;
use std::ffi::c_void;

use orion_abi::MemStats;
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY,
    PAGE_GUARD, PAGE_NOACCESS, PAGE_PROTECTION_FLAGS, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY, VirtualAlloc, VirtualFree, VirtualQuery,
};

pub const PAGE: usize = 4096;
/// Windows hands out address space in 64 KiB steps.
pub const GRANULE: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum MemoryError {
    ZeroSize,
    OutOfBudget,
    System(i32),
    NotABlock,
}

pub struct MemoryManager {
    budget: u64,
    committed: u64,
    peak: u64,
    refused: u64,
    blocks: BTreeMap<usize, usize>,
}

fn round_up(size: usize, to: usize) -> Option<usize> {
    size.checked_add(to - 1).map(|s| s / to * to)
}

impl MemoryManager {
    pub fn new(budget_bytes: u64) -> Self {
        Self { budget: budget_bytes, committed: 0, peak: 0, refused: 0, blocks: BTreeMap::new() }
    }

    /// Commits a zeroed, page-aligned block of at least `size` bytes.
    pub fn alloc(&mut self, size: usize) -> Result<*mut u8, MemoryError> {
        if size == 0 {
            return Err(MemoryError::ZeroSize);
        }
        let Some(rounded) = round_up(size, PAGE) else {
            self.refused += 1;
            return Err(MemoryError::OutOfBudget);
        };
        if self.committed.saturating_add(rounded as u64) > self.budget {
            self.refused += 1;
            return Err(MemoryError::OutOfBudget);
        }
        // SAFETY: a fresh reservation; the system picks the address.
        let block = unsafe { VirtualAlloc(None, rounded, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        if block.is_null() {
            self.refused += 1;
            return Err(MemoryError::System(windows::core::Error::from_thread().code().0));
        }
        self.blocks.insert(block as usize, rounded);
        self.committed += rounded as u64;
        self.peak = self.peak.max(self.committed);
        Ok(block.cast())
    }

    /// Releases a block this manager handed out. Any other address is refused.
    pub fn free(&mut self, block: *mut u8) -> Result<(), MemoryError> {
        let size = self.blocks.remove(&(block as usize)).ok_or(MemoryError::NotABlock)?;
        // SAFETY: the address came from `alloc` and was not released since.
        unsafe { VirtualFree(block.cast(), 0, MEM_RELEASE) }.map_err(|e| MemoryError::System(e.code().0))?;
        self.committed -= size as u64;
        Ok(())
    }

    pub fn stats(&self) -> MemStats {
        MemStats {
            budget_bytes: self.budget,
            committed_bytes: self.committed,
            peak_bytes: self.peak,
            live_allocations: self.blocks.len() as u64,
            refused: self.refused,
        }
    }

    /// Releases everything still held; returns how many blocks the guest left.
    pub fn release_all(&mut self) -> usize {
        let blocks: Vec<usize> = self.blocks.keys().copied().collect();
        for block in &blocks {
            let _ = self.free(*block as *mut u8);
        }
        blocks.len()
    }
}

impl Drop for MemoryManager {
    fn drop(&mut self) {
        self.release_all();
    }
}

fn allows(protect: PAGE_PROTECTION_FLAGS, write: bool) -> bool {
    if protect.0 & (PAGE_GUARD.0 | PAGE_NOACCESS.0) != 0 {
        return false;
    }
    let base = PAGE_PROTECTION_FLAGS(protect.0 & 0xFF);
    let writable = [PAGE_READWRITE, PAGE_WRITECOPY, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY];
    let readable = [PAGE_READONLY, PAGE_EXECUTE_READ];
    writable.contains(&base) || (!write && readable.contains(&base))
}

/// Whether every byte of `len` bytes at `address` is committed and readable
/// (and writable, when `write`). An empty range at a non-null address passes.
pub fn range_is_accessible(address: *const u8, len: usize, write: bool) -> bool {
    if address.is_null() {
        return false;
    }
    let Some(end) = (address as usize).checked_add(len) else { return false };
    let mut at = address as usize;
    while at < end {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: the out value is a live local of the size passed.
        let got = unsafe { VirtualQuery(Some(at as *const c_void), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 || info.State != MEM_COMMIT || !allows(info.Protect, write) {
            return false;
        }
        at = (info.BaseAddress as usize).saturating_add(info.RegionSize);
    }
    true
}

/// The guest's bytes as a slice, or `None` when the range is not readable.
///
/// # Safety
/// The caller chooses the lifetime: the guest must not free the range while
/// the slice is alive. Services use it only for the length of one call.
pub unsafe fn guest_slice<'a>(address: *const u8, len: usize) -> Option<&'a [u8]> {
    if len == 0 {
        return Some(&[]);
    }
    // SAFETY: the range was just checked to be committed and readable.
    range_is_accessible(address, len, false).then(|| unsafe { std::slice::from_raw_parts(address, len) })
}

/// The guest's bytes as a writable slice, or `None`.
///
/// # Safety
/// As [`guest_slice`]; the guest must also not read the range concurrently.
pub unsafe fn guest_slice_mut<'a>(address: *mut u8, len: usize) -> Option<&'a mut [u8]> {
    if len == 0 {
        return Some(&mut []);
    }
    // SAFETY: the range was just checked to be committed and writable.
    range_is_accessible(address, len, true).then(|| unsafe { std::slice::from_raw_parts_mut(address, len) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_zeroed_counted_and_given_back() {
        let mut memory = MemoryManager::new(1 << 20);
        let block = memory.alloc(10_000).unwrap();
        // SAFETY: a block of at least 10 000 committed bytes.
        let bytes = unsafe { std::slice::from_raw_parts_mut(block, 10_000) };
        assert!(bytes.iter().all(|&b| b == 0));
        bytes[9_999] = 7;
        assert_eq!(memory.stats().committed_bytes, 12_288);
        assert_eq!(memory.free(block), Ok(()));
        assert_eq!(memory.free(block), Err(MemoryError::NotABlock));
        let stats = memory.stats();
        assert_eq!((stats.committed_bytes, stats.peak_bytes, stats.live_allocations), (0, 12_288, 0));
    }

    #[test]
    fn the_budget_is_a_wall() {
        let mut memory = MemoryManager::new(8 * PAGE as u64);
        let first = memory.alloc(6 * PAGE).unwrap();
        assert_eq!(memory.alloc(3 * PAGE), Err(MemoryError::OutOfBudget));
        assert_eq!(memory.alloc(usize::MAX), Err(MemoryError::OutOfBudget));
        assert_eq!(memory.alloc(0), Err(MemoryError::ZeroSize));
        assert!(memory.alloc(2 * PAGE).is_ok());
        assert_eq!(memory.stats().refused, 2);
        memory.free(first).unwrap();
        assert_eq!(memory.release_all(), 1);
    }

    #[test]
    fn pointers_are_judged_by_what_the_system_says() {
        let mut memory = MemoryManager::new(1 << 20);
        let block = memory.alloc(PAGE).unwrap();
        assert!(range_is_accessible(block, PAGE, true));
        assert!(!range_is_accessible(block, PAGE + 1, false) || range_is_accessible(block.wrapping_add(PAGE), 1, false));
        assert!(!range_is_accessible(std::ptr::null(), 1, false));
        assert!(!range_is_accessible(usize::MAX as *const u8, 16, false));
        let constant: &'static [u8] = b"read only";
        assert!(range_is_accessible(constant.as_ptr(), constant.len(), false));
        memory.free(block).unwrap();
        assert!(!range_is_accessible(block, 1, false));
    }
}
