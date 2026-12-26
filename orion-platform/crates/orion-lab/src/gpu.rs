//! Lab tests on a Direct3D 12 device of our own: queue and fence round trips,
//! card memory within a budget, and pipeline creation cold and from a blob.

use std::ffi::c_void;
use std::time::Instant;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_11_0, ID3DBlob, ID3DInclude};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
use windows::core::{Interface, PCSTR, s};

use crate::{Context, LabError, LabResult, Measurement, percentile};

const MIB: u64 = 1024 * 1024;

struct Gpu {
    adapter: IDXGIAdapter3,
    device: ID3D12Device,
}

fn fail(what: &str) -> impl Fn(windows::core::Error) -> LabError + '_ {
    move |e| LabError::Failed(format!("{what}: {:#010x} {}", e.code().0, e.message()))
}

/// The hardware adapter with the most dedicated memory.
fn open() -> Result<Gpu, LabError> {
    // SAFETY: factory creation and enumeration with live out values.
    unsafe {
        let factory = CreateDXGIFactory1::<IDXGIFactory4>().map_err(fail("no DXGI factory"))?;
        let mut best: Option<(usize, IDXGIAdapter1)> = None;
        for index in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(index) else { break };
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            if best.as_ref().is_none_or(|(memory, _)| desc.DedicatedVideoMemory > *memory) {
                best = Some((desc.DedicatedVideoMemory, adapter));
            }
        }
        let (_, adapter) = best.ok_or_else(|| LabError::Skipped("no hardware graphics adapter".into()))?;
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).map_err(fail("no Direct3D 12 device"))?;
        let device = device.ok_or_else(|| LabError::Failed("device creation returned nothing".into()))?;
        let adapter = adapter.cast::<IDXGIAdapter3>().map_err(fail("the adapter has no memory queries"))?;
        Ok(Gpu { adapter, device })
    }
}

impl Gpu {
    fn local_memory(&self) -> Result<DXGI_QUERY_VIDEO_MEMORY_INFO, LabError> {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: the out pointer is a live local.
        unsafe { self.adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }
            .map_err(fail("the card's memory budget could not be read"))?;
        Ok(info)
    }

    /// The device's reason when a call failed because it was removed.
    fn removal(&self) -> String {
        // SAFETY: a plain query on a live device.
        match unsafe { self.device.GetDeviceRemovedReason() } {
            Ok(()) => String::new(),
            Err(e) => format!(" (device removed: {:#010x})", e.code().0),
        }
    }
}

pub(crate) fn queue(_: &Context) -> LabResult {
    const ROUNDS: u64 = 2000;
    let gpu = open()?;
    // SAFETY: the descriptors are live locals; the fence wait blocks until the
    // queue reaches the value just signalled.
    unsafe {
        let desc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
        let queue: ID3D12CommandQueue = gpu.device.CreateCommandQueue(&desc).map_err(fail("no command queue"))?;
        let fence: ID3D12Fence = gpu.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(fail("no fence"))?;
        let mut samples = Vec::with_capacity(ROUNDS as usize);
        let started = Instant::now();
        for value in 1..=ROUNDS {
            let round = Instant::now();
            queue.Signal(&fence, value).map_err(fail("the queue refused a signal"))?;
            fence.SetEventOnCompletion(value, HANDLE::default()).map_err(fail("the fence wait failed"))?;
            samples.push(round.elapsed().as_secs_f64() * 1e6);
        }
        let total = started.elapsed().as_secs_f64();
        if fence.GetCompletedValue() != ROUNDS {
            return Err(LabError::Failed(format!(
                "the fence stopped at {} of {ROUNDS}{}",
                fence.GetCompletedValue(),
                gpu.removal()
            )));
        }
        Ok(vec![
            Measurement::down("round_trip_median", percentile(&mut samples, 50.0), "us"),
            Measurement::down("round_trip_p99", percentile(&mut samples, 99.0), "us"),
            Measurement::down("round_trip_max", percentile(&mut samples, 100.0), "us"),
            Measurement::up("round_trips", ROUNDS as f64 / total, "per s"),
        ])
    }
}

