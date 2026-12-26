//! The Orion module loader. It maps a guest's PE32+ image into memory of its
//! own, applies base relocations, binds every import to a runtime service by
//! name, sets each section's protection and hands back the module's exports.
//!
//! It never asks the operating system to load the image, so nothing in it
//! runs before the runtime decides to call it, and it refuses what it does
//! not implement instead of guessing: imports from any library but the Orion
//! ABI, imports by ordinal, thread-local storage, forwarded exports,
//! relocation types other than 64-bit absolute, and sections that are both
//! writable and executable.

use std::ffi::c_void;

use orion_abi::IMPORT_LIBRARY;
use serde::Serialize;
use windows::Win32::System::Diagnostics::Debug::{FlushInstructionCache, IMAGE_RUNTIME_FUNCTION_ENTRY, RtlAddFunctionTable, RtlDeleteFunctionTable};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_PROTECTION_FLAGS, PAGE_READONLY, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect,
};
use windows::Win32::System::Threading::GetCurrentProcess;

const MACHINE_AMD64: u16 = 0x8664;
const MAX_IMAGE: usize = 1 << 30;
const MAX_SECTIONS: usize = 96;
const MAX_SYMBOLS: usize = 1 << 16;
const SCN_EXECUTE: u32 = 0x2000_0000;
const SCN_READ: u32 = 0x4000_0000;
const SCN_WRITE: u32 = 0x8000_0000;
const DIR_EXPORT: usize = 0;
const DIR_IMPORT: usize = 1;
const DIR_EXCEPTION: usize = 3;
const DIR_RELOC: usize = 5;
const DIR_TLS: usize = 9;
const DIR_DELAY_IMPORT: usize = 13;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    Truncated,
    NotPe,
    WrongMachine(u16),
    NotPe32Plus,
    BadHeader(&'static str),
    TooLarge(usize),
    SectionOutOfImage(String),
    WritableAndExecutable(String),
    NotRelocatable,
    BadRelocation(u16),
    Malformed(&'static str),
    ThreadLocalStorage,
    DelayImports,
    ForeignImport(String),
    ImportByOrdinal(String),
    UnknownServices(Vec<String>),
    ForwardedExport(String),
    System(&'static str, i32),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Truncated => f.write_str("the file ends before a header it announces"),
            Self::NotPe => f.write_str("the file is not a PE image"),
            Self::WrongMachine(m) => write!(f, "the image is for machine {m:#06x}, not x86-64"),
            Self::NotPe32Plus => f.write_str("the image is not PE32+ (64-bit)"),
            Self::BadHeader(what) => write!(f, "the header is not usable: {what}"),
            Self::TooLarge(size) => write!(f, "the image asks for {size} bytes, more than the loader maps"),
            Self::SectionOutOfImage(name) => write!(f, "section {name} lies outside the image or the file"),
            Self::WritableAndExecutable(name) => write!(f, "section {name} is both writable and executable"),
            Self::NotRelocatable => f.write_str("the image has no relocations and cannot be placed where it was mapped"),
            Self::BadRelocation(kind) => write!(f, "relocation type {kind} is not supported"),
            Self::Malformed(what) => write!(f, "the {what} points outside the image"),
            Self::ThreadLocalStorage => f.write_str("the image uses static thread-local storage, which the loader does not provide"),
            Self::DelayImports => f.write_str("the image uses delay-loaded imports, which the loader does not provide"),
            Self::ForeignImport(library) => write!(f, "the image imports from {library}; a guest may import only from {IMPORT_LIBRARY}"),
            Self::ImportByOrdinal(library) => write!(f, "the image imports from {library} by ordinal; services are bound by name"),
            Self::UnknownServices(names) => write!(f, "the image needs services this runtime does not have: {}", names.join(", ")),
            Self::ForwardedExport(name) => write!(f, "export {name} is forwarded to another module"),
            Self::System(what, code) => write!(f, "{what} failed: {code:#010x}"),
        }
    }
}

impl std::error::Error for LoadError {}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct SectionReport {
    pub name: String,
    pub rva: u32,
    pub size: u32,
    pub protection: &'static str,
}

/// What the loader did, for the run report.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct ModuleReport {
    pub name: String,
    pub file_bytes: u64,
    pub image_bytes: u64,
    pub preferred_base: u64,
    pub base: u64,
    pub sections: Vec<SectionReport>,
    pub relocations_applied: u64,
    pub services_bound: Vec<String>,
    pub exports: Vec<String>,
    pub unwind_entries: u32,
    pub load_us: f64,
}

