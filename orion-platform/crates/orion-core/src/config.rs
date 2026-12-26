//! The configuration the engine gives itself from the hardware it finds and
//! the profile it was handed. Every choice records why it was made, so a
//! report can show the reasoning and a person can overrule it.

use orion_hw::{Adapter, HardwareReport, Vendor};
use orion_profile::{TitleProfile, Verdict};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GraphicsPath {
    /// A discrete card with its own memory.
    Discrete,
    /// Graphics that share the system's memory.
    Unified,
    /// A software rasteriser: correct, slow, for machines with no adapter.
    Software,
    /// No Direct3D 12 device at all: graphics services report unsupported.
    None,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct EngineConfig {
    pub adapter: Option<String>,
    pub vendor: Vendor,
    pub driver: Option<String>,
    pub graphics_path: GraphicsPath,
    /// Folder name for caches that depend on the adapter and its driver.
    pub cache_scope: String,
    pub worker_threads: u32,
    /// Memory the guest may commit through the memory service, in MB.
    pub guest_memory_mb: u64,
    /// Card memory the guest's graphics resources may hold, in MB.
    pub card_budget_mb: u64,
    pub width: u32,
    pub height: u32,
    pub vsync: bool,
    /// Record what the device was doing when the driver removes it.
    pub removal_diagnostics: bool,
    /// Why each value is what it is, in the order above.
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Overrides {
    pub worker_threads: Option<u32>,
    pub guest_memory_mb: Option<u64>,
    pub card_budget_mb: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub vsync: Option<bool>,
    pub removal_diagnostics: Option<bool>,
}

fn path_of(adapter: Option<&Adapter>) -> GraphicsPath {
    match adapter {
        None => GraphicsPath::None,
        Some(a) if a.caps.is_none() => GraphicsPath::None,
        Some(a) if a.software => GraphicsPath::Software,
        Some(a) if a.caps.as_ref().and_then(|c| c.uma) == Some(true) => GraphicsPath::Unified,
        Some(_) => GraphicsPath::Discrete,
    }
}

/// The adapter the engine will use: the hardware adapter with the most
/// memory, or the software one when there is nothing else.
pub fn choose_adapter(report: &HardwareReport) -> Option<&Adapter> {
    report.primary_adapter().or_else(|| report.adapters.iter().find(|a| a.caps.is_some()))
}

pub fn derive(report: &HardwareReport, profile: Option<&TitleProfile>, verdict: Option<&Verdict>, overrides: &Overrides) -> EngineConfig {
    let adapter = choose_adapter(report);
    let path = path_of(adapter);
    let vendor = adapter.map_or(Vendor::Other, |a| a.vendor);
    let mut reasons = Vec::new();

    reasons.push(match (adapter, path) {
        (Some(a), GraphicsPath::Discrete) => format!("{}: discrete card, its own memory is the card budget", a.name),
        (Some(a), GraphicsPath::Unified) => format!("{}: shares system memory, so card memory is taken out of the guest's memory", a.name),
        (Some(a), GraphicsPath::Software) => format!("{}: software rasteriser, no hardware adapter was found", a.name),
        (Some(a), GraphicsPath::None) => format!("{}: no Direct3D 12 device could be created on it", a.name),
        (None, _) => "no graphics adapter was found".to_owned(),
    });

    let cores = report.cpu.logical_cores.max(1);
    // Two threads stay free for the guest's main thread and the system.
    let worker_threads = overrides.worker_threads.unwrap_or(cores.saturating_sub(2).clamp(1, 32));
    reasons.push(match overrides.worker_threads {
        Some(n) => format!("{n} worker threads, set by hand"),
        None => format!("{worker_threads} worker threads: {cores} logical cores less two"),
    });

    // What the system offers now, from the live budget when it could be read.
    let offered_mb = adapter.and_then(|a| a.local_memory.map(|m| m.budget_mb).filter(|&mb| mb > 0).or(Some(a.dedicated_video_mb).filter(|&mb| mb > 0)));
    let from_profile = verdict.and_then(|v| v.card_budget_mb);
    let card_budget_mb = overrides.card_budget_mb.or(from_profile).unwrap_or_else(|| offered_mb.map_or(0, |mb| mb * 3 / 4));
    reasons.push(match (overrides.card_budget_mb, from_profile, offered_mb) {
        (Some(mb), ..) => format!("{mb} MB of card memory, set by hand"),
        (None, Some(mb), _) => format!("{mb} MB of card memory: the share profile '{}' allows", profile.map_or("?", |p| p.id.as_str())),
        (None, None, Some(offered)) => format!("{card_budget_mb} MB of card memory: three quarters of the {offered} MB the system offers"),
        (None, None, None) => "no card memory: the system reported none".to_owned(),
    });

    let physical = report.memory.physical_mb;
    let mut guest_memory_mb = (physical / 2).clamp(256.min(physical.max(1)), 16 * 1024);
    let mut why = format!("{guest_memory_mb} MB of guest memory: half of the {physical} MB installed, at most 16 GB");
    if path == GraphicsPath::Unified {
        guest_memory_mb = guest_memory_mb.saturating_sub(card_budget_mb).max(256);
        why = format!("{guest_memory_mb} MB of guest memory: half of {physical} MB less the card budget, which is the same memory");
    }
    if let Some(mb) = overrides.guest_memory_mb {
        guest_memory_mb = mb;
        why = format!("{mb} MB of guest memory, set by hand");
    }
    reasons.push(why);

    let (width, height) = (overrides.width.unwrap_or(1280), overrides.height.unwrap_or(720));
    reasons.push(format!("{width}×{height} target: the lab default unless set"));
    let vsync = overrides.vsync.unwrap_or(false);
    reasons.push(if vsync { "vsync on, as asked".to_owned() } else { "vsync off: frame times measure the engine, not the display".to_owned() });

    // AMD's current drivers list intermittent device timeouts on this card
    // family; when one happens the report should say what the device was doing.
    let removal_diagnostics = overrides.removal_diagnostics.unwrap_or(vendor == Vendor::Amd && path == GraphicsPath::Discrete);
    reasons.push(match (overrides.removal_diagnostics, removal_diagnostics) {
        (Some(on), _) => format!("removal diagnostics {}, set by hand", if on { "on" } else { "off" }),
        (None, true) => "removal diagnostics on: this vendor's drivers document intermittent device timeouts".to_owned(),
        (None, false) => "removal diagnostics off: no known reason to pay for them here".to_owned(),
    });

    let cache_scope = match adapter {
        Some(a) => crate::cache::scope_name(&[
            &format!("{:04x}-{:04x}", a.vendor_id, a.device_id),
            a.driver.as_deref().unwrap_or("driver-unknown"),
        ]),
        None => "no-adapter".to_owned(),
    };

    EngineConfig {
        adapter: adapter.map(|a| a.name.clone()),
        vendor,
        driver: adapter.and_then(|a| a.driver.clone()),
        graphics_path: path,
        cache_scope,
        worker_threads,
        guest_memory_mb,
        card_budget_mb,
        width,
        height,
        vsync,
        removal_diagnostics,
        reasons,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orion_hw::{Caps, Cpu, Memory, VideoMemory};

    fn machine(vendor_id: u32, uma: bool, software: bool) -> HardwareReport {
        HardwareReport {
            cpu: Cpu { logical_cores: 16, ..Default::default() },
            memory: Memory { physical_mb: 32_000, ..Default::default() },
            adapters: vec![Adapter {
                name: "Test adapter".into(),
                vendor: Vendor::from_id(vendor_id),
                vendor_id,
                device_id: 0x7480,
                software,
                dedicated_video_mb: if uma { 128 } else { 8_000 },
                driver: Some("32.0.1.2".into()),
                local_memory: Some(VideoMemory { budget_mb: if uma { 16_000 } else { 7_400 }, ..Default::default() }),
                caps: Some(Caps { uma: Some(uma), ..Default::default() }),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn each_vendor_gets_its_own_path_and_cache() {
        let amd = derive(&machine(0x1002, false, false), None, None, &Overrides::default());
        assert_eq!((amd.graphics_path, amd.vendor, amd.removal_diagnostics), (GraphicsPath::Discrete, Vendor::Amd, true));
        assert_eq!((amd.card_budget_mb, amd.guest_memory_mb, amd.worker_threads), (5_550, 16_000, 14));
        assert_eq!(amd.cache_scope, "1002-7480_32.0.1.2");

        let nvidia = derive(&machine(0x10DE, false, false), None, None, &Overrides::default());
        assert_eq!((nvidia.graphics_path, nvidia.removal_diagnostics), (GraphicsPath::Discrete, false));
        assert_ne!(nvidia.cache_scope, amd.cache_scope);

        let intel = derive(&machine(0x8086, true, false), None, None, &Overrides::default());
        assert_eq!(intel.graphics_path, GraphicsPath::Unified);
        assert_eq!(intel.guest_memory_mb, 16_000 - intel.card_budget_mb);
        assert_eq!(amd.reasons.len(), 7);
    }

    #[test]
    fn no_device_and_overrides() {
        let mut bare = machine(0x1414, false, true);
        assert_eq!(derive(&bare, None, None, &Overrides::default()).graphics_path, GraphicsPath::Software);
        bare.adapters.clear();
        let none = derive(&bare, None, None, &Overrides::default());
        assert_eq!((none.graphics_path, none.card_budget_mb, none.cache_scope.as_str()), (GraphicsPath::None, 0, "no-adapter"));

        let forced = derive(
            &machine(0x1002, false, false),
            None,
            None,
            &Overrides { worker_threads: Some(3), card_budget_mb: Some(1000), vsync: Some(true), removal_diagnostics: Some(false), ..Default::default() },
        );
        assert_eq!((forced.worker_threads, forced.card_budget_mb, forced.vsync, forced.removal_diagnostics), (3, 1000, true, false));
    }
}