pub(crate) fn memory(context: &Context) -> LabResult {
    const BLOCK: u64 = 64 * MIB;
    let gpu = open()?;
    let before = gpu.local_memory()?;
    let free = before.Budget.saturating_sub(before.CurrentUsage);
    // Stay well inside what the system offers: a quarter of the free budget,
    // the profile's allowance, and 1 GiB, whichever is least.
    let allowance = context.card_budget_mb.map_or(u64::MAX, |mb| mb * MIB);
    let target = (free / 4).min(allowance).min(1024 * MIB) / BLOCK * BLOCK;
    if target == 0 {
        return Err(LabError::Skipped(format!(
            "no room in the card's budget ({} MiB of {} MiB in use)",
            before.CurrentUsage / MIB,
            before.Budget / MIB
        )));
    }

    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: BLOCK,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut blocks: Vec<ID3D12Resource> = Vec::new();
    let mut samples = Vec::new();
    for _ in 0..target / BLOCK {
        let started = Instant::now();
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: the descriptors and the out value are live locals.
        unsafe {
            gpu.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut resource)
        }
        .map_err(|e| LabError::Failed(format!("block {} of card memory was refused: {:#010x}{}", blocks.len() + 1, e.code().0, gpu.removal())))?;
        samples.push(started.elapsed().as_secs_f64() * 1e3);
        blocks.extend(resource);
    }
    let held = gpu.local_memory()?;
    let committed = blocks.len() as u64 * BLOCK;
    drop(blocks);
    let after = gpu.local_memory()?;

    let accounted = held.CurrentUsage.saturating_sub(before.CurrentUsage);
    let returned = held.CurrentUsage.saturating_sub(after.CurrentUsage);
    Ok(vec![
        Measurement::up("budget", before.Budget as f64 / MIB as f64, "MiB"),
        Measurement::down("in_use_before", before.CurrentUsage as f64 / MIB as f64, "MiB"),
        Measurement::up("committed", committed as f64 / MIB as f64, "MiB"),
        Measurement::down("block_commit_median", percentile(&mut samples, 50.0), "ms"),
        Measurement::down("block_commit_max", percentile(&mut samples, 100.0), "ms"),
        Measurement::up("accounted_by_system", accounted as f64 / committed as f64 * 100.0, "%"),
        Measurement::up("returned_on_release", if accounted == 0 { 0.0 } else { returned as f64 / accounted as f64 * 100.0 }, "%"),
    ])
}

fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: a blob owns its buffer for as long as it lives.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()) }
}

fn compile(source: &str) -> Result<ID3DBlob, LabError> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source slice and both out values are live for the call.
    let result = unsafe {
        D3DCompile(
            source.as_ptr() as *const c_void,
            source.len(),
            PCSTR::null(),
            None,
            None::<&ID3DInclude>,
            s!("main"),
            s!("cs_5_0"),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    match (result, code) {
        (Ok(()), Some(code)) => Ok(code),
        (result, _) => {
            let text = errors.as_ref().map(|b| String::from_utf8_lossy(blob_bytes(b)).trim().to_owned()).unwrap_or_default();
            Err(LabError::Failed(format!("a lab shader did not compile: {:?} {text}", result.err().map(|e| e.code().0))))
        }
    }
}

fn root_signature(device: &ID3D12Device) -> Result<ID3D12RootSignature, LabError> {
    let parameter = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
        Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 0, RegisterSpace: 0 } },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 1, pParameters: &parameter, ..Default::default() };
    let mut blob: Option<ID3DBlob> = None;
    // SAFETY: the description points at live locals; the blob outlives its use.
    unsafe {
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)
            .map_err(fail("the root signature could not be serialised"))?;
        let blob = blob.ok_or_else(|| LabError::Failed("serialisation returned nothing".into()))?;
        device.CreateRootSignature(0, blob_bytes(&blob)).map_err(fail("the root signature was refused"))
    }
}

fn pipeline(gpu: &Gpu, root: &ID3D12RootSignature, code: &[u8], cached: &[u8]) -> Result<ID3D12PipelineState, LabError> {
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        // SAFETY: a borrowed copy of the pointer; the description does not
        // outlive `root` and is never dropped as an owner.
        pRootSignature: unsafe { std::mem::transmute_copy(root) },
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr() as *const c_void, BytecodeLength: code.len() },
        CachedPSO: D3D12_CACHED_PIPELINE_STATE {
            pCachedBlob: if cached.is_empty() { std::ptr::null() } else { cached.as_ptr() as *const c_void },
            CachedBlobSizeInBytes: cached.len(),
        },
        ..Default::default()
    };
    // SAFETY: every pointer in the description is live for the call.
    unsafe { gpu.device.CreateComputePipelineState(&desc) }
        .map_err(|e| LabError::Failed(format!("a lab pipeline was refused: {:#010x}{}", e.code().0, gpu.removal())))
}