pub struct Module {
    base: *mut u8,
    size: usize,
    exports: Vec<(String, u32)>,
    function_table: Option<*const IMAGE_RUNTIME_FUNCTION_ENTRY>,
    report: ModuleReport,
}

// SAFETY: the mapping is owned by the module and released only on drop; the
// raw pointers are addresses, not borrowed data.
unsafe impl Send for Module {}
// SAFETY: every method takes `&self` and only reads.
unsafe impl Sync for Module {}

/// A bounds-checked view of the mapped image.
struct View<'a>(&'a mut [u8]);

impl View<'_> {
    fn bytes(&self, rva: u32, len: usize, what: &'static str) -> Result<&[u8], LoadError> {
        (rva as usize).checked_add(len).and_then(|end| self.0.get(rva as usize..end)).ok_or(LoadError::Malformed(what))
    }
    fn u16(&self, rva: u32, what: &'static str) -> Result<u16, LoadError> {
        Ok(u16::from_le_bytes(self.bytes(rva, 2, what)?.try_into().expect("two bytes")))
    }
    fn u32(&self, rva: u32, what: &'static str) -> Result<u32, LoadError> {
        Ok(u32::from_le_bytes(self.bytes(rva, 4, what)?.try_into().expect("four bytes")))
    }
    fn u64(&self, rva: u32, what: &'static str) -> Result<u64, LoadError> {
        Ok(u64::from_le_bytes(self.bytes(rva, 8, what)?.try_into().expect("eight bytes")))
    }
    fn put_u64(&mut self, rva: u32, value: u64, what: &'static str) -> Result<(), LoadError> {
        let at = rva as usize;
        at.checked_add(8).and_then(|end| self.0.get_mut(at..end)).ok_or(LoadError::Malformed(what))?.copy_from_slice(&value.to_le_bytes());
        Ok(())
    }
    fn text(&self, rva: u32, what: &'static str) -> Result<String, LoadError> {
        let rest = self.0.get(rva as usize..).ok_or(LoadError::Malformed(what))?;
        let end = rest.iter().take(512).position(|&b| b == 0).ok_or(LoadError::Malformed(what))?;
        std::str::from_utf8(&rest[..end]).map(str::to_owned).map_err(|_| LoadError::Malformed(what))
    }
}

fn add(rva: u32, offset: u32, what: &'static str) -> Result<u32, LoadError> {
    rva.checked_add(offset).ok_or(LoadError::Malformed(what))
}

fn file_u16(data: &[u8], at: usize) -> Result<u16, LoadError> {
    at.checked_add(2).and_then(|end| data.get(at..end)).map(|b| u16::from_le_bytes(b.try_into().expect("two bytes"))).ok_or(LoadError::Truncated)
}
fn file_u32(data: &[u8], at: usize) -> Result<u32, LoadError> {
    at.checked_add(4).and_then(|end| data.get(at..end)).map(|b| u32::from_le_bytes(b.try_into().expect("four bytes"))).ok_or(LoadError::Truncated)
}
fn file_u64(data: &[u8], at: usize) -> Result<u64, LoadError> {
    at.checked_add(8).and_then(|end| data.get(at..end)).map(|b| u64::from_le_bytes(b.try_into().expect("eight bytes"))).ok_or(LoadError::Truncated)
}

struct Section {
    name: String,
    rva: u32,
    virtual_size: u32,
    file_offset: u32,
    file_size: u32,
    characteristics: u32,
}

struct Headers {
    image_base: u64,
    image_size: usize,
    headers_size: usize,
    directories: Vec<(u32, u32)>,
    sections: Vec<Section>,
}

