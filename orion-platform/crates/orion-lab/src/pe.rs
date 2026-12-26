//! A reader for PE32+ images, written for Orion. It reads headers, sections
//! and the import table, checks every offset against the file, and never
//! executes or maps anything.

use crate::{Context, LabError, LabResult, Measurement};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub machine: u16,
    pub image_base: u64,
    pub entry_rva: u32,
    pub sections: Vec<Section>,
    pub imports: Vec<Import>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub rva: u32,
    pub virtual_size: u32,
    pub file_offset: u32,
    pub file_size: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    pub library: String,
    pub functions: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeError {
    Truncated,
    NotPe,
    NotPe32Plus,
    BadImportTable,
}

impl std::fmt::Display for PeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Truncated => "the file ends before a header it announces",
            Self::NotPe => "the file is not a PE image",
            Self::NotPe32Plus => "the image is not PE32+ (64-bit)",
            Self::BadImportTable => "the import table points outside the file",
        })
    }
}

pub const MACHINE_AMD64: u16 = 0x8664;
const MAX_IMPORTS: usize = 4096;
const MAX_THUNKS: u32 = 1 << 20;

fn bytes(data: &[u8], at: usize, len: usize) -> Result<&[u8], PeError> {
    at.checked_add(len).and_then(|end| data.get(at..end)).ok_or(PeError::Truncated)
}

fn u16_at(data: &[u8], at: usize) -> Result<u16, PeError> {
    Ok(u16::from_le_bytes(bytes(data, at, 2)?.try_into().expect("two bytes")))
}

fn u32_at(data: &[u8], at: usize) -> Result<u32, PeError> {
    Ok(u32::from_le_bytes(bytes(data, at, 4)?.try_into().expect("four bytes")))
}

fn u64_at(data: &[u8], at: usize) -> Result<u64, PeError> {
    Ok(u64::from_le_bytes(bytes(data, at, 8)?.try_into().expect("eight bytes")))
}

fn offset_of(sections: &[Section], rva: u32) -> Option<usize> {
    sections.iter().find_map(|s| {
        let within = rva.checked_sub(s.rva)?;
        (within < s.file_size).then(|| s.file_offset as usize + within as usize)
    })
}

fn text_at(data: &[u8], at: usize) -> Result<String, PeError> {
    let rest = data.get(at..).ok_or(PeError::BadImportTable)?;
    let end = rest.iter().take(260).position(|&b| b == 0).ok_or(PeError::BadImportTable)?;
    Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
}

pub fn parse(data: &[u8]) -> Result<Image, PeError> {
    if bytes(data, 0, 2)? != b"MZ" {
        return Err(PeError::NotPe);
    }
    let pe = u32_at(data, 0x3C)? as usize;
    if bytes(data, pe, 4)? != b"PE\0\0" {
        return Err(PeError::NotPe);
    }
    let coff = pe + 4;
    let machine = u16_at(data, coff)?;
    let section_count = u16_at(data, coff + 2)? as usize;
    let optional_size = u16_at(data, coff + 16)? as usize;
    let optional = coff + 20;
    if u16_at(data, optional)? != 0x20B {
        return Err(PeError::NotPe32Plus);
    }
    let entry_rva = u32_at(data, optional + 16)?;
    let image_base = u64_at(data, optional + 24)?;
    let directories = u32_at(data, optional + 108)?;

    let table = optional + optional_size;
    let mut sections = Vec::with_capacity(section_count);
    for i in 0..section_count {
        let at = table + i * 40;
        let name = bytes(data, at, 8)?;
        let end = name.iter().position(|&b| b == 0).unwrap_or(8);
        sections.push(Section {
            name: String::from_utf8_lossy(&name[..end]).into_owned(),
            virtual_size: u32_at(data, at + 8)?,
            rva: u32_at(data, at + 12)?,
            file_size: u32_at(data, at + 16)?,
            file_offset: u32_at(data, at + 20)?,
        });
    }

    let mut imports = Vec::new();
    let import_rva = if directories > 1 { u32_at(data, optional + 120)? } else { 0 };
    if import_rva != 0 {
        let mut at = offset_of(&sections, import_rva).ok_or(PeError::BadImportTable)?;
        loop {
            let lookup = u32_at(data, at)?;
            let name_rva = u32_at(data, at + 12)?;
            let first_thunk = u32_at(data, at + 16)?;
            if lookup == 0 && name_rva == 0 && first_thunk == 0 {
                break;
            }
            if imports.len() == MAX_IMPORTS {
                return Err(PeError::BadImportTable);
            }
            let library = text_at(data, offset_of(&sections, name_rva).ok_or(PeError::BadImportTable)?)?;
            let thunks = if lookup != 0 { lookup } else { first_thunk };
            let mut thunk = offset_of(&sections, thunks).ok_or(PeError::BadImportTable)?;
            let mut functions = 0;
            while u64_at(data, thunk).map_err(|_| PeError::BadImportTable)? != 0 {
                functions += 1;
                thunk += 8;
                if functions == MAX_THUNKS {
                    return Err(PeError::BadImportTable);
                }
            }
            imports.push(Import { library, functions });
            at += 20;
        }
    }
    Ok(Image { machine, image_base, entry_rva, sections, imports })
}

