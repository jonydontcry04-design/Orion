//! Hardware and capability detection.
//!
//! Every Direct3D 12 answer is stored next to the HRESULT of the query that
//! produced it, so a missing capability can be told apart from a failed query.
//! Nothing here is inferred from the adapter's name.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const SCHEMA: u32 = 1;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct HardwareReport {
    pub schema: u32,
    pub os: Os,
    pub cpu: Cpu,
    pub memory: Memory,
    pub adapters: Vec<Adapter>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Os {
    pub family: String,
    pub major: u32,
    pub minor: u32,
    pub build: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Cpu {
    pub brand: String,
    pub vendor: String,
    pub logical_cores: u32,
    pub sse42: bool,
    pub avx2: bool,
    pub fma: bool,
    pub bmi2: bool,
    pub avx512f: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Memory {
    pub physical_mb: u64,
    pub physical_free_mb: u64,
    pub commit_limit_mb: u64,
    pub commit_free_mb: u64,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Vendor {
    Amd,
    Nvidia,
    Intel,
    Microsoft,
    #[default]
    Other,
}

impl Vendor {
    pub fn from_id(id: u32) -> Self {
        match id {
            0x1002 | 0x1022 => Self::Amd,
            0x10DE => Self::Nvidia,
            0x8086 => Self::Intel,
            0x1414 => Self::Microsoft,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Adapter {
    pub index: u32,
    pub name: String,
    pub vendor: Vendor,
    pub vendor_id: u32,
    pub device_id: u32,
    pub subsys_id: u32,
    pub revision: u32,
    pub luid: String,
    pub software: bool,
    pub dedicated_video_mb: u64,
    pub dedicated_system_mb: u64,
    pub shared_system_mb: u64,
    /// User-mode driver version, `a.b.c.d`.
    pub driver: Option<String>,
    pub local_memory: Option<VideoMemory>,
    pub shared_memory: Option<VideoMemory>,
    /// Absent when a Direct3D 12 device could not be created on the adapter.
    pub caps: Option<Caps>,
    /// HRESULT of every query, by name. Zero is success.
    pub hresults: BTreeMap<String, i32>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct VideoMemory {
    pub budget_mb: u64,
    pub usage_mb: u64,
    pub available_for_reservation_mb: u64,
    pub reservation_mb: u64,
}

/// Capabilities as Direct3D 12 reported them. `None` means the query failed;
/// the reason is in [`Adapter::hresults`].
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Caps {
    /// `0xc200` is 12_2.
    pub feature_level: Option<u32>,
    /// `0x66` is 6.6.
    pub shader_model: Option<u32>,
    pub resource_binding_tier: Option<u32>,
    pub tiled_resources_tier: Option<u32>,
    pub wave_ops: Option<bool>,
    pub wave_lane_min: Option<u32>,
    pub wave_lane_max: Option<u32>,
    /// 0 none, 10 is tier 1.0, 11 is tier 1.1.
    pub raytracing_tier: Option<u32>,
    pub variable_shading_rate_tier: Option<u32>,
    /// 0 none, 10 is tier 1.
    pub mesh_shader_tier: Option<u32>,
    pub sampler_feedback_tier: Option<u32>,
    pub enhanced_barriers: Option<bool>,
    pub gpu_va_bits_per_resource: Option<u32>,
    pub gpu_va_bits_per_process: Option<u32>,
    pub uma: Option<bool>,
    pub cache_coherent_uma: Option<bool>,
}

impl HardwareReport {
    /// The hardware adapter with the most dedicated memory.
    pub fn primary_adapter(&self) -> Option<&Adapter> {
        self.adapters.iter().filter(|a| !a.software).max_by_key(|a| a.dedicated_video_mb)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a report is plain data")
    }
}

pub fn shader_model_name(value: u32) -> String {
    format!("{}.{}", value >> 4, value & 0xF)
}

pub fn feature_level_name(value: u32) -> String {
    format!("{}_{}", value >> 12, (value >> 8) & 0xF)
}

/// Reads the machine. Never fails: what cannot be read is left empty.
pub fn detect() -> HardwareReport {
    HardwareReport { schema: SCHEMA, os: os(), cpu: cpu(), memory: memory(), adapters: adapters(&[]) }
}

/// Reads the machine, taking each adapter's capabilities from `known` when
/// the card, its driver and the system are the same as when `known` was
/// made. Asking a card for its capabilities means creating a device on it,
/// which is most of what detection costs; everything else is read afresh.
pub fn detect_with(known: Option<&HardwareReport>) -> HardwareReport {
    let os = os();
    let known = known.filter(|k| k.schema == SCHEMA && k.os == os).map_or(&[][..], |k| &k.adapters);
    HardwareReport { schema: SCHEMA, os, cpu: cpu(), memory: memory(), adapters: adapters(known) }
}

/// As [`detect_with`], keeping the last report in `file`. The flag says
/// whether every adapter's capabilities came from that file.
pub fn detect_cached(file: &std::path::Path) -> (HardwareReport, bool) {
    let known: Option<HardwareReport> = std::fs::read_to_string(file).ok().and_then(|text| serde_json::from_str(&text).ok());
    let report = detect_with(known.as_ref());
    let same = |a: &Adapter, b: &Adapter| a.caps.is_some() && a.caps == b.caps && (a.vendor_id, a.device_id, a.subsys_id, a.revision) == (b.vendor_id, b.device_id, b.subsys_id, b.revision) && a.driver == b.driver;
    let reused = known.as_ref().is_some_and(|k| !report.adapters.is_empty() && k.adapters.len() == report.adapters.len() && k.adapters.iter().zip(&report.adapters).all(|(a, b)| same(a, b)) && k.schema == SCHEMA && k.os == report.os);
    if !reused {
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(file, report.to_json());
    }
    (report, reused)
}

fn cpu() -> Cpu {
    let mut cpu = Cpu {
        logical_cores: std::thread::available_parallelism().map_or(0, |n| n.get() as u32),
        ..Cpu::default()
    };
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        let bytes = |regs: &[u32]| regs.iter().flat_map(|r| r.to_le_bytes()).collect::<Vec<u8>>();
        let text = |b: Vec<u8>| String::from_utf8_lossy(&b).trim_matches(['\0', ' ']).to_owned();
        {
            let v = __cpuid(0);
            cpu.vendor = text(bytes(&[v.ebx, v.edx, v.ecx]));
            if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
                let mut brand = Vec::new();
                for leaf in 0x8000_0002..=0x8000_0004u32 {
                    let r = __cpuid(leaf);
                    brand.extend(bytes(&[r.eax, r.ebx, r.ecx, r.edx]));
                }
                cpu.brand = text(brand);
            }
        }
        cpu.sse42 = std::is_x86_feature_detected!("sse4.2");
        cpu.avx2 = std::is_x86_feature_detected!("avx2");
        cpu.fma = std::is_x86_feature_detected!("fma");
        cpu.bmi2 = std::is_x86_feature_detected!("bmi2");
        cpu.avx512f = std::is_x86_feature_detected!("avx512f");
    }
    cpu
}

#[cfg(not(windows))]
fn os() -> Os {
    Os { family: std::env::consts::OS.to_owned(), ..Os::default() }
}

#[cfg(not(windows))]
fn memory() -> Memory {
    Memory::default()
}

#[cfg(not(windows))]
fn adapters(_known: &[Adapter]) -> Vec<Adapter> {
    Vec::new()
}

#[cfg(windows)]
fn os() -> Os {
    #[repr(C)]
    struct VersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        service_pack: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut VersionInfo) -> i32;
    }
    let mut info = VersionInfo {
        size: size_of::<VersionInfo>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        service_pack: [0; 128],
    };
    // SAFETY: the structure is sized as its first field says.
    unsafe { RtlGetVersion(&mut info) };
    Os { family: "windows".to_owned(), major: info.major, minor: info.minor, build: info.build }
}

#[cfg(windows)]
fn memory() -> Memory {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: the structure carries its own length.
    if unsafe { GlobalMemoryStatusEx(&mut status) }.is_err() {
        return Memory::default();
    }
    const MB: u64 = 1024 * 1024;
    Memory {
        physical_mb: status.ullTotalPhys / MB,
        physical_free_mb: status.ullAvailPhys / MB,
        commit_limit_mb: status.ullTotalPageFile / MB,
        commit_free_mb: status.ullAvailPageFile / MB,
    }
}

#[cfg(windows)]
fn adapters(known: &[Adapter]) -> Vec<Adapter> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory4};
    // SAFETY: plain factory creation.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory4>() }) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for index in 0.. {
        // SAFETY: enumeration ends with an error at the first missing index.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else { break };
        if let Some(adapter) = win::describe(index, &adapter, known) {
            found.push(adapter);
        }
    }
    found
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Direct3D::{
        D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_12_0,
        D3D_FEATURE_LEVEL_12_1, D3D_FEATURE_LEVEL_12_2,
    };
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::core::Interface;

    use super::{Adapter, Caps, Vendor, VideoMemory};

    const MB: u64 = 1024 * 1024;

    pub(super) fn describe(index: u32, adapter: &IDXGIAdapter1, known: &[Adapter]) -> Option<Adapter> {
        // SAFETY: the adapter came from the factory and is alive.
        let desc = unsafe { adapter.GetDesc1() }.ok()?;
        let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let mut out = Adapter {
            index,
            name: String::from_utf16_lossy(&desc.Description[..end]),
            vendor: Vendor::from_id(desc.VendorId),
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            subsys_id: desc.SubSysId,
            revision: desc.Revision,
            luid: format!("{:08x}:{:08x}", desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart),
            software: desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
            dedicated_video_mb: desc.DedicatedVideoMemory as u64 / MB,
            dedicated_system_mb: desc.DedicatedSystemMemory as u64 / MB,
            shared_system_mb: desc.SharedSystemMemory as u64 / MB,
            ..Adapter::default()
        };

        // SAFETY: the interface id outlives the call.
        match unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) } {
            Ok(v) => {
                let v = v as u64;
                out.driver = Some(format!("{}.{}.{}.{}", v >> 48, (v >> 32) & 0xFFFF, (v >> 16) & 0xFFFF, v & 0xFFFF));
                out.hresults.insert("driver_version".into(), 0);
            }
            Err(e) => {
                out.hresults.insert("driver_version".into(), e.code().0);
            }
        }

        if let Ok(adapter3) = adapter.cast::<IDXGIAdapter3>() {
            out.local_memory = video_memory(&adapter3, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, "memory_local", &mut out);
            out.shared_memory = video_memory(&adapter3, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, "memory_shared", &mut out);
        }

        // The same card with the same driver has the same capabilities.
        let same = |k: &&Adapter| {
            k.caps.is_some() && (k.vendor_id, k.device_id, k.subsys_id, k.revision, k.software) == (out.vendor_id, out.device_id, out.subsys_id, out.revision, out.software) && k.driver.is_some() && k.driver == out.driver
        };
        if let Some(before) = known.iter().find(same) {
            out.caps = before.caps.clone();
            for (name, code) in &before.hresults {
                out.hresults.entry(name.clone()).or_insert(*code);
            }
            return Some(out);
        }

        let mut device: Option<ID3D12Device> = None;
        // SAFETY: the out pointer is a live local.
        let created = unsafe { D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_11_0, &mut device) };
        out.hresults.insert("create_device".into(), created.as_ref().err().map_or(0, |e| e.code().0));
        if let Some(device) = device {
            out.caps = Some(caps(&device, &mut out));
        }
        Some(out)
    }

    fn video_memory(
        adapter: &IDXGIAdapter3,
        group: DXGI_MEMORY_SEGMENT_GROUP,
        name: &str,
        out: &mut Adapter,
    ) -> Option<VideoMemory> {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: the out pointer is a live local.
        match unsafe { adapter.QueryVideoMemoryInfo(0, group, &mut info) } {
            Ok(()) => {
                out.hresults.insert(name.into(), 0);
                Some(VideoMemory {
                    budget_mb: info.Budget / MB,
                    usage_mb: info.CurrentUsage / MB,
                    available_for_reservation_mb: info.AvailableForReservation / MB,
                    reservation_mb: info.CurrentReservation / MB,
                })
            }
            Err(e) => {
                out.hresults.insert(name.into(), e.code().0);
                None
            }
        }
    }

    fn query<T>(device: &ID3D12Device, feature: D3D12_FEATURE, name: &str, mut data: T, out: &mut Adapter) -> Option<T> {
        // SAFETY: the pointer and size describe `data`, which Direct3D fills.
        let result =
            unsafe { device.CheckFeatureSupport(feature, &mut data as *mut T as *mut c_void, size_of::<T>() as u32) };
        match result {
            Ok(()) => {
                out.hresults.insert(name.into(), 0);
                Some(data)
            }
            Err(e) => {
                out.hresults.insert(name.into(), e.code().0);
                None
            }
        }
    }

    fn caps(device: &ID3D12Device, out: &mut Adapter) -> Caps {
        let mut caps = Caps::default();

        let levels: [D3D_FEATURE_LEVEL; 5] = [
            D3D_FEATURE_LEVEL_12_2,
            D3D_FEATURE_LEVEL_12_1,
            D3D_FEATURE_LEVEL_12_0,
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
        ];
        let request = D3D12_FEATURE_DATA_FEATURE_LEVELS {
            NumFeatureLevels: levels.len() as u32,
            pFeatureLevelsRequested: levels.as_ptr(),
            MaxSupportedFeatureLevel: D3D_FEATURE_LEVEL_11_0,
        };
        caps.feature_level = query(device, D3D12_FEATURE_FEATURE_LEVELS, "feature_levels", request, out)
            .map(|d| d.MaxSupportedFeatureLevel.0 as u32);

        // The runtime rejects a model it does not know, so ask downwards.
        for model in (0x60..=0x69).rev() {
            let request = D3D12_FEATURE_DATA_SHADER_MODEL { HighestShaderModel: D3D_SHADER_MODEL(model) };
            if let Some(d) = query(device, D3D12_FEATURE_SHADER_MODEL, "shader_model", request, out) {
                caps.shader_model = Some(d.HighestShaderModel.0 as u32);
                break;
            }
        }

        if let Some(d) = query(device, D3D12_FEATURE_D3D12_OPTIONS, "options", D3D12_FEATURE_DATA_D3D12_OPTIONS::default(), out) {
            caps.resource_binding_tier = Some(d.ResourceBindingTier.0 as u32);
            caps.tiled_resources_tier = Some(d.TiledResourcesTier.0 as u32);
        }
        if let Some(d) = query(device, D3D12_FEATURE_D3D12_OPTIONS1, "options1", D3D12_FEATURE_DATA_D3D12_OPTIONS1::default(), out) {
            caps.wave_ops = Some(d.WaveOps.as_bool());
            caps.wave_lane_min = Some(d.WaveLaneCountMin);
            caps.wave_lane_max = Some(d.WaveLaneCountMax);
        }
        if let Some(d) = query(device, D3D12_FEATURE_D3D12_OPTIONS5, "options5", D3D12_FEATURE_DATA_D3D12_OPTIONS5::default(), out) {
            caps.raytracing_tier = Some(d.RaytracingTier.0 as u32);
        }
        if let Some(d) = query(device, D3D12_FEATURE_D3D12_OPTIONS6, "options6", D3D12_FEATURE_DATA_D3D12_OPTIONS6::default(), out) {
            caps.variable_shading_rate_tier = Some(d.VariableShadingRateTier.0 as u32);
        }
        if let Some(d) = query(device, D3D12_FEATURE_D3D12_OPTIONS7, "options7", D3D12_FEATURE_DATA_D3D12_OPTIONS7::default(), out) {
            caps.mesh_shader_tier = Some(d.MeshShaderTier.0 as u32);
            caps.sampler_feedback_tier = Some(d.SamplerFeedbackTier.0 as u32);
        }
        if let Some(d) = query(device, D3D12_FEATURE_D3D12_OPTIONS12, "options12", D3D12_FEATURE_DATA_D3D12_OPTIONS12::default(), out) {
            caps.enhanced_barriers = Some(d.EnhancedBarriersSupported.as_bool());
        }
        if let Some(d) = query(
            device,
            D3D12_FEATURE_GPU_VIRTUAL_ADDRESS_SUPPORT,
            "gpu_virtual_address",
            D3D12_FEATURE_DATA_GPU_VIRTUAL_ADDRESS_SUPPORT::default(),
            out,
        ) {
            caps.gpu_va_bits_per_resource = Some(d.MaxGPUVirtualAddressBitsPerResource);
            caps.gpu_va_bits_per_process = Some(d.MaxGPUVirtualAddressBitsPerProcess);
        }
        if let Some(d) = query(device, D3D12_FEATURE_ARCHITECTURE, "architecture", D3D12_FEATURE_DATA_ARCHITECTURE::default(), out) {
            caps.uma = Some(d.UMA.as_bool());
            caps.cache_coherent_uma = Some(d.CacheCoherentUMA.as_bool());
        }
        caps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendors_come_from_ids_not_names() {
        assert_eq!(Vendor::from_id(0x1002), Vendor::Amd);
        assert_eq!(Vendor::from_id(0x10DE), Vendor::Nvidia);
        assert_eq!(Vendor::from_id(0x8086), Vendor::Intel);
        assert_eq!(Vendor::from_id(0x1414), Vendor::Microsoft);
        assert_eq!(Vendor::from_id(0x1234), Vendor::Other);
    }

    #[test]
    fn versions_read_as_people_write_them() {
        assert_eq!(shader_model_name(0x66), "6.6");
        assert_eq!(feature_level_name(0xc200), "12_2");
    }

    #[test]
    fn the_primary_adapter_is_hardware_with_the_most_memory() {
        let adapter = |name: &str, mb, software| Adapter { name: name.into(), dedicated_video_mb: mb, software, ..Adapter::default() };
        let report = HardwareReport {
            adapters: vec![adapter("soft", 99_999, true), adapter("small", 2_000, false), adapter("big", 8_000, false)],
            ..HardwareReport::default()
        };
        assert_eq!(report.primary_adapter().unwrap().name, "big");
    }

    #[test]
    fn a_report_survives_json() {
        let report = detect();
        let back: HardwareReport = serde_json::from_str(&report.to_json()).unwrap();
        assert_eq!(back, report);
        assert_eq!(back.schema, SCHEMA);
        assert!(back.cpu.logical_cores > 0);
    }
}