fn headers(data: &[u8]) -> Result<Headers, LoadError> {
    if data.get(..2).ok_or(LoadError::Truncated)? != b"MZ" {
        return Err(LoadError::NotPe);
    }
    let pe = file_u32(data, 0x3C)? as usize;
    if data.get(pe..pe.saturating_add(4)).ok_or(LoadError::Truncated)? != b"PE\0\0" {
        return Err(LoadError::NotPe);
    }
    let coff = pe + 4;
    let machine = file_u16(data, coff)?;
    if machine != MACHINE_AMD64 {
        return Err(LoadError::WrongMachine(machine));
    }
    let section_count = file_u16(data, coff + 2)? as usize;
    let optional_size = file_u16(data, coff + 16)? as usize;
    let optional = coff + 20;
    if file_u16(data, optional)? != 0x20B {
        return Err(LoadError::NotPe32Plus);
    }
    let image_base = file_u64(data, optional + 24)?;
    let section_alignment = file_u32(data, optional + 32)?;
    let image_size = file_u32(data, optional + 56)? as usize;
    let headers_size = file_u32(data, optional + 60)? as usize;
    let directory_count = (file_u32(data, optional + 108)? as usize).min(16);
    if section_alignment < 4096 || !section_alignment.is_power_of_two() {
        return Err(LoadError::BadHeader("section alignment is not a power of two of at least one page"));
    }
    if image_size == 0 || !image_size.is_multiple_of(4096) {
        return Err(LoadError::BadHeader("image size is not a whole number of pages"));
    }
    if image_size > MAX_IMAGE {
        return Err(LoadError::TooLarge(image_size));
    }
    if section_count == 0 || section_count > MAX_SECTIONS {
        return Err(LoadError::BadHeader("section count"));
    }
    if headers_size > image_size.min(data.len()) || 112 + directory_count * 8 > optional_size {
        return Err(LoadError::BadHeader("header size"));
    }
    let directories = (0..directory_count)
        .map(|i| Ok((file_u32(data, optional + 112 + i * 8)?, file_u32(data, optional + 116 + i * 8)?)))
        .collect::<Result<Vec<_>, LoadError>>()?;

    let table = optional + optional_size;
    let mut sections = Vec::with_capacity(section_count);
    for i in 0..section_count {
        let at = table + i * 40;
        let raw = data.get(at..at + 8).ok_or(LoadError::Truncated)?;
        let end = raw.iter().position(|&b| b == 0).unwrap_or(8);
        let section = Section {
            name: String::from_utf8_lossy(&raw[..end]).into_owned(),
            virtual_size: file_u32(data, at + 8)?,
            rva: file_u32(data, at + 12)?,
            file_size: file_u32(data, at + 16)?,
            file_offset: file_u32(data, at + 20)?,
            characteristics: file_u32(data, at + 36)?,
        };
        let span = section.virtual_size.max(section.file_size) as usize;
        let in_image = (section.rva as usize).is_multiple_of(4096) && (section.rva as usize).checked_add(span).is_some_and(|end| end <= image_size);
        let in_file = section.file_size == 0 || (section.file_offset as usize).checked_add(section.file_size as usize).is_some_and(|end| end <= data.len());
        if !in_image || !in_file || (section.rva as usize) < headers_size {
            return Err(LoadError::SectionOutOfImage(section.name));
        }
        if section.characteristics & SCN_WRITE != 0 && section.characteristics & SCN_EXECUTE != 0 {
            return Err(LoadError::WritableAndExecutable(section.name));
        }
        sections.push(section);
    }
    Ok(Headers { image_base, image_size, headers_size, directories, sections })
}

/// Releases the mapping unless the load completes.
struct Mapping {
    base: *mut u8,
    keep: bool,
}

impl Drop for Mapping {
    fn drop(&mut self) {
        if !self.keep {
            // SAFETY: the reservation was made by `load` and nothing refers to it.
            let _ = unsafe { VirtualFree(self.base.cast(), 0, MEM_RELEASE) };
        }
    }
}

fn system(what: &'static str) -> impl Fn(windows::core::Error) -> LoadError {
    move |e| LoadError::System(what, e.code().0)
}

