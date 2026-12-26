//! What the PC had at the launcher's last start, to say when it changed.
//!
//! The settings that fit a PC depend on its graphics card, that card's
//! memory and its driver: the shader cache and the observed memory budget are
//! kept by card and driver, and the Setup checks are made again at every
//! start. A player who swapped the card or updated the driver is told so
//! once, at the next start, and pointed at Setup; nothing is changed for
//! them. A start that could not read the card records nothing, so a failed
//! detection is never taken for a change.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::hardware::Hardware;

const FILE: &str = "hardware-seen.json";
const SCHEMA: u32 = 1;
/// The file is a few hundred bytes; anything larger is not ours.
const LIMIT: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Seen {
    schema: u32,
    gpu: String,
    vendor_id: u32,
    vram_mb: u64,
    driver_version: String,
    logical_cores: usize,
}

impl Seen {
    /// What `hw` says of the PC; `None` while the card is not known.
    pub(crate) fn of(hw: &Hardware) -> Option<Self> {
        let gpu = hw.gpu.as_deref()?.trim();
        (!gpu.is_empty()).then(|| Self {
            schema: SCHEMA,
            gpu: gpu.to_owned(),
            vendor_id: hw.vendor_id.unwrap_or_default(),
            vram_mb: hw.vram_bytes.unwrap_or_default() as u64 >> 20,
            driver_version: hw.driver_version.clone().unwrap_or_default(),
            logical_cores: hw.logical_cores,
        })
    }
}

/// One thing that differs from the last start, in the launcher's English.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Change {
    pub what: &'static str,
    pub before: String,
    pub now: String,
}

fn gb(mb: u64) -> String {
    format!("{:.0} GB", mb as f64 / 1024.0)
}

/// What differs between two starts. A driver version or a memory size that
/// one of them could not read is not a change.
pub(crate) fn changes(before: &Seen, now: &Seen) -> Vec<Change> {
    let mut list = Vec::new();
    let mut add = |what, before: String, now: String| list.push(Change { what, before, now });
    if before.gpu != now.gpu || (before.vendor_id != now.vendor_id && before.vendor_id != 0 && now.vendor_id != 0) {
        add("Graphics card", before.gpu.clone(), now.gpu.clone());
    }
    // Windows rounds a card's memory differently between drivers by a few MB.
    if before.vram_mb != 0 && now.vram_mb != 0 && before.vram_mb.abs_diff(now.vram_mb) >= 256 {
        add("Graphics memory", gb(before.vram_mb), gb(now.vram_mb));
    }
    if !before.driver_version.is_empty() && !now.driver_version.is_empty() && before.driver_version != now.driver_version {
        add("Graphics driver", before.driver_version.clone(), now.driver_version.clone());
    }
    if before.logical_cores != 0 && now.logical_cores != 0 && before.logical_cores != now.logical_cores {
        add("Processor threads", before.logical_cores.to_string(), now.logical_cores.to_string());
    }
    list
}

fn load(base: &Path) -> Option<Seen> {
    use std::io::Read;
    let path = base.join(FILE);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    let seen: Seen = serde_json::from_slice(&bytes).ok()?;
    (seen.schema == SCHEMA && !seen.gpu.trim().is_empty()).then_some(seen)
}

/// Compares `hw` with what the last start recorded in `base` and records it.
/// Empty at the first start, when nothing differs and when the card is not
/// known. What was recorded stays when the new record cannot be written, so
/// the change is told again at the next start instead of being lost.
pub(crate) fn note(base: &Path, hw: &Hardware) -> Vec<Change> {
    let Some(now) = Seen::of(hw) else { return Vec::new() };
    let before = load(base);
    if before.as_ref() == Some(&now) {
        return Vec::new();
    }
    let written = serde_json::to_vec_pretty(&now)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| crate::settings::atomic_write(&base.join(FILE), &bytes));
    if let Err(error) = written {
        eprintln!("[launcher] hardware record not written: {error:#}");
    }
    before.map_or_else(Vec::new, |before| changes(&before, &now))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hw(gpu: Option<&str>, vendor: u32, vram_gb: f64, driver: Option<&str>, cores: usize) -> Hardware {
        serde_json::from_value(serde_json::json!({
            "gpu": gpu, "arch": "unknown", "vendorId": vendor,
            "vramBytes": (vram_gb * 1_073_741_824.0) as u64,
            "logicalCores": cores, "os": "Windows", "driver": null, "driverVersion": driver,
        }))
        .unwrap()
    }

    #[test]
    fn the_first_start_and_an_unchanged_pc_say_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let pc = hw(Some("Card A"), 0x1002, 8.0, Some("32.0.1"), 16);
        assert!(note(dir.path(), &pc).is_empty());
        assert!(dir.path().join(FILE).is_file());
        assert!(note(dir.path(), &pc).is_empty());
        // A few MB of difference in the card's memory is the driver's rounding.
        assert!(note(dir.path(), &hw(Some("Card A"), 0x1002, 8.05, Some("32.0.1"), 16)).is_empty());
    }

    #[test]
    fn a_new_card_driver_or_processor_is_told_once() {
        let dir = tempfile::tempdir().unwrap();
        assert!(note(dir.path(), &hw(Some("Card A"), 0x1002, 8.0, Some("32.0.1"), 16)).is_empty());
        let driver = note(dir.path(), &hw(Some("Card A"), 0x1002, 8.0, Some("32.0.2"), 16));
        assert_eq!(driver, [Change { what: "Graphics driver", before: "32.0.1".into(), now: "32.0.2".into() }]);
        assert!(note(dir.path(), &hw(Some("Card A"), 0x1002, 8.0, Some("32.0.2"), 16)).is_empty());
        let card = note(dir.path(), &hw(Some("Card B"), 0x10de, 12.0, Some("591.10"), 24));
        let what: Vec<_> = card.iter().map(|c| c.what).collect();
        assert_eq!(what, ["Graphics card", "Graphics memory", "Graphics driver", "Processor threads"]);
        assert_eq!((card[1].before.as_str(), card[1].now.as_str()), ("8 GB", "12 GB"));
        assert!(note(dir.path(), &hw(Some("Card B"), 0x10de, 12.0, Some("591.10"), 24)).is_empty());
    }

    #[test]
    fn a_start_that_cannot_read_the_card_is_not_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let pc = hw(Some("Card A"), 0x1002, 8.0, Some("32.0.1"), 16);
        assert!(note(dir.path(), &pc).is_empty());
        for unknown in [hw(None, 0, 0.0, None, 16), hw(Some("  "), 0, 0.0, None, 16)] {
            assert!(note(dir.path(), &unknown).is_empty());
        }
        // The record is still the known card's: the same PC says nothing.
        assert!(note(dir.path(), &pc).is_empty());
        // A driver version or a memory size missing on one side is not a change either.
        assert!(note(dir.path(), &hw(Some("Card A"), 0x1002, 0.0, None, 16)).is_empty());
    }

    #[test]
    fn a_damaged_or_foreign_record_is_replaced_without_a_notice() {
        let dir = tempfile::tempdir().unwrap();
        let pc = hw(Some("Card A"), 0x1002, 8.0, Some("32.0.1"), 16);
        for bad in ["{", "[]", r#"{"schema":2,"gpu":"Card Z","vendorId":1,"vramMb":1,"driverVersion":"1","logicalCores":1}"#] {
            std::fs::write(dir.path().join(FILE), bad).unwrap();
            assert!(note(dir.path(), &pc).is_empty(), "{bad}");
            assert_eq!(load(dir.path()), Seen::of(&pc));
        }
    }
}