#[cfg(test)]
mod reuse_tests {
    use super::*;

    #[test]
    fn known_capabilities_are_reused_only_for_the_same_card_and_driver() {
        let full = detect();
        if full.adapters.iter().all(|a| a.caps.is_none()) {
            return;
        }
        // Reused capabilities are the ones a full detection reads.
        let again = detect_with(Some(&full));
        let caps = |r: &HardwareReport| r.adapters.iter().map(|a| a.caps.clone()).collect::<Vec<_>>();
        assert_eq!(caps(&again), caps(&full));

        // A report from another driver or another system is not believed:
        // the marker planted in it must not come back.
        let mut stale = full.clone();
        for adapter in &mut stale.adapters {
            adapter.driver = Some("0.0.0.0".into());
            if let Some(caps) = &mut adapter.caps {
                caps.shader_model = Some(1);
            }
        }
        assert_eq!(caps(&detect_with(Some(&stale))), caps(&full));
        let mut other_system = full.clone();
        other_system.os.build = other_system.os.build.wrapping_add(1);
        for adapter in &mut other_system.adapters {
            if let Some(caps) = &mut adapter.caps {
                caps.shader_model = Some(1);
            }
        }
        assert_eq!(caps(&detect_with(Some(&other_system))), caps(&full));

        // The file form: the first call writes it, the second reuses it.
        let file = std::env::temp_dir().join(format!("orion-hw-test-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        assert!(!detect_cached(&file).1);
        let (report, reused) = detect_cached(&file);
        let _ = std::fs::remove_file(&file);
        assert!(reused);
        assert_eq!(caps(&report), caps(&full));
    }
}
