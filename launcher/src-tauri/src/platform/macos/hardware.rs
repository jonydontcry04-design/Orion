//! The Mac itself. Every figure comes from the system or stays empty.
use super::facts::{Graphics, Mac, graphics};
use crate::hardware::{AdditionalAdapter, Hardware};
use std::{ffi::CString, process::Command, sync::OnceLock};

pub(crate) fn sysctl_text(name: &str) -> Option<String> {
    let bytes = sysctl(name)?;
    let text = String::from_utf8(bytes).ok()?;
    Some(text.trim_end_matches('\0').to_owned()).filter(|text| !text.is_empty())
}

pub(crate) fn sysctl_number(name: &str) -> Option<u64> {
    // The kernel answers with 4 or 8 bytes, depending on the name.
    match *sysctl(name)?.as_slice() {
        [a, b, c, d] => Some(u32::from_ne_bytes([a, b, c, d]).into()),
        [a, b, c, d, e, f, g, h] => Some(u64::from_ne_bytes([a, b, c, d, e, f, g, h])),
        _ => None,
    }
}

fn sysctl(name: &str) -> Option<Vec<u8>> {
    let name = CString::new(name).ok()?;
    let mut size = 0;
    // SAFETY: a live C string. The first call only asks for the size, and the
    // second one fills a buffer of that size and says how much it wrote.
    unsafe {
        let null = std::ptr::null_mut();
        if libc::sysctlbyname(name.as_ptr(), null, &mut size, null, 0) != 0 {
            return None;
        }
        let mut bytes = vec![0u8; size];
        if libc::sysctlbyname(name.as_ptr(), bytes.as_mut_ptr().cast(), &mut size, null, 0) != 0 {
            return None;
        }
        bytes.truncate(size);
        Some(bytes)
    }
}

pub(super) fn mac() -> &'static Mac {
    static MAC: OnceLock<Mac> = OnceLock::new();
    MAC.get_or_init(|| {
        // Answers 1 on Apple silicon even inside a translated process.
        let apple_silicon = sysctl_number("hw.optional.arm64") == Some(1);
        Mac {
            chip: sysctl_text("machdep.cpu.brand_string").unwrap_or_default(),
            apple_silicon,
            version: sysctl_text("kern.osproductversion").unwrap_or_default(),
            // Only a real Intel program can tell. Asking installs nothing.
            rosetta: apple_silicon
                && Command::new("/usr/bin/arch")
                    .args(["-x86_64", "/usr/bin/true"])
                    .output()
                    .is_ok_and(|out| out.status.success()),
        }
    })
}

pub(super) fn cards() -> &'static [Graphics] {
    static CARDS: OnceLock<Vec<Graphics>> = OnceLock::new();
    CARDS.get_or_init(|| {
        Command::new("/usr/sbin/system_profiler")
            .args(["-json", "SPDisplaysDataType"])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| graphics(&String::from_utf8_lossy(&out.stdout)))
            .unwrap_or_default()
    })
}

pub(crate) fn detect() -> Hardware {
    let cards = cards();
    // The card with its own memory, or the only one there is.
    let main = cards.iter().max_by_key(|card| card.vram_bytes);
    let display = cards.iter().find_map(|card| card.display);
    let mac = mac();
    let ram = sysctl_number("hw.memsize").map(|bytes| format!(", {} GB RAM", bytes >> 30));
    Hardware {
        gpu: main.map(|card| match card.cores {
            Some(cores) => format!("{} ({cores} GPU cores)", card.name),
            None => card.name.clone(),
        }),
        arch: "unknown".into(),
        // The guest sees whatever D3DMetal reports, not this card.
        vendor_id: None,
        vram_bytes: main.and_then(|card| card.vram_bytes),
        display_width: display.map(|(width, ..)| width),
        display_height: display.map(|(_, height, _)| height),
        display_hz: display.and_then(|(.., hz)| hz),
        logical_cores: std::thread::available_parallelism().map_or(1, usize::from),
        os: format!(
            "macOS {} ({}{})",
            mac.version,
            mac.chip,
            ram.unwrap_or_default()
        ),
        // Metal's driver is part of macOS and has no version of its own.
        driver: None,
        driver_version: None,
        additional_adapters: cards
            .iter()
            .filter(|card| !main.is_some_and(|main| std::ptr::eq(main, *card)))
            .map(|card| AdditionalAdapter {
                gpu: card.name.clone(),
                vram_bytes: card.vram_bytes.unwrap_or_default(),
                driver_version: None,
            })
            .collect(),
        memory_modules: Vec::new(),
    }
}

pub(crate) fn primary_display() -> Option<(u32, u32)> {
    cards()
        .iter()
        .find_map(|card| card.display)
        .map(|(width, height, _)| (width, height))
}

#[test]
fn this_mac_answers() {
    let mac = mac();
    assert!(!mac.chip.is_empty() && !mac.version.is_empty(), "{mac:?}");
    assert!(sysctl_number("hw.memsize").unwrap() > 1 << 30);
    assert!(sysctl_text("orion.no.such.name").is_none());
}