pub(crate) fn pso(_: &Context) -> LabResult {
    const VARIANTS: u64 = 24;
    let gpu = open()?;
    let root = root_signature(&gpu.device)?;
    // A value no earlier run used, so neither the compiler nor the driver has
    // seen these programs: the first creation is a real cold one.
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64 % 1_000_000_007);

    let (mut compile_ms, mut cold_ms, mut warm_ms, mut blob_kib) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for variant in 0..VARIANTS {
        let seed = nonce.wrapping_add(variant * 7919) % 1_000_003;
        let source = format!(
            "RWStructuredBuffer<float> o : register(u0);\n\
             [numthreads(8, 8, 1)]\n\
             void main(uint3 id : SV_DispatchThreadID) {{\n\
             \x20   float x = (float)id.x * {a:.6} + (float)id.y * {b:.6};\n\
             \x20   for (int i = 0; i < 12; i++) x = sin(x * {c:.6} + (float)i) * cos(x) + sqrt(abs(x) + {a:.6});\n\
             \x20   o[id.x + id.y * 8] = x;\n\
             }}\n",
            a = seed as f64 * 1e-4 + 0.5,
            b = seed as f64 * 3e-5 + 1.25,
            c = seed as f64 * 7e-6 + 0.75,
        );
        let started = Instant::now();
        let code = compile(&source)?;
        compile_ms.push(started.elapsed().as_secs_f64() * 1e3);

        let started = Instant::now();
        let cold = pipeline(&gpu, &root, blob_bytes(&code), &[])?;
        cold_ms.push(started.elapsed().as_secs_f64() * 1e3);

        // SAFETY: a plain query on a live pipeline.
        let cached = unsafe { cold.GetCachedBlob() }.map_err(fail("the pipeline gave no cached blob"))?;
        blob_kib.push(blob_bytes(&cached).len() as f64 / 1024.0);
        drop(cold);

        let started = Instant::now();
        pipeline(&gpu, &root, blob_bytes(&code), blob_bytes(&cached))?;
        warm_ms.push(started.elapsed().as_secs_f64() * 1e3);
    }

    let cold = percentile(&mut cold_ms, 50.0);
    let warm = percentile(&mut warm_ms, 50.0);
    Ok(vec![
        Measurement::down("compile_median", percentile(&mut compile_ms, 50.0), "ms"),
        Measurement::down("pipeline_cold_median", cold, "ms"),
        Measurement::down("pipeline_cold_max", percentile(&mut cold_ms, 100.0), "ms"),
        Measurement::down("pipeline_from_blob_median", warm, "ms"),
        Measurement::down("pipeline_from_blob_max", percentile(&mut warm_ms, 100.0), "ms"),
        Measurement::up("blob_speedup", cold / warm, "x"),
        Measurement::down("blob_size_median", percentile(&mut blob_kib, 50.0), "KiB"),
        Measurement::up("pipelines", VARIANTS as f64, "count"),
    ])
}

pub(crate) fn xinput(_: &Context) -> LabResult {
    const POLLS: u32 = 2000;
    let mut connected = 0;
    for slot in 0..4 {
        let mut state = XINPUT_STATE::default();
        // SAFETY: the out pointer is a live local.
        if unsafe { XInputGetState(slot, &mut state) } == 0 {
            connected += 1;
        }
    }
    let mut samples = Vec::with_capacity(POLLS as usize);
    for _ in 0..POLLS {
        let mut state = XINPUT_STATE::default();
        let started = Instant::now();
        // SAFETY: as above.
        unsafe { XInputGetState(0, &mut state) };
        samples.push(started.elapsed().as_secs_f64() * 1e6);
    }
    Ok(vec![
        Measurement::up("controllers_connected", f64::from(connected), "count"),
        Measurement::down("poll_median", percentile(&mut samples, 50.0), "us"),
        Measurement::down("poll_p99", percentile(&mut samples, 99.0), "us"),
    ])
}