/// Maps `data` and binds it. `resolve` is asked for each imported service by
/// name and answers with the address of its implementation.
pub fn load(data: &[u8], name: &str, resolve: &dyn Fn(&str) -> Option<usize>) -> Result<Module, LoadError> {
    let started = std::time::Instant::now();
    let head = headers(data)?;
    let directory = |index: usize| head.directories.get(index).copied().filter(|&(rva, size)| rva != 0 && size != 0);
    if directory(DIR_TLS).is_some() {
        return Err(LoadError::ThreadLocalStorage);
    }
    if directory(DIR_DELAY_IMPORT).is_some() {
        return Err(LoadError::DelayImports);
    }

    // SAFETY: a fresh reservation of the image's size.
    let base = unsafe { VirtualAlloc(None, head.image_size, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as *mut u8;
    if base.is_null() {
        return Err(LoadError::System("reserving the image", windows::core::Error::from_thread().code().0));
    }
    let mut mapping = Mapping { base, keep: false };
    // SAFETY: `image_size` committed, zeroed, writable bytes that only this
    // function refers to until it returns.
    let mut view = View(unsafe { std::slice::from_raw_parts_mut(base, head.image_size) });

    view.0[..head.headers_size].copy_from_slice(&data[..head.headers_size]);
    for section in &head.sections {
        let len = section.file_size as usize;
        let from = section.file_offset as usize;
        view.0[section.rva as usize..section.rva as usize + len].copy_from_slice(&data[from..from + len]);
    }

    // Base relocations.
    let delta = (base as u64).wrapping_sub(head.image_base);
    let mut relocations_applied = 0u64;
    match directory(DIR_RELOC) {
        None if delta != 0 => return Err(LoadError::NotRelocatable),
        None => {}
        Some((rva, size)) => {
            const T: &str = "relocation table";
            let end = add(rva, size, T)?;
            let mut at = rva;
            while at.checked_add(8).is_some_and(|next| next <= end) {
                let page = view.u32(at, T)?;
                let block = view.u32(at + 4, T)?;
                if block < 8 || block % 2 != 0 || at.checked_add(block).is_none_or(|next| next > end) {
                    return Err(LoadError::Malformed(T));
                }
                for entry in 0..(block - 8) / 2 {
                    let word = view.u16(at + 8 + entry * 2, T)?;
                    match word >> 12 {
                        0 => {}
                        10 => {
                            let target = add(page, u32::from(word & 0xFFF), "relocation target")?;
                            let value = view.u64(target, "relocation target")?;
                            view.put_u64(target, value.wrapping_add(delta), "relocation target")?;
                            relocations_applied += 1;
                        }
                        kind => return Err(LoadError::BadRelocation(kind)),
                    }
                }
                at += block;
            }
        }
    }

    // Imports: only from the Orion ABI, only by name.
    let mut services_bound = Vec::new();
    let mut unknown = Vec::new();
    if let Some((rva, _)) = directory(DIR_IMPORT) {
        const T: &str = "import table";
        let mut at = rva;
        loop {
            let lookup = view.u32(at, T)?;
            let name_rva = view.u32(add(at, 12, T)?, T)?;
            let first_thunk = view.u32(add(at, 16, T)?, T)?;
            if lookup == 0 && name_rva == 0 && first_thunk == 0 {
                break;
            }
            let library = view.text(name_rva, "import library name")?;
            if !library.eq_ignore_ascii_case(IMPORT_LIBRARY) {
                return Err(LoadError::ForeignImport(library));
            }
            let names = if lookup != 0 { lookup } else { first_thunk };
            for index in 0u32.. {
                if services_bound.len() + unknown.len() > MAX_SYMBOLS {
                    return Err(LoadError::Malformed(T));
                }
                let offset = index.checked_mul(8).ok_or(LoadError::Malformed(T))?;
                let thunk = view.u64(add(names, offset, T)?, "import names")?;
                if thunk == 0 {
                    break;
                }
                if thunk >> 63 != 0 {
                    return Err(LoadError::ImportByOrdinal(library));
                }
                let hint_name = u32::try_from(thunk).map_err(|_| LoadError::Malformed("import name"))?;
                let symbol = view.text(add(hint_name, 2, "import name")?, "import name")?;
                match resolve(&symbol) {
                    Some(address) => {
                        view.put_u64(add(first_thunk, offset, T)?, address as u64, "import address table")?;
                        services_bound.push(symbol);
                    }
                    None => unknown.push(symbol),
                }
            }
            at = add(at, 20, T)?;
        }
    }
    if !unknown.is_empty() {
        unknown.sort();
        unknown.dedup();
        return Err(LoadError::UnknownServices(unknown));
    }

    // Exports by name.
    let mut exports = Vec::new();
    if let Some((rva, size)) = directory(DIR_EXPORT) {
        const T: &str = "export table";
        let functions = view.u32(add(rva, 20, T)?, T)?;
        let names = view.u32(add(rva, 24, T)?, T)?;
        let function_table = view.u32(add(rva, 28, T)?, T)?;
        let name_table = view.u32(add(rva, 32, T)?, T)?;
        let ordinal_table = view.u32(add(rva, 36, T)?, T)?;
        if names as usize > MAX_SYMBOLS || functions as usize > MAX_SYMBOLS {
            return Err(LoadError::Malformed(T));
        }
        for index in 0..names {
            let symbol = view.text(view.u32(add(name_table, index * 4, T)?, "export names")?, "export name")?;
            let ordinal = u32::from(view.u16(add(ordinal_table, index * 2, T)?, "export ordinals")?);
            if ordinal >= functions {
                return Err(LoadError::Malformed("export ordinal"));
            }
            let target = view.u32(add(function_table, ordinal * 4, T)?, "export addresses")?;
            if target >= rva && target - rva < size {
                return Err(LoadError::ForwardedExport(symbol));
            }
            if target as usize >= head.image_size {
                return Err(LoadError::Malformed("export address"));
            }
            exports.push((symbol, target));
        }
    }

    // Protections, least privilege first: headers and everything not named by
    // a section become read-only.
    let mut old = PAGE_PROTECTION_FLAGS(0);
    // SAFETY: the range is this function's own mapping.
    unsafe { VirtualProtect(base.cast(), head.image_size, PAGE_READONLY, &mut old) }.map_err(system("protecting the image"))?;
    let mut sections = Vec::new();
    for section in &head.sections {
        let size = section.virtual_size.max(section.file_size);
        if size == 0 {
            continue;
        }
        let (protection, label) = match (section.characteristics & SCN_EXECUTE != 0, section.characteristics & SCN_WRITE != 0) {
            (true, _) => (PAGE_EXECUTE_READ, "execute+read"),
            (false, true) => (PAGE_READWRITE, "read+write"),
            (false, false) => (PAGE_READONLY, if section.characteristics & SCN_READ != 0 { "read" } else { "read (asked for none)" }),
        };
        // SAFETY: the section was checked to lie inside the mapping.
        unsafe { VirtualProtect(base.add(section.rva as usize).cast(), size as usize, protection, &mut old) }.map_err(system("protecting a section"))?;
        sections.push(SectionReport { name: section.name.clone(), rva: section.rva, size, protection: label });
    }
    // SAFETY: flushing this process's view of code just written.
    unsafe { FlushInstructionCache(GetCurrentProcess(), Some(base as *const c_void), head.image_size) }.map_err(system("flushing the instruction cache"))?;

    // Unwind data, so exceptions and stack walks through guest frames work.
    let mut function_table = None;
    let mut unwind_entries = 0;
    if let Some((rva, size)) = directory(DIR_EXCEPTION) {
        let count = size as usize / size_of::<IMAGE_RUNTIME_FUNCTION_ENTRY>();
        if count > 0 && (rva as usize).checked_add(count * size_of::<IMAGE_RUNTIME_FUNCTION_ENTRY>()).is_some_and(|end| end <= head.image_size) && rva % 4 == 0 {
            // SAFETY: the table lies inside the mapping, is aligned, and lives
            // until the module is dropped, which removes it first.
            let table = unsafe { std::slice::from_raw_parts(base.add(rva as usize) as *const IMAGE_RUNTIME_FUNCTION_ENTRY, count) };
            // SAFETY: as above.
            if unsafe { RtlAddFunctionTable(table, base as u64) } {
                function_table = Some(table.as_ptr());
                unwind_entries = count as u32;
            }
        }
    }

    mapping.keep = true;
    services_bound.sort();
    let report = ModuleReport {
        name: name.to_owned(),
        file_bytes: data.len() as u64,
        image_bytes: head.image_size as u64,
        preferred_base: head.image_base,
        base: base as u64,
        sections,
        relocations_applied,
        services_bound,
        exports: exports.iter().map(|(n, _)| n.clone()).collect(),
        unwind_entries,
        load_us: started.elapsed().as_secs_f64() * 1e6,
    };
    Ok(Module { base, size: head.image_size, exports, function_table, report })
}

impl Module {
    pub fn base(&self) -> usize {
        self.base as usize
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn contains(&self, address: usize) -> bool {
        address.wrapping_sub(self.base as usize) < self.size
    }

    /// The address of an exported symbol.
    pub fn export(&self, name: &str) -> Option<usize> {
        self.exports.iter().find(|(n, _)| n == name).map(|(_, rva)| self.base as usize + *rva as usize)
    }

    pub fn report(&self) -> &ModuleReport {
        &self.report
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: the table and the mapping were made by `load` for this module.
        unsafe {
            if let Some(table) = self.function_table {
                RtlDeleteFunctionTable(table);
            }
            let _ = VirtualFree(self.base.cast(), 0, MEM_RELEASE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x1_4000_0000;

    fn put(image: &mut [u8], at: usize, bytes: &[u8]) {
        image[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// A minimal image built by hand: one executable section whose code calls
    /// one imported service and returns its result, one export, one relocation.
    fn tiny_image(library: &str) -> Vec<u8> {
        let mut image = vec![0u8; 0x400];
        put(&mut image, 0, b"MZ");
        put(&mut image, 0x3C, &0x40u32.to_le_bytes());
        put(&mut image, 0x40, b"PE\0\0");
        put(&mut image, 0x44, &MACHINE_AMD64.to_le_bytes());
        put(&mut image, 0x46, &1u16.to_le_bytes()); // sections
        put(&mut image, 0x54, &240u16.to_le_bytes()); // optional header size
        put(&mut image, 0x56, &0x2022u16.to_le_bytes());
        let optional = 0x58;
        put(&mut image, optional, &0x20Bu16.to_le_bytes());
        put(&mut image, optional + 24, &BASE.to_le_bytes());
        put(&mut image, optional + 32, &0x1000u32.to_le_bytes());
        put(&mut image, optional + 36, &0x200u32.to_le_bytes());
        put(&mut image, optional + 56, &0x2000u32.to_le_bytes()); // image size
        put(&mut image, optional + 60, &0x200u32.to_le_bytes()); // headers size
        put(&mut image, optional + 108, &16u32.to_le_bytes());
        let directory = |image: &mut [u8], index: usize, rva: u32, size: u32| {
            put(image, optional + 112 + index * 8, &rva.to_le_bytes());
            put(image, optional + 116 + index * 8, &size.to_le_bytes());
        };
        directory(&mut image, DIR_EXPORT, 0x10C0, 40);
        directory(&mut image, DIR_IMPORT, 0x1040, 40);
        directory(&mut image, DIR_RELOC, 0x1140, 12);
        let section = 0x148;
        put(&mut image, section, b".text");
        put(&mut image, section + 8, &0x200u32.to_le_bytes());
        put(&mut image, section + 12, &0x1000u32.to_le_bytes());
        put(&mut image, section + 16, &0x200u32.to_le_bytes());
        put(&mut image, section + 20, &0x200u32.to_le_bytes());
        put(&mut image, section + 36, &(SCN_EXECUTE | SCN_READ | 0x20).to_le_bytes());

        let s = 0x200; // file offset of rva 0x1000
        // sub rsp, 0x28; call [rip + 0x16]; add rsp, 0x28; ret
        put(&mut image, s, &[0x48, 0x83, 0xEC, 0x28, 0xFF, 0x15, 0x16, 0, 0, 0, 0x48, 0x83, 0xC4, 0x28, 0xC3]);
        put(&mut image, s + 0x20, &0x1080u64.to_le_bytes()); // import address table
        put(&mut image, s + 0x30, &0x1080u64.to_le_bytes()); // import name table
        put(&mut image, s + 0x40, &0x1030u32.to_le_bytes());
        put(&mut image, s + 0x4C, &0x10A0u32.to_le_bytes());
        put(&mut image, s + 0x50, &0x1020u32.to_le_bytes());
        put(&mut image, s + 0x82, b"orion_time_ns\0");
        put(&mut image, s + 0xA0, library.as_bytes());
        put(&mut image, s + 0xC0 + 16, &1u32.to_le_bytes()); // ordinal base
        put(&mut image, s + 0xC0 + 20, &1u32.to_le_bytes()); // functions
        put(&mut image, s + 0xC0 + 24, &1u32.to_le_bytes()); // names
        put(&mut image, s + 0xC0 + 28, &0x10F0u32.to_le_bytes());
        put(&mut image, s + 0xC0 + 32, &0x10F4u32.to_le_bytes());
        put(&mut image, s + 0xC0 + 36, &0x10F8u32.to_le_bytes());
        put(&mut image, s + 0xF0, &0x1000u32.to_le_bytes());
        put(&mut image, s + 0xF4, &0x1100u32.to_le_bytes());
        put(&mut image, s + 0x100, b"orion_main\0");
        put(&mut image, s + 0x120, &(BASE + 0x1000).to_le_bytes()); // relocated slot
        put(&mut image, s + 0x140, &0x1000u32.to_le_bytes());
        put(&mut image, s + 0x144, &12u32.to_le_bytes());
        put(&mut image, s + 0x148, &((10u16 << 12) | 0x120).to_le_bytes());
        image
    }

    extern "C" fn seven() -> u64 {
        7
    }

    fn only_time(name: &str) -> Option<usize> {
        (name == "orion_time_ns").then_some(seven as *const () as usize)
    }

    #[test]
    fn a_hand_built_image_is_mapped_bound_relocated_and_runs() {
        let module = load(&tiny_image("orion_abi.dll"), "tiny", &only_time).unwrap();
        let report = module.report();
        assert_eq!(report.services_bound, ["orion_time_ns"]);
        assert_eq!((report.relocations_applied, report.sections.len()), (1, 1));
        assert_eq!(report.sections[0].protection, "execute+read");
        // SAFETY: a mapped, readable slot inside the module.
        let slot = unsafe { *((module.base() + 0x1120) as *const u64) };
        assert_eq!(slot, module.base() as u64 + 0x1000, "the relocated slot follows the module");
        let entry = module.export("orion_main").unwrap();
        assert!(module.contains(entry) && !module.contains(module.base() + module.size()));
        // SAFETY: the export is code written above with the C convention.
        let main: extern "C" fn() -> u64 = unsafe { std::mem::transmute(entry) };
        assert_eq!(main(), 7, "guest code ran and called the bound service");
        assert_eq!(module.export("missing"), None);
    }

    #[test]
    fn what_the_loader_does_not_implement_is_refused_by_name() {
        let good = tiny_image("orion_abi.dll");
        assert_eq!(load(&tiny_image("kernel32.dll"), "x", &only_time).err(), Some(LoadError::ForeignImport("kernel32.dll".into())));
        assert_eq!(load(&good, "x", &|_| None).err(), Some(LoadError::UnknownServices(vec!["orion_time_ns".into()])));

        let mut writable_code = good.clone();
        put(&mut writable_code, 0x148 + 36, &(SCN_EXECUTE | SCN_READ | SCN_WRITE).to_le_bytes());
        assert_eq!(load(&writable_code, "x", &only_time).err(), Some(LoadError::WritableAndExecutable(".text".into())));

        let mut tls = good.clone();
        put(&mut tls, 0x58 + 112 + DIR_TLS * 8, &0x1000u32.to_le_bytes());
        put(&mut tls, 0x58 + 116 + DIR_TLS * 8, &40u32.to_le_bytes());
        assert_eq!(load(&tls, "x", &only_time).err(), Some(LoadError::ThreadLocalStorage));

        let mut by_ordinal = good.clone();
        put(&mut by_ordinal, 0x200 + 0x30, &(1u64 << 63 | 5).to_le_bytes());
        assert_eq!(load(&by_ordinal, "x", &only_time).err(), Some(LoadError::ImportByOrdinal("orion_abi.dll".into())));

        let mut bad_relocation = good.clone();
        put(&mut bad_relocation, 0x200 + 0x148, &((3u16 << 12) | 0x120).to_le_bytes());
        assert_eq!(load(&bad_relocation, "x", &only_time).err(), Some(LoadError::BadRelocation(3)));

        let mut other_machine = good.clone();
        put(&mut other_machine, 0x44, &0xAA64u16.to_le_bytes());
        assert_eq!(load(&other_machine, "x", &only_time).err(), Some(LoadError::WrongMachine(0xAA64)));
        assert_eq!(load(b"not an image", "x", &only_time).err(), Some(LoadError::NotPe));
    }

    #[test]
    fn no_damage_to_an_image_makes_the_loader_panic_or_run_it() {
        let good = tiny_image("orion_abi.dll");
        for cut in 0..good.len() {
            let _ = load(&good[..cut], "cut", &only_time);
        }
        // Every byte of the headers and tables, flipped three ways. A load
        // that still succeeds is dropped without being called.
        let mut damaged = good.clone();
        for at in (0..0x200).chain(0x220..0x350) {
            for mask in [0xFF, 0x80, 0x01] {
                damaged[at] ^= mask;
                let _ = load(&damaged, "damaged", &only_time);
                damaged[at] ^= mask;
            }
        }
        assert_eq!(damaged, good);
    }

    #[test]
    fn this_test_program_is_not_a_guest() {
        let data = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert!(load(&data, "self", &only_time).is_err(), "a host program imports from the system and must be refused");
    }
}