pub(crate) fn lab(_: &Context) -> LabResult {
    let path = std::env::current_exe().map_err(|e| LabError::failed("this program's path is not known", e))?;
    let data = std::fs::read(&path).map_err(|e| LabError::failed("this program's image could not be read", e))?;
    let started = std::time::Instant::now();
    let image = parse(&data).map_err(|e| LabError::failed("this program's image was refused", e))?;
    let seconds = started.elapsed().as_secs_f64();
    if cfg!(target_arch = "x86_64") && image.machine != MACHINE_AMD64 {
        return Err(LabError::Failed(format!("machine {:#x} read from an x86-64 program", image.machine)));
    }
    if !image.sections.iter().any(|s| s.name == ".text") || image.imports.is_empty() {
        return Err(LabError::Failed("a linked program has code and imports; none were read".into()));
    }
    let functions: u32 = image.imports.iter().map(|i| i.functions).sum();
    Ok(vec![
        Measurement::up("sections", image.sections.len() as f64, "count"),
        Measurement::up("imported_libraries", image.imports.len() as f64, "count"),
        Measurement::up("imported_functions", f64::from(functions), "count"),
        Measurement::down("parse_time", seconds * 1e6, "us"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_an_image_is_refused_by_name() {
        assert_eq!(parse(b""), Err(PeError::Truncated));
        assert_eq!(parse(b"ELF"), Err(PeError::NotPe));
        let mut stub = vec![0u8; 0x40];
        stub[..2].copy_from_slice(b"MZ");
        stub[0x3C] = 0x80;
        assert_eq!(parse(&stub), Err(PeError::Truncated));
    }

    #[cfg(windows)]
    #[test]
    fn this_test_program_reads_as_a_64_bit_image() {
        let data = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let image = parse(&data).unwrap();
        assert_eq!(image.machine, MACHINE_AMD64);
        assert!(image.sections.iter().any(|s| s.name == ".text"));
        assert!(image.imports.iter().any(|i| i.library.eq_ignore_ascii_case("kernel32.dll") && i.functions > 0));
    }

    #[cfg(windows)]
    #[test]
    fn no_cut_of_a_real_image_makes_the_reader_panic() {
        let data = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let head = data.len().min(4096);
        for cut in (0..head).step_by(7) {
            let _ = parse(&data[..cut]);
        }
        let mut damaged = data[..data.len().min(1 << 20)].to_vec();
        for at in (0..damaged.len().min(2048)).step_by(3) {
            damaged[at] ^= 0xFF;
            let _ = parse(&damaged);
            damaged[at] ^= 0xFF;
        }
    }
}
