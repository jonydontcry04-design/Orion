//! Orion's graphics subsystem: a Direct3D 12 device that executes the guest
//! command stream from [`orion_abi::gfx`].
//!
//! The guest never touches the device. It hands over HLSL source, vertex and
//! texture bytes and command buffers; every one is checked here before
//! anything reaches the driver. Rendering always goes to a target this crate
//! owns, which is copied to the window when there is one, so a frame can be
//! read back in both modes.
//!
//! Compiled shaders and the driver's pipeline blobs are kept in a
//! [`DiskCache`] whose folder is scoped by adapter and driver; a blob the
//! driver refuses is dropped and the pipeline is built cold.

use std::ffi::c_void;
use std::mem::{ManuallyDrop, transmute_copy};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use orion_abi::FrameStats;
use orion_abi::gfx as cmd;
use orion_abi::gfx::pipeline_flags as pf;
use orion_core::cache::DiskCache;
use orion_core::hash;
use orion_core::metrics::{FrameSummary, FrameTimes};
use serde::Serialize;
use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_11_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob, ID3DInclude};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThreadId, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCSTR, s, w};

const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;
const MAX_PIPELINES: usize = 4096;
const MAX_BUFFERS: usize = 65536;
const MAX_TEXTURES: usize = 4095;
const MAX_TEXTURE_SIDE: u32 = 8192;
const MAX_SOURCE_BYTES: usize = 1 << 20;
const MAX_INSTANCES: u32 = 1 << 20;
/// Changes when the fixed pipeline state below does, so old blobs miss.
const PIPELINE_LAYOUT: &[u8] = b"orion-pipeline-v2";
const DEPTH_FORMAT: DXGI_FORMAT = DXGI_FORMAT_D32_FLOAT;

static CLOSE_REQUESTED: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
pub enum GfxError {
    BadArgument(String),
    /// The request would take the card's memory past its budget.
    OutOfBudget(String),
    Unsupported(String),
    /// A guest shader did not compile; the text is the compiler's.
    Compile(String),
    WrongThread,
    /// The device was removed; the text carries what diagnostics exist.
    DeviceLost(String),
    Device(String),
}

impl std::fmt::Display for GfxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadArgument(t) => write!(f, "bad argument: {t}"),
            Self::OutOfBudget(t) => write!(f, "card memory budget: {t}"),
            Self::Unsupported(t) => write!(f, "unsupported: {t}"),
            Self::Compile(t) => write!(f, "shader: {t}"),
            Self::WrongThread => write!(f, "graphics calls must come from the thread that opened the device"),
            Self::DeviceLost(t) => write!(f, "device lost: {t}"),
            Self::Device(t) => write!(f, "device: {t}"),
        }
    }
}

impl GfxError {
    pub fn status(&self) -> i32 {
        use orion_abi::status::*;
        match self {
            Self::BadArgument(_) | Self::Compile(_) => BAD_ARGUMENT,
            Self::OutOfBudget(_) => OUT_OF_BUDGET,
            Self::Unsupported(_) => UNSUPPORTED,
            Self::WrongThread => WRONG_THREAD,
            Self::DeviceLost(_) => DEVICE_LOST,
            Self::Device(_) => IO,
        }
    }
}

type Result<T> = std::result::Result<T, GfxError>;

#[derive(Clone, Debug)]
pub struct GfxOptions {
    pub width: u32,
    pub height: u32,
    pub headless: bool,
    pub vsync: bool,
    /// Part of the adapter's name; `None` picks the one with most memory.
    pub adapter: Option<String>,
    /// Zero asks the system for the adapter's current budget.
    pub card_budget_bytes: u64,
    pub removal_diagnostics: bool,
    pub title: String,
}

impl Default for GfxOptions {
    fn default() -> Self {
        Self { width: 1280, height: 720, headless: true, vsync: false, adapter: None, card_budget_bytes: 0, removal_diagnostics: false, title: "Orion".into() }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct GfxStats {
    pub adapter: String,
    pub vendor_id: u32,
    /// The adapter shares memory with the processor; vertex data is then
    /// placed once instead of staged and copied.
    pub unified_memory: bool,
    pub software: bool,
    pub headless: bool,
    pub tearing: bool,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    pub draws: u64,
    pub commands: u64,
    pub refused_buffers: u64,
    pub shaders_compiled: u64,
    pub shader_cache_hits: u64,
    pub pipelines_cold: u64,
    pub pipelines_from_cache: u64,
    pub pipeline_blobs_rejected: u64,
    pub compile_ms: f64,
    pub pipeline_ms: f64,
    pub card_committed_bytes: u64,
    pub card_peak_bytes: u64,
    pub card_budget_bytes: u64,
    pub card_refusals: u64,
    /// Where the frame time went, summed over the run.
    pub record_ms: f64,
    /// The part of `record_ms` spent checking command buffers before use.
    pub check_ms: f64,
    pub wait_ms: f64,
    pub present_ms: f64,
    pub removal: Option<String>,
    pub frame: Option<FrameSummary>,
}

struct Pipeline {
    state: ID3D12PipelineState,
}

struct Buffer {
    resource: ID3D12Resource,
    vertices: u32,
    bytes: u64,
}

struct IndexBuffer {
    resource: ID3D12Resource,
    indices: u32,
    /// The largest vertex any index names.
    highest: u32,
    bytes: u64,
}

struct Texture {
    _resource: ID3D12Resource,
    bytes: u64,
}

struct Window {
    hwnd: HWND,
    swap: IDXGISwapChain3,
    buffers: Vec<ID3D12Resource>,
    waitable: HANDLE,
}

#[derive(Clone, Copy, Default)]
struct Bound {
    pipeline: bool,
    vertices: Option<u32>,
    indices: Option<(u32, u32)>,
    draws: u32,
}

pub struct Gfx {
    owner: u32,
    options: GfxOptions,
    cache: DiskCache,
    adapter: IDXGIAdapter3,
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    fence_value: u64,
    allocators: [ID3D12CommandAllocator; 2],
    slot_fence: [u64; 2],
    list: ID3D12GraphicsCommandList,
    upload_allocator: ID3D12CommandAllocator,
    upload_list: ID3D12GraphicsCommandList,
    root: ID3D12RootSignature,
    rtv_heap: ID3D12DescriptorHeap,
    dsv_heap: ID3D12DescriptorHeap,
    _depth: ID3D12Resource,
    srv_heap: ID3D12DescriptorHeap,
    srv_step: u32,
    target: ID3D12Resource,
    window: Option<Window>,
    pipelines: Vec<Pipeline>,
    buffers: Vec<Buffer>,
    index_buffers: Vec<IndexBuffer>,
    textures: Vec<Texture>,
    frame_open: bool,
    bound: Bound,
    frame: u64,
    last_present: Option<Instant>,
    last_frame_ns: u64,
    draws_last_frame: u32,
    times: FrameTimes,
    stats: GfxStats,
}

// SAFETY: the device objects are free-threaded, and every method that records
// or presents first checks that the caller is the thread that opened the
// device, so moving the value between threads cannot race the command list.
unsafe impl Send for Gfx {}

fn dev(what: &str) -> impl Fn(windows::core::Error) -> GfxError + '_ {
    move |e| GfxError::Device(format!("{what}: {:#010x} {}", e.code().0, e.message()))
}

fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: a blob owns its buffer for as long as it lives.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()) }
}

fn transition(resource: &ID3D12Resource, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: a borrowed copy of the pointer inside a wrapper that
                // never drops it; the barrier does not outlive `resource`.
                pResource: unsafe { transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

fn buffer_desc(bytes: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    }
}

fn texture_desc(width: u32, height: u32, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(width),
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: FORMAT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: flags,
        ..Default::default()
    }
}

fn heap(kind: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }
}

fn compile(source: &str, target: PCSTR) -> Result<Vec<u8>> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source slice and both out values are live for the call.
    let result = unsafe {
        D3DCompile(source.as_ptr() as *const c_void, source.len(), PCSTR::null(), None, None::<&ID3DInclude>, s!("main"), target, 0, 0, &mut code, Some(&mut errors))
    };
    match (result, code) {
        (Ok(()), Some(code)) => Ok(blob_bytes(&code).to_vec()),
        _ => {
            let text = errors.as_ref().map(|b| String::from_utf8_lossy(blob_bytes(b)).trim().to_owned()).unwrap_or_default();
            Err(GfxError::Compile(if text.is_empty() { "the compiler gave no message".into() } else { text }))
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_CLOSE {
        // The guest decides when to stop; the window only records the wish.
        CLOSE_REQUESTED.store(true, Ordering::Relaxed);
        return LRESULT(0);
    }
    // SAFETY: forwarding the unmodified message of our own window.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn root_signature(device: &ID3D12Device) -> Result<ID3D12RootSignature> {
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let parameters = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 { Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: 16 } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        },
    ];
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        ComparisonFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        MaxLOD: f32::MAX,
        ShaderRegister: 0,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        ..Default::default()
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: parameters.len() as u32,
        pParameters: parameters.as_ptr(),
        NumStaticSamplers: 1,
        pStaticSamplers: &sampler,
        Flags: D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT,
    };
    let mut blob: Option<ID3DBlob> = None;
    // SAFETY: the description points at live locals; the blob outlives its use.
    unsafe {
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).map_err(dev("root signature"))?;
        let blob = blob.ok_or_else(|| GfxError::Device("root signature serialisation returned nothing".into()))?;
        device.CreateRootSignature(0, blob_bytes(&blob)).map_err(dev("root signature"))
    }
}

struct Chosen {
    adapter: IDXGIAdapter1,
    name: String,
    vendor: u32,
    software: bool,
}

/// The named adapter, else the hardware one with most memory, else software.
fn choose(factory: &IDXGIFactory4, wanted: Option<&str>) -> Result<Chosen> {
    let mut all = Vec::new();
    for index in 0.. {
        // SAFETY: enumeration with a live factory.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else { break };
        // SAFETY: a plain query on a live adapter.
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else { continue };
        let end = desc.Description.iter().position(|c| *c == 0).unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end]);
        let software = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
        all.push((desc.DedicatedVideoMemory, Chosen { adapter, name, vendor: desc.VendorId, software }));
    }
    if let Some(wanted) = wanted {
        let wanted = wanted.to_lowercase();
        if let Some(at) = all.iter().position(|(_, c)| c.name.to_lowercase().contains(&wanted)) {
            return Ok(all.swap_remove(at).1);
        }
    }
    all.sort_by_key(|(memory, c)| (c.software, std::cmp::Reverse(*memory)));
    all.into_iter().next().map(|(_, c)| c).ok_or_else(|| GfxError::Unsupported("no graphics adapter".into()))
}

impl Gfx {
    pub fn open(options: GfxOptions, cache: DiskCache) -> Result<Self> {
        if !(16..=16384).contains(&options.width) || !(16..=16384).contains(&options.height) {
            return Err(GfxError::BadArgument(format!("a {}x{} target", options.width, options.height)));
        }
        // SAFETY: device, queue and resource creation with live descriptors
        // and out values; each call's result is checked.
        unsafe {
            if options.removal_diagnostics {
                let mut settings: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
                if D3D12GetDebugInterface(&mut settings).is_ok()
                    && let Some(settings) = settings
                {
                    settings.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
                    settings.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
                }
            }
            let factory = CreateDXGIFactory1::<IDXGIFactory4>().map_err(dev("no DXGI factory"))?;
            let chosen = choose(&factory, options.adapter.as_deref())?;
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&chosen.adapter, D3D_FEATURE_LEVEL_11_0, &mut device)
                .map_err(|e| GfxError::Unsupported(format!("{} gave no Direct3D 12 device: {:#010x}", chosen.name, e.code().0)))?;
            let device = device.ok_or_else(|| GfxError::Device("device creation returned nothing".into()))?;
            let adapter = chosen.adapter.cast::<IDXGIAdapter3>().map_err(dev("adapter memory queries"))?;

            let mut architecture = D3D12_FEATURE_DATA_ARCHITECTURE::default();
            let unified = device
                .CheckFeatureSupport(D3D12_FEATURE_ARCHITECTURE, &mut architecture as *mut _ as *mut c_void, size_of::<D3D12_FEATURE_DATA_ARCHITECTURE>() as u32)
                .is_ok()
                && architecture.UMA.as_bool();

            let mut budget = options.card_budget_bytes;
            if budget == 0 {
                let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                budget = match adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) {
                    Ok(()) if info.Budget > 0 => info.Budget,
                    _ => u64::MAX,
                };
            }

            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .map_err(dev("command queue"))?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(dev("fence"))?;
            let allocator = || device.CreateCommandAllocator::<ID3D12CommandAllocator>(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(dev("command allocator"));
            let allocators = [allocator()?, allocator()?];
            let upload_allocator = allocator()?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocators[0], None).map_err(dev("command list"))?;
            list.Close().map_err(dev("command list"))?;
            let upload_list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &upload_allocator, None).map_err(dev("command list"))?;
            upload_list.Close().map_err(dev("command list"))?;
            let root = root_signature(&device)?;

            let rtv_heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
                .map_err(dev("descriptor heap"))?;
            let srv_heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: MAX_TEXTURES as u32 + 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    ..Default::default()
                })
                .map_err(dev("descriptor heap"))?;
            let srv_step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);

            let target_desc = texture_desc(options.width, options.height, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET);
            let target_bytes = device.GetResourceAllocationInfo(0, &[target_desc]).SizeInBytes;
            if target_bytes > budget {
                return Err(GfxError::OutOfBudget(format!("the render target needs {target_bytes} bytes of a {budget} byte budget")));
            }
            let clear = D3D12_CLEAR_VALUE { Format: FORMAT, Anonymous: D3D12_CLEAR_VALUE_0 { Color: [0.0, 0.0, 0.0, 1.0] } };
            let mut target: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(&heap(D3D12_HEAP_TYPE_DEFAULT), D3D12_HEAP_FLAG_NONE, &target_desc, D3D12_RESOURCE_STATE_COPY_SOURCE, Some(&clear), &mut target)
                .map_err(dev("render target"))?;
            let target = target.ok_or_else(|| GfxError::Device("render target creation returned nothing".into()))?;
            device.CreateRenderTargetView(&target, None, rtv_heap.GetCPUDescriptorHandleForHeapStart());

            // The depth buffer every frame draws against.
            let dsv_heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: 1, ..Default::default() })
                .map_err(dev("descriptor heap"))?;
            let mut depth_desc = texture_desc(options.width, options.height, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL);
            depth_desc.Format = DEPTH_FORMAT;
            let depth_bytes = device.GetResourceAllocationInfo(0, &[depth_desc]).SizeInBytes;
            if target_bytes + depth_bytes > budget {
                return Err(GfxError::OutOfBudget(format!("the render and depth targets need {} bytes of a {budget} byte budget", target_bytes + depth_bytes)));
            }
            let target_bytes = target_bytes + depth_bytes;
            let depth_clear = D3D12_CLEAR_VALUE { Format: DEPTH_FORMAT, Anonymous: D3D12_CLEAR_VALUE_0 { DepthStencil: D3D12_DEPTH_STENCIL_VALUE { Depth: 1.0, Stencil: 0 } } };
            let mut depth: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(&heap(D3D12_HEAP_TYPE_DEFAULT), D3D12_HEAP_FLAG_NONE, &depth_desc, D3D12_RESOURCE_STATE_DEPTH_WRITE, Some(&depth_clear), &mut depth)
                .map_err(dev("depth target"))?;
            let depth = depth.ok_or_else(|| GfxError::Device("depth target creation returned nothing".into()))?;
            device.CreateDepthStencilView(&depth, None, dsv_heap.GetCPUDescriptorHandleForHeapStart());

            let mut tearing = false;
            let window = if options.headless {
                None
            } else {
                let window = Self::open_window(&factory, &queue, &options, &mut tearing)?;
                Some(window)
            };

            let stats = GfxStats {
                adapter: chosen.name,
                vendor_id: chosen.vendor,
                unified_memory: unified,
                software: chosen.software,
                headless: options.headless,
                tearing,
                width: options.width,
                height: options.height,
                card_committed_bytes: target_bytes,
                card_peak_bytes: target_bytes,
                card_budget_bytes: budget,
                ..Default::default()
            };
            let mut gfx = Self {
                owner: GetCurrentThreadId(),
                options,
                cache,
                adapter,
                device,
                queue,
                fence,
                fence_value: 0,
                allocators,
                slot_fence: [0; 2],
                list,
                upload_allocator,
                upload_list,
                root,
                rtv_heap,
                dsv_heap,
                _depth: depth,
                srv_heap,
                srv_step,
                target,
                window,
                pipelines: Vec::new(),
                buffers: Vec::new(),
                index_buffers: Vec::new(),
                textures: Vec::new(),
                frame_open: false,
                bound: Bound::default(),
                frame: 0,
                last_present: None,
                last_frame_ns: 0,
                draws_last_frame: 0,
                times: FrameTimes::default(),
                stats,
            };
            // Texture zero is opaque white, bound whenever the guest binds none.
            gfx.place_texture(1, 1, &[255, 255, 255, 255])?;
            Ok(gfx)
        }
    }

    unsafe fn open_window(factory: &IDXGIFactory4, queue: &ID3D12CommandQueue, options: &GfxOptions, tearing: &mut bool) -> Result<Window> {
        // SAFETY: window and swap chain creation on the calling thread with
        // live descriptors; the window procedure is this crate's.
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None).map_err(dev("module handle"))?.into();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: w!("OrionGfxWindow"),
                ..Default::default()
            };
            // A second device in the same process finds the class registered.
            RegisterClassExW(&class);
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut rect = RECT { left: 0, top: 0, right: options.width as i32, bottom: options.height as i32 };
            AdjustWindowRect(&mut rect, style, false).map_err(dev("window size"))?;
            let title: Vec<u16> = options.title.encode_utf16().chain(std::iter::once(0)).collect();
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("OrionGfxWindow"),
                windows::core::PCWSTR(title.as_ptr()),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                rect.right - rect.left,
                rect.bottom - rect.top,
                None,
                None,
                Some(instance),
                None,
            )
            .map_err(dev("window"))?;
            CLOSE_REQUESTED.store(false, Ordering::Relaxed);

            if let Ok(factory5) = factory.cast::<IDXGIFactory5>() {
                let mut allowed = windows::core::BOOL(0);
                *tearing = factory5
                    .CheckFeatureSupport(DXGI_FEATURE_PRESENT_ALLOW_TEARING, &mut allowed as *mut _ as *mut c_void, size_of::<windows::core::BOOL>() as u32)
                    .is_ok()
                    && allowed.as_bool();
            }
            let mut flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32;
            if *tearing {
                flags |= DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32;
            }
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: options.width,
                Height: options.height,
                Format: FORMAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Flags: flags,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForHwnd(queue, hwnd, &desc, None, None).map_err(dev("swap chain"))?;
            // Alt+Enter would change the mode behind the guest's back.
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            let swap: IDXGISwapChain3 = swap.cast().map_err(dev("swap chain"))?;
            // One queued frame: input reaches the screen a frame sooner.
            let _ = swap.SetMaximumFrameLatency(1);
            let waitable = swap.GetFrameLatencyWaitableObject();
            let buffers = (0..2).map(|i| swap.GetBuffer::<ID3D12Resource>(i).map_err(dev("back buffer"))).collect::<Result<Vec<_>>>()?;
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Ok(Window { hwnd, swap, buffers, waitable })
        }
    }

    /// Makes the calling thread the owner. For the host, once the thread that
    /// opened the device has ended and its work has to be read or released.
    pub fn adopt(&mut self) {
        // SAFETY: a plain query.
        self.owner = unsafe { GetCurrentThreadId() };
    }

    fn on_thread(&self) -> Result<()> {
        // SAFETY: a plain query.
        if unsafe { GetCurrentThreadId() } == self.owner { Ok(()) } else { Err(GfxError::WrongThread) }
    }

    /// Turns a failed device call into the right error, with whatever the
    /// device recorded when it was removed.
    fn failure(&mut self, what: &str, error: windows::core::Error) -> GfxError {
        // SAFETY: plain queries on a live device.
        let reason = unsafe { self.device.GetDeviceRemovedReason() };
        let Err(reason) = reason else { return dev(what)(error) };
        let mut text = format!("{what}: removed with {:#010x} {}", reason.code().0, reason.message());
        if let Ok(data) = self.device.cast::<ID3D12DeviceRemovedExtendedData>() {
            // SAFETY: the list the device returns stays valid while it lives;
            // each node is read once and never written.
            unsafe {
                if let Ok(output) = data.GetAutoBreadcrumbsOutput() {
                    let mut node = output.pHeadAutoBreadcrumbNode;
                    let mut lists = 0;
                    while !node.is_null() && lists < 8 {
                        let n = &*node;
                        let done = if n.pLastBreadcrumbValue.is_null() { 0 } else { *n.pLastBreadcrumbValue };
                        text.push_str(&format!("; list {lists}: {done} of {} operations finished", n.BreadcrumbCount));
                        node = n.pNext;
                        lists += 1;
                    }
                    if lists == 0 {
                        text.push_str("; no command list was in flight");
                    }
                }
            }
        }
        self.stats.removal = Some(text.clone());
        GfxError::DeviceLost(text)
    }

    fn wait_for(&mut self, value: u64) -> Result<()> {
        // SAFETY: plain calls on a live fence; a null event blocks the call.
        unsafe {
            if self.fence.GetCompletedValue() >= value {
                return Ok(());
            }
            let started = Instant::now();
            let result = self.fence.SetEventOnCompletion(value, HANDLE::default());
            self.stats.wait_ms += started.elapsed().as_secs_f64() * 1e3;
            result.map_err(|e| self.failure("fence wait", e))
        }
    }

    fn signal(&mut self) -> Result<u64> {
        self.fence_value += 1;
        // SAFETY: plain call on live objects.
        unsafe { self.queue.Signal(&self.fence, self.fence_value) }.map_err(|e| self.failure("queue signal", e))?;
        Ok(self.fence_value)
    }

    /// Records with the upload list, runs it and waits for it to finish.
    fn run_upload(&mut self, record: impl FnOnce(&ID3D12GraphicsCommandList)) -> Result<()> {
        // SAFETY: the upload list is only used here, and the previous use has
        // finished because every use waits before returning.
        unsafe {
            self.upload_allocator.Reset().map_err(|e| self.failure("allocator reset", e))?;
            self.upload_list.Reset(&self.upload_allocator, None).map_err(|e| self.failure("list reset", e))?;
            record(&self.upload_list);
            self.upload_list.Close().map_err(|e| self.failure("list close", e))?;
            let list: ID3D12CommandList = self.upload_list.cast().map_err(dev("command list"))?;
            self.queue.ExecuteCommandLists(&[Some(list)]);
        }
        let value = self.signal()?;
        self.wait_for(value)
    }

    fn reserve(&mut self, bytes: u64, what: &str) -> Result<()> {
        let after = self.stats.card_committed_bytes.saturating_add(bytes);
        if after > self.stats.card_budget_bytes {
            self.stats.card_refusals += 1;
            return Err(GfxError::OutOfBudget(format!(
                "{what} needs {bytes} bytes; {} of {} are committed",
                self.stats.card_committed_bytes, self.stats.card_budget_bytes
            )));
        }
        self.stats.card_committed_bytes = after;
        self.stats.card_peak_bytes = self.stats.card_peak_bytes.max(after);
        Ok(())
    }

    fn committed(&mut self, kind: D3D12_HEAP_TYPE, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES, what: &str) -> Result<ID3D12Resource> {
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: the descriptors and the out value are live locals.
        unsafe { self.device.CreateCommittedResource(&heap(kind), D3D12_HEAP_FLAG_NONE, desc, state, None, &mut resource) }
            .map_err(|e| self.failure(what, e))?;
        resource.ok_or_else(|| GfxError::Device(format!("{what}: creation returned nothing")))
    }

    fn fill(&mut self, resource: &ID3D12Resource, write: impl FnOnce(*mut u8)) -> Result<()> {
        let mut data = std::ptr::null_mut();
        // SAFETY: the buffer is on a mappable heap; `write` stays inside it.
        unsafe {
            resource.Map(0, None, Some(&mut data)).map_err(|e| self.failure("map", e))?;
            write(data as *mut u8);
            resource.Unmap(0, None);
        }
        Ok(())
    }

    /// Compiles one stage, or takes its bytecode from the cache.
    fn shader(&mut self, source: &str, target: PCSTR, tag: &[u8]) -> Result<Vec<u8>> {
        if source.is_empty() || source.len() > MAX_SOURCE_BYTES {
            return Err(GfxError::BadArgument(format!("a shader source of {} bytes", source.len())));
        }
        let key = hash::key(&[tag, source.as_bytes()]);
        if let Some(code) = self.cache.get("dxbc", &key) {
            self.stats.shader_cache_hits += 1;
            return Ok(code);
        }
        let started = Instant::now();
        let code = compile(source, target)?;
        self.stats.compile_ms += started.elapsed().as_secs_f64() * 1e3;
        self.stats.shaders_compiled += 1;
        self.cache.put("dxbc", &key, &code);
        Ok(code)
    }

    fn build_pipeline(&self, vs: &[u8], ps: &[u8], flags: u32, cached: &[u8]) -> windows::core::Result<ID3D12PipelineState> {
        let element = |name: PCSTR, format: DXGI_FORMAT, offset: u32| D3D12_INPUT_ELEMENT_DESC {
            SemanticName: name,
            SemanticIndex: 0,
            Format: format,
            InputSlot: 0,
            AlignedByteOffset: offset,
            InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        };
        let layout = [
            element(s!("POSITION"), DXGI_FORMAT_R32G32B32_FLOAT, 0),
            element(s!("COLOR"), DXGI_FORMAT_R32G32B32A32_FLOAT, 12),
            element(s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, 28),
        ];
        let bytecode = |code: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr() as *const c_void, BytecodeLength: code.len() };
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            // SAFETY: a borrowed copy of the pointer in a wrapper that never
            // drops it; the description does not outlive `self.root`.
            pRootSignature: unsafe { transmute_copy(&self.root) },
            VS: bytecode(vs),
            PS: bytecode(ps),
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: if flags & pf::CULL_BACK != 0 { D3D12_CULL_MODE_BACK } else { D3D12_CULL_MODE_NONE }, DepthClipEnable: true.into(), ..Default::default() },
            InputLayout: D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: layout.as_ptr(), NumElements: layout.len() as u32 },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            CachedPSO: D3D12_CACHED_PIPELINE_STATE {
                pCachedBlob: if cached.is_empty() { std::ptr::null() } else { cached.as_ptr() as *const c_void },
                CachedBlobSizeInBytes: cached.len(),
            },
            ..Default::default()
        };
        desc.RTVFormats[0] = FORMAT;
        desc.BlendState.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
        desc.DSVFormat = DEPTH_FORMAT;
        desc.DepthStencilState = D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: (flags & (pf::DEPTH_TEST | pf::DEPTH_WRITE) != 0).into(),
            DepthWriteMask: if flags & pf::DEPTH_WRITE != 0 { D3D12_DEPTH_WRITE_MASK_ALL } else { D3D12_DEPTH_WRITE_MASK_ZERO },
            DepthFunc: if flags & pf::DEPTH_TEST != 0 { D3D12_COMPARISON_FUNC_LESS } else { D3D12_COMPARISON_FUNC_ALWAYS },
            ..Default::default()
        };
        if flags & (pf::BLEND_ALPHA | pf::BLEND_ADDITIVE) != 0 {
            let additive = flags & pf::BLEND_ADDITIVE != 0;
            let blend = &mut desc.BlendState.RenderTarget[0];
            blend.BlendEnable = true.into();
            blend.SrcBlend = if additive { D3D12_BLEND_ONE } else { D3D12_BLEND_SRC_ALPHA };
            blend.DestBlend = if additive { D3D12_BLEND_ONE } else { D3D12_BLEND_INV_SRC_ALPHA };
            blend.BlendOp = D3D12_BLEND_OP_ADD;
            blend.SrcBlendAlpha = D3D12_BLEND_ONE;
            blend.DestBlendAlpha = if additive { D3D12_BLEND_ONE } else { D3D12_BLEND_INV_SRC_ALPHA };
            blend.BlendOpAlpha = D3D12_BLEND_OP_ADD;
        }
        // SAFETY: every pointer in the description is live for the call.
        unsafe { self.device.CreateGraphicsPipelineState(&desc) }
    }

    /// A pipeline from a vertex and a pixel program, each with entry `main`.
    /// Ids start at 1.
    pub fn create_pipeline(&mut self, vertex_source: &str, pixel_source: &str) -> Result<u32> {
        self.create_pipeline_with(vertex_source, pixel_source, 0)
    }

    /// As [`Self::create_pipeline`], with depth, blending and culling chosen
    /// by [`cmd::pipeline_flags`].
    pub fn create_pipeline_with(&mut self, vertex_source: &str, pixel_source: &str, flags: u32) -> Result<u32> {
        self.on_thread()?;
        if flags & !pf::ALL != 0 || flags & pf::BLEND_ALPHA != 0 && flags & pf::BLEND_ADDITIVE != 0 {
            return Err(GfxError::BadArgument(format!("pipeline flags {flags:#x}")));
        }
        if self.pipelines.len() >= MAX_PIPELINES {
            return Err(GfxError::BadArgument("too many pipelines".into()));
        }
        let vs = self.shader(vertex_source, s!("vs_5_0"), b"vs_5_0")?;
        let ps = self.shader(pixel_source, s!("ps_5_0"), b"ps_5_0")?;
        let key = hash::key(&[PIPELINE_LAYOUT, &flags.to_le_bytes(), &vs, &ps]);
        let started = Instant::now();
        let mut state = None;
        if let Some(blob) = self.cache.get("pso", &key) {
            match self.build_pipeline(&vs, &ps, flags, &blob) {
                Ok(pipeline) => {
                    self.stats.pipelines_from_cache += 1;
                    state = Some(pipeline);
                }
                // A blob from another driver or adapter: forget it.
                Err(_) => {
                    self.cache.reject("pso", &key);
                    self.stats.pipeline_blobs_rejected += 1;
                }
            }
        }
        let state = match state {
            Some(state) => state,
            None => {
                let pipeline = self.build_pipeline(&vs, &ps, flags, &[]).map_err(|e| match self.failure("pipeline", e) {
                    GfxError::Device(text) => GfxError::BadArgument(format!("the stages do not form a pipeline ({text})")),
                    other => other,
                })?;
                self.stats.pipelines_cold += 1;
                // SAFETY: a plain query on a live pipeline.
                if let Ok(blob) = unsafe { pipeline.GetCachedBlob() } {
                    self.cache.put("pso", &key, blob_bytes(&blob));
                }
                pipeline
            }
        };
        self.stats.pipeline_ms += started.elapsed().as_secs_f64() * 1e3;
        self.pipelines.push(Pipeline { state });
        Ok(self.pipelines.len() as u32)
    }

    /// A vertex buffer from whole [`cmd::Vertex`] records. Ids start at 1.
    pub fn create_vertex_buffer(&mut self, data: &[u8]) -> Result<u32> {
        self.on_thread()?;
        if data.is_empty() || !data.len().is_multiple_of(cmd::VERTEX_BYTES) || data.len() > u32::MAX as usize {
            return Err(GfxError::BadArgument(format!("{} bytes are not whole vertices", data.len())));
        }
        if self.buffers.len() >= MAX_BUFFERS {
            return Err(GfxError::BadArgument("too many vertex buffers".into()));
        }
        let desc = buffer_desc(data.len() as u64);
        // SAFETY: a plain query with a live descriptor.
        let bytes = unsafe { self.device.GetResourceAllocationInfo(0, &[desc]) }.SizeInBytes;
        self.reserve(bytes, "a vertex buffer")?;
        let built = self.place_vertices(&desc, data, D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER);
        let resource = match built {
            Ok(resource) => resource,
            Err(e) => {
                self.stats.card_committed_bytes -= bytes;
                return Err(e);
            }
        };
        self.buffers.push(Buffer { resource, vertices: (data.len() / cmd::VERTEX_BYTES) as u32, bytes });
        Ok(self.buffers.len() as u32)
    }

    /// An index buffer of 32-bit indices. Ids start at 1.
    pub fn create_index_buffer(&mut self, data: &[u8]) -> Result<u32> {
        self.on_thread()?;
        if data.is_empty() || !data.len().is_multiple_of(4) || data.len() > u32::MAX as usize {
            return Err(GfxError::BadArgument(format!("{} bytes are not whole 32-bit indices", data.len())));
        }
        if self.index_buffers.len() >= MAX_BUFFERS {
            return Err(GfxError::BadArgument("too many index buffers".into()));
        }
        let highest = data.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).max().unwrap_or(0);
        let desc = buffer_desc(data.len() as u64);
        // SAFETY: a plain query with a live descriptor.
        let bytes = unsafe { self.device.GetResourceAllocationInfo(0, &[desc]) }.SizeInBytes;
        self.reserve(bytes, "an index buffer")?;
        let resource = match self.place_vertices(&desc, data, D3D12_RESOURCE_STATE_INDEX_BUFFER) {
            Ok(resource) => resource,
            Err(e) => {
                self.stats.card_committed_bytes -= bytes;
                return Err(e);
            }
        };
        self.index_buffers.push(IndexBuffer { resource, indices: (data.len() / 4) as u32, highest, bytes });
        Ok(self.index_buffers.len() as u32)
    }

    fn place_vertices(&mut self, desc: &D3D12_RESOURCE_DESC, data: &[u8], state: D3D12_RESOURCE_STATES) -> Result<ID3D12Resource> {
        let copy = |to: *mut u8| {
            // SAFETY: the mapped buffer is at least `data.len()` bytes.
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), to, data.len()) }
        };
        if self.stats.unified_memory {
            // Shared memory: the mappable heap is the card's memory already.
            let resource = self.committed(D3D12_HEAP_TYPE_UPLOAD, desc, D3D12_RESOURCE_STATE_GENERIC_READ, "vertex buffer")?;
            self.fill(&resource, copy)?;
            return Ok(resource);
        }
        let staging = self.committed(D3D12_HEAP_TYPE_UPLOAD, desc, D3D12_RESOURCE_STATE_GENERIC_READ, "staging buffer")?;
        self.fill(&staging, copy)?;
        let resource = self.committed(D3D12_HEAP_TYPE_DEFAULT, desc, D3D12_RESOURCE_STATE_COMMON, "vertex buffer")?;
        let (to, from) = (resource.clone(), staging.clone());
        self.run_upload(move |list| {
            // SAFETY: both resources are live and the same size.
            unsafe {
                list.ResourceBarrier(&[transition(&to, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST)]);
                list.CopyResource(&to, &from);
                list.ResourceBarrier(&[transition(&to, D3D12_RESOURCE_STATE_COPY_DEST, state)]);
            }
        })?;
        Ok(resource)
    }

    /// A texture from tightly packed 8-bit RGBA rows. Ids start at 1.
    pub fn create_texture(&mut self, width: u32, height: u32, rgba: &[u8]) -> Result<u32> {
        self.on_thread()?;
        if width == 0 || height == 0 || width > MAX_TEXTURE_SIDE || height > MAX_TEXTURE_SIDE {
            return Err(GfxError::BadArgument(format!("a {width}x{height} texture")));
        }
        if rgba.len() as u64 != u64::from(width) * u64::from(height) * 4 {
            return Err(GfxError::BadArgument(format!("{} bytes for a {width}x{height} texture", rgba.len())));
        }
        if self.textures.len() > MAX_TEXTURES {
            return Err(GfxError::BadArgument("too many textures".into()));
        }
        let slot = self.place_texture(width, height, rgba)?;
        Ok(slot)
    }

    /// Returns the guest-visible id: the index in `textures`, so the built-in
    /// white texture is 0 and is never handed out.
    fn place_texture(&mut self, width: u32, height: u32, rgba: &[u8]) -> Result<u32> {
        let desc = texture_desc(width, height, D3D12_RESOURCE_FLAG_NONE);
        // SAFETY: plain queries with live descriptors and out values.
        let (bytes, footprint, staging_bytes) = unsafe {
            let bytes = self.device.GetResourceAllocationInfo(0, &[desc]).SizeInBytes;
            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut total = 0u64;
            self.device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
            (bytes, footprint, total)
        };
        self.reserve(bytes, "a texture")?;
        let built = (|| {
            let staging = self.committed(D3D12_HEAP_TYPE_UPLOAD, &buffer_desc(staging_bytes), D3D12_RESOURCE_STATE_GENERIC_READ, "staging buffer")?;
            let pitch = footprint.Footprint.RowPitch as usize;
            let row = width as usize * 4;
            self.fill(&staging, |to| {
                for y in 0..height as usize {
                    // SAFETY: the staging buffer holds `height` rows of `pitch`
                    // bytes from the footprint's offset, and `row <= pitch`.
                    unsafe { std::ptr::copy_nonoverlapping(rgba.as_ptr().add(y * row), to.add(footprint.Offset as usize + y * pitch), row) }
                }
            })?;
            let texture = self.committed(D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_COPY_DEST, "texture")?;
            let (to, from) = (texture.clone(), staging.clone());
            self.run_upload(move |list| {
                let destination = D3D12_TEXTURE_COPY_LOCATION {
                    // SAFETY: borrowed pointers in wrappers that never drop.
                    pResource: unsafe { transmute_copy(&to) },
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                let source = D3D12_TEXTURE_COPY_LOCATION {
                    // SAFETY: as above.
                    pResource: unsafe { transmute_copy(&from) },
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
                };
                // SAFETY: both locations describe live resources.
                unsafe {
                    list.CopyTextureRegion(&destination, 0, 0, 0, &source, None);
                    list.ResourceBarrier(&[transition(&to, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)]);
                }
            })?;
            Ok(texture)
        })();
        let texture = match built {
            Ok(texture) => texture,
            Err(e) => {
                self.stats.card_committed_bytes -= bytes;
                return Err(e);
            }
        };
        let slot = self.textures.len();
        // SAFETY: the slot is inside the heap created with MAX_TEXTURES + 1.
        unsafe {
            let mut handle = self.srv_heap.GetCPUDescriptorHandleForHeapStart();
            handle.ptr += slot * self.srv_step as usize;
            self.device.CreateShaderResourceView(&texture, None, handle);
        }
        self.textures.push(Texture { _resource: texture, bytes });
        Ok(slot as u32)
    }

    fn texture_handle(&self, slot: u32) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        // SAFETY: a plain query on a live heap.
        let mut handle = unsafe { self.srv_heap.GetGPUDescriptorHandleForHeapStart() };
        handle.ptr += u64::from(slot) * u64::from(self.srv_step);
        handle
    }

    fn begin_frame(&mut self) -> Result<()> {
        if let Some(window) = &self.window {
            let started = Instant::now();
            // SAFETY: the handle belongs to the live swap chain. A second is
            // far longer than any frame; a stalled compositor must not hang us.
            unsafe { WaitForSingleObject(window.waitable, 1000) };
            self.stats.wait_ms += started.elapsed().as_secs_f64() * 1e3;
        }
        let slot = (self.frame % 2) as usize;
        self.wait_for(self.slot_fence[slot])?;
        let identity: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        // SAFETY: the slot's allocator is idle (its fence was just waited
        // for); every object recorded stays alive in `self` past the frame.
        unsafe {
            self.allocators[slot].Reset().map_err(|e| self.failure("allocator reset", e))?;
            self.list.Reset(&self.allocators[slot], None).map_err(|e| self.failure("list reset", e))?;
            let list = &self.list;
            list.ResourceBarrier(&[transition(&self.target, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
            let rtv = self.rtv_heap.GetCPUDescriptorHandleForHeapStart();
            let dsv = self.dsv_heap.GetCPUDescriptorHandleForHeapStart();
            list.OMSetRenderTargets(1, Some(&rtv), false, Some(&dsv));
            list.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None);
            list.RSSetViewports(&[D3D12_VIEWPORT { Width: self.options.width as f32, Height: self.options.height as f32, MaxDepth: 1.0, ..Default::default() }]);
            list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: self.options.width as i32, bottom: self.options.height as i32 }]);
            list.SetGraphicsRootSignature(&self.root);
            list.SetDescriptorHeaps(&[Some(self.srv_heap.clone())]);
            list.SetGraphicsRootDescriptorTable(1, self.texture_handle(0));
            list.SetGraphicsRoot32BitConstants(0, 16, identity.as_ptr() as *const c_void, 0);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        }
        self.frame_open = true;
        self.bound = Bound::default();
        Ok(())
    }

    /// Checks a whole command buffer against the current state without
    /// touching the device. Returns the state after it and its command count.
    fn check(&self, commands: &[u8]) -> Result<(Bound, u64)> {
        if commands.len() > cmd::MAX_COMMAND_BYTES {
            return Err(GfxError::BadArgument(format!("a command buffer of {} bytes", commands.len())));
        }
        // A new frame starts with nothing bound: what the last frame bound
        // does not carry over, and neither does its draw count.
        let mut bound = if self.frame_open { self.bound } else { Bound::default() };
        let mut at = 0;
        let mut count = 0u64;
        let word = |at: usize| u32::from_le_bytes([commands[at], commands[at + 1], commands[at + 2], commands[at + 3]]);
        while at < commands.len() {
            if commands.len() - at < 4 {
                return Err(GfxError::BadArgument(format!("{} stray bytes at offset {at}", commands.len() - at)));
            }
            let opcode = word(at);
            let payload = cmd::payload_bytes(opcode).ok_or_else(|| GfxError::BadArgument(format!("unknown command {opcode} at offset {at}")))?;
            let body = at + 4;
            if commands.len() - body < payload {
                return Err(GfxError::BadArgument(format!("command {opcode} at offset {at} is cut short")));
            }
            match opcode {
                cmd::PIPELINE => {
                    let id = word(body);
                    if id == 0 || id as usize > self.pipelines.len() {
                        return Err(GfxError::BadArgument(format!("pipeline {id} does not exist")));
                    }
                    bound.pipeline = true;
                }
                cmd::VERTICES => {
                    let id = word(body);
                    if id == 0 || id as usize > self.buffers.len() {
                        return Err(GfxError::BadArgument(format!("vertex buffer {id} does not exist")));
                    }
                    bound.vertices = Some(self.buffers[id as usize - 1].vertices);
                }
                cmd::TEXTURE => {
                    let id = word(body);
                    if id as usize >= self.textures.len() {
                        return Err(GfxError::BadArgument(format!("texture {id} does not exist")));
                    }
                }
                cmd::INDICES => {
                    let id = word(body);
                    if id == 0 || id as usize > self.index_buffers.len() {
                        return Err(GfxError::BadArgument(format!("index buffer {id} does not exist")));
                    }
                    let buffer = &self.index_buffers[id as usize - 1];
                    bound.indices = Some((buffer.indices, buffer.highest));
                }
                cmd::DRAW_INDEXED => {
                    let (count, first, instances, base) = (word(body), word(body + 4), word(body + 8), word(body + 12));
                    let (Some(vertices), Some((indices, highest))) = (bound.vertices.filter(|_| bound.pipeline), bound.indices) else {
                        return Err(GfxError::BadArgument(format!("the indexed draw at offset {at} has no pipeline, vertices or indices bound")));
                    };
                    if count == 0 || u64::from(first) + u64::from(count) > u64::from(indices) {
                        return Err(GfxError::BadArgument(format!("the indexed draw at offset {at} reads indices {first}..{} of {indices}", u64::from(first) + u64::from(count))));
                    }
                    if u64::from(base) + u64::from(highest) >= u64::from(vertices) {
                        return Err(GfxError::BadArgument(format!("the indexed draw at offset {at} reaches vertex {} of {vertices}", u64::from(base) + u64::from(highest))));
                    }
                    if instances == 0 || instances > MAX_INSTANCES {
                        return Err(GfxError::BadArgument(format!("the indexed draw at offset {at} asks for {instances} instances")));
                    }
                    bound.draws += 1;
                    if bound.draws > cmd::MAX_DRAWS_PER_FRAME {
                        return Err(GfxError::BadArgument("too many draws in one frame".into()));
                    }
                }
                cmd::DRAW => {
                    let (vertices, first, instances) = (word(body), word(body + 4), word(body + 8));
                    let Some(available) = bound.vertices.filter(|_| bound.pipeline) else {
                        return Err(GfxError::BadArgument(format!("the draw at offset {at} has no pipeline or no vertices bound")));
                    };
                    if vertices == 0 || u64::from(first) + u64::from(vertices) > u64::from(available) {
                        return Err(GfxError::BadArgument(format!("the draw at offset {at} reads vertices {first}..{} of {available}", u64::from(first) + u64::from(vertices))));
                    }
                    if instances == 0 || instances > MAX_INSTANCES {
                        return Err(GfxError::BadArgument(format!("the draw at offset {at} asks for {instances} instances")));
                    }
                    bound.draws += 1;
                    if bound.draws > cmd::MAX_DRAWS_PER_FRAME {
                        return Err(GfxError::BadArgument("too many draws in one frame".into()));
                    }
                }
                _ => {}
            }
            at = body + payload;
            count += 1;
        }
        Ok((bound, count))
    }

    /// Records a command buffer into the current frame. A buffer with any
    /// fault is refused whole: none of it reaches the device.
    pub fn submit(&mut self, commands: &[u8]) -> Result<()> {
        self.on_thread()?;
        let started = Instant::now();
        let (bound, count) = match self.check(commands) {
            Ok(checked) => {
                self.stats.check_ms += started.elapsed().as_secs_f64() * 1e3;
                checked
            }
            Err(e) => {
                self.stats.refused_buffers += 1;
                return Err(e);
            }
        };
        // Starting a frame may wait for the display or the card; that time is
        // counted as waiting, not as recording.
        let waited_before = self.stats.wait_ms;
        if !self.frame_open {
            self.begin_frame()?;
        }
        let waited = self.stats.wait_ms - waited_before;
        let word = |at: usize| u32::from_le_bytes([commands[at], commands[at + 1], commands[at + 2], commands[at + 3]]);
        let mut at = 0;
        while at < commands.len() {
            let opcode = word(at);
            let body = at + 4;
            let payload = cmd::payload_bytes(opcode).unwrap_or(0);
            // SAFETY: `check` proved every id, range and payload length used
            // here; the objects referenced live in `self` past the frame.
            unsafe {
                match opcode {
                    cmd::CLEAR => {
                        let mut colour = [0f32; 4];
                        for (i, c) in colour.iter_mut().enumerate() {
                            let v = f32::from_bits(word(body + i * 4));
                            *c = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
                        }
                        self.list.ClearRenderTargetView(self.rtv_heap.GetCPUDescriptorHandleForHeapStart(), &colour, None);
                        self.list.ClearDepthStencilView(self.dsv_heap.GetCPUDescriptorHandleForHeapStart(), D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None);
                    }
                    cmd::PIPELINE => self.list.SetPipelineState(&self.pipelines[word(body) as usize - 1].state),
                    cmd::VERTICES => {
                        let buffer = &self.buffers[word(body) as usize - 1];
                        self.list.IASetVertexBuffers(
                            0,
                            Some(&[D3D12_VERTEX_BUFFER_VIEW {
                                BufferLocation: buffer.resource.GetGPUVirtualAddress(),
                                SizeInBytes: buffer.vertices * cmd::VERTEX_BYTES as u32,
                                StrideInBytes: cmd::VERTEX_BYTES as u32,
                            }]),
                        );
                    }
                    cmd::CONSTANTS => self.list.SetGraphicsRoot32BitConstants(0, 16, commands[body..].as_ptr() as *const c_void, 0),
                    cmd::TEXTURE => self.list.SetGraphicsRootDescriptorTable(1, self.texture_handle(word(body))),
                    cmd::DRAW => self.list.DrawInstanced(word(body), word(body + 8), word(body + 4), 0),
                    cmd::INDICES => {
                        let buffer = &self.index_buffers[word(body) as usize - 1];
                        self.list.IASetIndexBuffer(Some(&D3D12_INDEX_BUFFER_VIEW { BufferLocation: buffer.resource.GetGPUVirtualAddress(), SizeInBytes: buffer.indices * 4, Format: DXGI_FORMAT_R32_UINT }));
                    }
                    cmd::DRAW_INDEXED => self.list.DrawIndexedInstanced(word(body), word(body + 8), word(body + 4), word(body + 12) as i32, 0),
                    _ => {}
                }
            }
            at = body + payload;
        }
        self.stats.draws += u64::from(bound.draws - self.bound.draws);
        self.stats.commands += count;
        self.bound = bound;
        self.stats.record_ms += (started.elapsed().as_secs_f64() * 1e3 - waited).max(0.0);
        Ok(())
    }

    /// Ends the frame and shows it. A frame with no commands is still a frame.
    pub fn present(&mut self) -> Result<FrameStats> {
        self.on_thread()?;
        if !self.frame_open {
            self.begin_frame()?;
        }
        let slot = (self.frame % 2) as usize;
        // SAFETY: closes and runs the frame's list; the back buffer index
        // comes from the live swap chain.
        unsafe {
            self.list.ResourceBarrier(&[transition(&self.target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            if let Some(window) = &self.window {
                let back = &window.buffers[window.swap.GetCurrentBackBufferIndex() as usize];
                self.list.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_DEST)]);
                self.list.CopyResource(back, &self.target);
                self.list.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PRESENT)]);
            }
            self.frame_open = false;
            self.list.Close().map_err(|e| self.failure("list close", e))?;
            let list: ID3D12CommandList = self.list.cast().map_err(dev("command list"))?;
            self.queue.ExecuteCommandLists(&[Some(list)]);
            if let Some(window) = &self.window {
                let started = Instant::now();
                let tear = self.stats.tearing && !self.options.vsync;
                let result = window.swap.Present(u32::from(self.options.vsync), if tear { DXGI_PRESENT_ALLOW_TEARING } else { DXGI_PRESENT(0) }).ok();
                self.stats.present_ms += started.elapsed().as_secs_f64() * 1e3;
                result.map_err(|e| self.failure("present", e))?;
            }
        }
        self.slot_fence[slot] = self.signal()?;
        // SAFETY: a plain query; a removed device shows here even when no
        // call above failed.
        if let Err(e) = unsafe { self.device.GetDeviceRemovedReason() } {
            return Err(self.failure("present", e));
        }
        self.pump();

        let now = Instant::now();
        if let Some(last) = self.last_present {
            self.last_frame_ns = now.duration_since(last).as_nanos() as u64;
            self.times.push(self.last_frame_ns);
        }
        self.last_present = Some(now);
        self.draws_last_frame = self.bound.draws;
        self.frame += 1;
        self.stats.frames = self.frame;
        Ok(self.frame_stats())
    }

    fn pump(&self) {
        if self.window.is_none() {
            return;
        }
        let mut message = MSG::default();
        // SAFETY: drains this thread's queue with a live out value.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    pub fn frame_stats(&self) -> FrameStats {
        FrameStats {
            frame: self.frame,
            last_frame_ns: self.last_frame_ns,
            card_committed_bytes: self.stats.card_committed_bytes,
            card_budget_bytes: self.stats.card_budget_bytes,
            width: self.options.width,
            height: self.options.height,
            close_requested: u32::from(self.window.is_some() && CLOSE_REQUESTED.load(Ordering::Relaxed)),
            draws_last_frame: self.draws_last_frame,
        }
    }

    /// The last presented frame as tightly packed RGBA rows.
    pub fn capture(&mut self) -> Result<Vec<u8>> {
        self.on_thread()?;
        if self.frame_open {
            return Err(GfxError::BadArgument("a frame is being recorded; present it first".into()));
        }
        let desc = texture_desc(self.options.width, self.options.height, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET);
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut total = 0u64;
        // SAFETY: a plain query with live out values.
        unsafe { self.device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total)) };
        let readback = self.committed(D3D12_HEAP_TYPE_READBACK, &buffer_desc(total), D3D12_RESOURCE_STATE_COPY_DEST, "readback buffer")?;
        self.wait_for(self.fence_value)?;
        let (to, from) = (readback.clone(), self.target.clone());
        self.run_upload(move |list| {
            let destination = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: borrowed pointers in wrappers that never drop.
                pResource: unsafe { transmute_copy(&to) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            };
            let source = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: as above.
                pResource: unsafe { transmute_copy(&from) },
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            // SAFETY: the target rests in the copy-source state between frames.
            unsafe { list.CopyTextureRegion(&destination, 0, 0, 0, &source, None) };
        })?;
        let (width, height) = (self.options.width as usize, self.options.height as usize);
        let mut pixels = vec![0u8; width * height * 4];
        let pitch = footprint.Footprint.RowPitch as usize;
        let mut data = std::ptr::null_mut();
        // SAFETY: the readback buffer holds `height` rows of `pitch` bytes
        // and `width * 4 <= pitch`.
        unsafe {
            readback.Map(0, None, Some(&mut data)).map_err(|e| self.failure("map", e))?;
            for y in 0..height {
                std::ptr::copy_nonoverlapping((data as *const u8).add(footprint.Offset as usize + y * pitch), pixels.as_mut_ptr().add(y * width * 4), width * 4);
            }
            readback.Unmap(0, None);
        }
        Ok(pixels)
    }

    /// What the system says this process holds on the card right now.
    pub fn system_usage_bytes(&self) -> Option<u64> {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: the out pointer is a live local.
        unsafe { self.adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.ok().map(|()| info.CurrentUsage)
    }

    pub fn stats(&self) -> GfxStats {
        let mut stats = self.stats.clone();
        stats.frame = self.times.summary(2);
        stats
    }

    pub fn cache_stats(&self) -> orion_core::cache::CacheStats {
        self.cache.stats()
    }

    /// Fault injection for the lab: asks the system to remove this device, so
    /// the recovery and diagnostics path can be exercised on demand. Only
    /// this process's device is affected.
    pub fn inject_removal(&mut self) -> Result<()> {
        self.on_thread()?;
        let device: ID3D12Device5 = self.device.cast().map_err(|_| GfxError::Unsupported("this system cannot remove a device on request".into()))?;
        // SAFETY: a plain call on a live device.
        unsafe { device.RemoveDevice() };
        Ok(())
    }
}

impl Drop for Gfx {
    fn drop(&mut self) {
        // The card must be done with every object before it is released.
        let _ = self.wait_for(self.fence_value);
        let held: u64 = self.buffers.iter().map(|b| b.bytes).sum::<u64>() + self.index_buffers.iter().map(|b| b.bytes).sum::<u64>() + self.textures.iter().map(|t| t.bytes).sum::<u64>();
        self.stats.card_committed_bytes = self.stats.card_committed_bytes.saturating_sub(held);
        if let Some(window) = self.window.take() {
            // SAFETY: the window was created by this value on this thread
            // when the thread check holds; elsewhere the call fails harmlessly.
            unsafe {
                let _ = DestroyWindow(window.hwnd);
            }
        }
    }
}

/// Programs and helpers shared by this crate's tests and the lab.
pub mod samples {
    use orion_abi::gfx as cmd;

    pub const VERTEX: &str = "cbuffer C : register(b0) { float4x4 m; };\n\
        struct I { float3 p : POSITION; float4 c : COLOR; float2 t : TEXCOORD; };\n\
        struct O { float4 p : SV_Position; float4 c : COLOR; float2 t : TEXCOORD; };\n\
        O main(I i) { O o; o.p = mul(m, float4(i.p, 1.0)); o.c = i.c; o.t = i.t; return o; }\n";
    pub const PIXEL: &str = "Texture2D tex : register(t0); SamplerState smp : register(s0);\n\
        struct O { float4 p : SV_Position; float4 c : COLOR; float2 t : TEXCOORD; };\n\
        float4 main(O i) : SV_Target { return i.c * tex.Sample(smp, i.t); }\n";

    pub fn vertices(list: &[([f32; 3], [f32; 4], [f32; 2])]) -> Vec<u8> {
        let mut out = Vec::with_capacity(list.len() * cmd::VERTEX_BYTES);
        for (position, colour, uv) in list {
            for value in position.iter().chain(colour).chain(uv) {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        out
    }

    /// Two triangles covering the whole target in one colour.
    pub fn full_quad(colour: [f32; 4]) -> Vec<u8> {
        let corner = |x: f32, y: f32| ([x, y, 0.0], colour, [(x + 1.0) / 2.0, (1.0 - y) / 2.0]);
        vertices(&[corner(-1.0, -1.0), corner(-1.0, 1.0), corner(1.0, 1.0), corner(-1.0, -1.0), corner(1.0, 1.0), corner(1.0, -1.0)])
    }

    #[derive(Default)]
    pub struct Commands(pub Vec<u8>);

    impl Commands {
        fn op(&mut self, opcode: u32) -> &mut Self {
            self.0.extend_from_slice(&opcode.to_le_bytes());
            self
        }
        fn word(&mut self, value: u32) -> &mut Self {
            self.0.extend_from_slice(&value.to_le_bytes());
            self
        }
        pub fn clear(&mut self, colour: [f32; 4]) -> &mut Self {
            self.op(cmd::CLEAR);
            for c in colour {
                self.0.extend_from_slice(&c.to_le_bytes());
            }
            self
        }
        pub fn pipeline(&mut self, id: u32) -> &mut Self {
            self.op(cmd::PIPELINE).word(id)
        }
        pub fn vertices(&mut self, id: u32) -> &mut Self {
            self.op(cmd::VERTICES).word(id)
        }
        pub fn texture(&mut self, id: u32) -> &mut Self {
            self.op(cmd::TEXTURE).word(id)
        }
        pub fn constants(&mut self, values: [f32; 16]) -> &mut Self {
            self.op(cmd::CONSTANTS);
            for v in values {
                self.0.extend_from_slice(&v.to_le_bytes());
            }
            self
        }
        pub fn draw(&mut self, vertices: u32, first: u32, instances: u32) -> &mut Self {
            self.op(cmd::DRAW).word(vertices).word(first).word(instances)
        }
        pub fn indices(&mut self, id: u32) -> &mut Self {
            self.op(cmd::INDICES).word(id)
        }
        pub fn draw_indexed(&mut self, indices: u32, first: u32, instances: u32, base_vertex: u32) -> &mut Self {
            self.op(cmd::DRAW_INDEXED).word(indices).word(first).word(instances).word(base_vertex)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::samples::*;
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("orion-gfx-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// One device per adapter serves the whole process, so the test that
    /// removes it must not overlap the others.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct Held(Gfx, #[allow(dead_code)] std::sync::MutexGuard<'static, ()>);
    impl std::ops::Deref for Held {
        type Target = Gfx;
        fn deref(&self) -> &Gfx {
            &self.0
        }
    }
    impl std::ops::DerefMut for Held {
        fn deref_mut(&mut self) -> &mut Gfx {
            &mut self.0
        }
    }

    fn open(cache: Option<&std::path::Path>, options: GfxOptions) -> Option<Held> {
        let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        match Gfx::open(options, DiskCache::new(cache)) {
            Ok(gfx) => Some(Held(gfx, guard)),
            Err(GfxError::Unsupported(why)) => {
                eprintln!("skipped: {why}");
                None
            }
            Err(e) => panic!("{e}"),
        }
    }

    fn small() -> GfxOptions {
        GfxOptions { width: 64, height: 64, ..Default::default() }
    }

    fn pixel(pixels: &[u8], x: usize, y: usize) -> [u8; 4] {
        let at = (y * 64 + x) * 4;
        [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
    }

    #[test]
    fn a_frame_reaches_the_target_with_the_colours_asked_for() {
        let Some(mut gfx) = open(None, small()) else { return };
        let pipeline = gfx.create_pipeline(VERTEX, PIXEL).unwrap();
        // The right half of the target, in green, over a blue clear.
        let half = vertices(&[
            ([0.0, -1.0, 0.0], [0.0, 1.0, 0.0, 1.0], [0.0, 0.0]),
            ([0.0, 1.0, 0.0], [0.0, 1.0, 0.0, 1.0], [0.0, 0.0]),
            ([1.0, 1.0, 0.0], [0.0, 1.0, 0.0, 1.0], [0.0, 0.0]),
            ([0.0, -1.0, 0.0], [0.0, 1.0, 0.0, 1.0], [0.0, 0.0]),
            ([1.0, 1.0, 0.0], [0.0, 1.0, 0.0, 1.0], [0.0, 0.0]),
            ([1.0, -1.0, 0.0], [0.0, 1.0, 0.0, 1.0], [0.0, 0.0]),
        ]);
        let buffer = gfx.create_vertex_buffer(&half).unwrap();
        let mut commands = Commands::default();
        commands.clear([0.0, 0.0, 1.0, 1.0]).pipeline(pipeline).vertices(buffer).draw(6, 0, 1);
        gfx.submit(&commands.0).unwrap();
        let stats = gfx.present().unwrap();
        assert_eq!((stats.frame, stats.draws_last_frame), (1, 1));
        let pixels = gfx.capture().unwrap();
        assert_eq!(pixel(&pixels, 8, 32), [0, 0, 255, 255]);
        assert_eq!(pixel(&pixels, 56, 32), [0, 255, 0, 255]);
    }

    /// A clockwise quad over x0..x1, the whole height, at one depth.
    fn slab(x0: f32, x1: f32, z: f32, colour: [f32; 4]) -> Vec<u8> {
        vertices(&[([x0, -1.0, z], colour, [0.0, 0.0]), ([x0, 1.0, z], colour, [0.0, 0.0]), ([x1, 1.0, z], colour, [0.0, 0.0]), ([x0, -1.0, z], colour, [0.0, 0.0]), ([x1, 1.0, z], colour, [0.0, 0.0]), ([x1, -1.0, z], colour, [0.0, 0.0])])
    }

    #[test]
    fn depth_keeps_the_nearer_surface_whatever_the_draw_order() {
        let Some(mut gfx) = open(None, small()) else { return };
        let plain = gfx.create_pipeline(VERTEX, PIXEL).unwrap();
        let depth = gfx.create_pipeline_with(VERTEX, PIXEL, pf::DEPTH_TEST | pf::DEPTH_WRITE).unwrap();
        let near = gfx.create_vertex_buffer(&slab(-1.0, 1.0, 0.2, [1.0, 0.0, 0.0, 1.0])).unwrap();
        let far = gfx.create_vertex_buffer(&slab(-1.0, 1.0, 0.8, [0.0, 1.0, 0.0, 1.0])).unwrap();
        let mut frame = |pipeline: u32, order: [u32; 2]| {
            let mut commands = Commands::default();
            commands.clear([0.0, 0.0, 0.0, 1.0]).pipeline(pipeline);
            for buffer in order {
                commands.vertices(buffer).draw(6, 0, 1);
            }
            gfx.submit(&commands.0).unwrap();
            gfx.present().unwrap();
            pixel(&gfx.capture().unwrap(), 32, 32)
        };
        // Near first, far second: with depth the near one stays.
        assert_eq!(frame(depth, [near, far]), [255, 0, 0, 255]);
        assert_eq!(frame(depth, [far, near]), [255, 0, 0, 255]);
        // Without depth the last draw wins.
        assert_eq!(frame(plain, [near, far]), [0, 255, 0, 255]);
        // Depth does not carry over from the frame before.
        assert_eq!(frame(depth, [far, far]), [0, 255, 0, 255]);
    }

    #[test]
    fn blending_mixes_with_what_is_already_drawn() {
        let Some(mut gfx) = open(None, small()) else { return };
        let alpha = gfx.create_pipeline_with(VERTEX, PIXEL, pf::BLEND_ALPHA).unwrap();
        let additive = gfx.create_pipeline_with(VERTEX, PIXEL, pf::BLEND_ADDITIVE).unwrap();
        assert!(gfx.create_pipeline_with(VERTEX, PIXEL, pf::BLEND_ALPHA | pf::BLEND_ADDITIVE).is_err());
        assert!(gfx.create_pipeline_with(VERTEX, PIXEL, 1 << 20).is_err());
        let veil = gfx.create_vertex_buffer(&slab(-1.0, 1.0, 0.0, [1.0, 1.0, 1.0, 0.5])).unwrap();
        let glow = gfx.create_vertex_buffer(&slab(-1.0, 1.0, 0.0, [0.5, 0.0, 0.5, 1.0])).unwrap();
        let mut commands = Commands::default();
        commands.clear([0.0, 0.0, 0.0, 1.0]).pipeline(alpha).vertices(veil).draw(6, 0, 1);
        gfx.submit(&commands.0).unwrap();
        gfx.present().unwrap();
        let mixed = pixel(&gfx.capture().unwrap(), 32, 32);
        assert!(mixed[..3].iter().all(|c| (126..=129).contains(c)), "{mixed:?}");
        let mut commands = Commands::default();
        commands.clear([0.25, 0.0, 0.0, 1.0]).pipeline(additive).vertices(glow).draw(6, 0, 1);
        gfx.submit(&commands.0).unwrap();
        gfx.present().unwrap();
        let added = pixel(&gfx.capture().unwrap(), 32, 32);
        assert!((190..=192).contains(&added[0]) && added[1] == 0 && (127..=128).contains(&added[2]), "{added:?}");
    }

    #[test]
    fn indexed_draws_share_vertices_and_are_checked() {
        let Some(mut gfx) = open(None, small()) else { return };
        let pipeline = gfx.create_pipeline_with(VERTEX, PIXEL, pf::CULL_BACK).unwrap();
        let green = [0.0, 1.0, 0.0, 1.0];
        let corners = gfx.create_vertex_buffer(&vertices(&[([0.0, -1.0, 0.0], green, [0.0, 0.0]), ([0.0, 1.0, 0.0], green, [0.0, 0.0]), ([1.0, 1.0, 0.0], green, [0.0, 0.0]), ([1.0, -1.0, 0.0], green, [0.0, 0.0])])).unwrap();
        let index = |list: &[u32]| list.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>();
        let front = gfx.create_index_buffer(&index(&[0, 1, 2, 0, 2, 3])).unwrap();
        let back = gfx.create_index_buffer(&index(&[0, 2, 1, 0, 3, 2])).unwrap();
        let beyond = gfx.create_index_buffer(&index(&[0, 1, 4])).unwrap();
        assert!(gfx.create_index_buffer(&[1, 2, 3]).is_err());
        let mut draw = |indices: u32, count: u32, first: u32, base: u32| {
            let mut commands = Commands::default();
            commands.clear([0.0, 0.0, 1.0, 1.0]).pipeline(pipeline).vertices(corners).indices(indices).draw_indexed(count, first, 1, base);
            gfx.submit(&commands.0).map(|()| {
                gfx.present().unwrap();
                let pixels = gfx.capture().unwrap();
                (pixel(&pixels, 8, 32), pixel(&pixels, 56, 32))
            })
        };
        assert_eq!(draw(front, 6, 0, 0).unwrap(), ([0, 0, 255, 255], [0, 255, 0, 255]));
        // The same triangles wound the other way face away and are skipped.
        assert_eq!(draw(back, 6, 0, 0).unwrap(), ([0, 0, 255, 255], [0, 0, 255, 255]));
        // Indices past the buffer, vertices past the buffer, shifted or not.
        assert!(draw(front, 7, 0, 0).is_err());
        assert!(draw(front, 3, 4, 0).is_err());
        assert!(draw(beyond, 3, 0, 0).is_err());
        assert!(draw(front, 6, 0, 1).is_err());
        let mut commands = Commands::default();
        commands.pipeline(pipeline).vertices(corners).draw_indexed(6, 0, 1, 0);
        assert!(gfx.submit(&commands.0).is_err());
        assert_eq!(gfx.stats().refused_buffers, 5);
    }

    #[test]
    fn each_frame_starts_with_nothing_bound() {
        let Some(mut gfx) = open(None, small()) else { return };
        let pipeline = gfx.create_pipeline(VERTEX, PIXEL).unwrap();
        let quad = gfx.create_vertex_buffer(&full_quad([1.0; 4])).unwrap();
        let mut first = Commands::default();
        first.pipeline(pipeline).vertices(quad).draw(6, 0, 1).draw(6, 0, 1);
        // What one frame bound must not let the next frame draw unbound.
        let mut unbound = Commands::default();
        unbound.draw(6, 0, 1);
        for frame in 1..=3 {
            gfx.submit(&first.0).unwrap();
            // Within a frame, state carries from one buffer to the next.
            gfx.submit(&unbound.0).unwrap();
            let stats = gfx.present().unwrap();
            assert_eq!((stats.frame, stats.draws_last_frame), (frame, 3));
            assert!(matches!(gfx.submit(&unbound.0), Err(GfxError::BadArgument(_))));
        }
        assert_eq!(gfx.stats().draws, 9);
    }

    #[test]
    fn textures_and_constants_reach_the_shaders() {
        let Some(mut gfx) = open(None, small()) else { return };
        let pipeline = gfx.create_pipeline(VERTEX, PIXEL).unwrap();
        let quad = gfx.create_vertex_buffer(&full_quad([1.0, 1.0, 1.0, 1.0])).unwrap();
        let red = gfx.create_texture(2, 2, &[255, 0, 0, 255].repeat(4)).unwrap();
        assert_eq!(red, 1);
        // Shrink the quad to the middle half of the target.
        let mut scale = [0f32; 16];
        (scale[0], scale[5], scale[10], scale[15]) = (0.5, 0.5, 1.0, 1.0);
        let mut commands = Commands::default();
        commands.clear([0.0, 0.0, 0.0, 1.0]).pipeline(pipeline).vertices(quad).texture(red).constants(scale).draw(6, 0, 1);
        gfx.submit(&commands.0).unwrap();
        gfx.present().unwrap();
        let pixels = gfx.capture().unwrap();
        assert_eq!(pixel(&pixels, 32, 32), [255, 0, 0, 255]);
        assert_eq!(pixel(&pixels, 4, 4), [0, 0, 0, 255]);
    }

    #[test]
    fn faulty_command_buffers_are_refused_whole() {
        let Some(mut gfx) = open(None, small()) else { return };
        let pipeline = gfx.create_pipeline(VERTEX, PIXEL).unwrap();
        let quad = gfx.create_vertex_buffer(&full_quad([1.0; 4])).unwrap();
        let bad = |gfx: &mut Gfx, build: &dyn Fn(&mut Commands)| {
            let mut commands = Commands::default();
            // A white clear first: if any of a refused buffer ran, it shows.
            commands.clear([1.0; 4]);
            build(&mut commands);
            assert!(matches!(gfx.submit(&commands.0), Err(GfxError::BadArgument(_))));
        };
        bad(&mut gfx, &|c| { c.draw(3, 0, 1); });
        bad(&mut gfx, &|c| { c.pipeline(pipeline).draw(3, 0, 1); });
        bad(&mut gfx, &|c| { c.pipeline(pipeline).vertices(quad).draw(7, 0, 1); });
        bad(&mut gfx, &|c| { c.pipeline(pipeline).vertices(quad).draw(3, 4, 1); });
        bad(&mut gfx, &|c| { c.pipeline(pipeline).vertices(quad).draw(3, u32::MAX, 1); });
        bad(&mut gfx, &|c| { c.pipeline(pipeline).vertices(quad).draw(3, 0, 0); });
        bad(&mut gfx, &|c| { c.pipeline(9); });
        bad(&mut gfx, &|c| { c.vertices(0); });
        bad(&mut gfx, &|c| { c.texture(5); });
        bad(&mut gfx, &|c| c.0.extend_from_slice(&99u32.to_le_bytes()));
        bad(&mut gfx, &|c| c.0.extend_from_slice(&[cmd::DRAW as u8, 0, 0, 0, 1, 2]));
        bad(&mut gfx, &|c| c.0.push(7));
        assert_eq!(gfx.stats().refused_buffers, 12);
        let mut commands = Commands::default();
        commands.clear([0.0, 0.0, 0.0, 1.0]);
        gfx.submit(&commands.0).unwrap();
        gfx.present().unwrap();
        assert_eq!(pixel(&gfx.capture().unwrap(), 10, 10), [0, 0, 0, 255]);
        assert!(matches!(gfx.create_pipeline("float4 main() : SV_Position { return nonsense; }", PIXEL), Err(GfxError::Compile(_))));
        assert!(matches!(gfx.create_vertex_buffer(&[0u8; 35]), Err(GfxError::BadArgument(_))));
        assert!(matches!(gfx.create_texture(2, 2, &[0u8; 15]), Err(GfxError::BadArgument(_))));
    }

    #[test]
    fn the_card_budget_refuses_what_does_not_fit_and_keeps_running() {
        let Some(mut gfx) = open(None, GfxOptions { card_budget_bytes: 4 << 20, ..small() }) else { return };
        let before = gfx.stats().card_committed_bytes;
        let big = vec![0u8; 512 * 512 * 4];
        let mut made = 0;
        let refused = loop {
            match gfx.create_texture(512, 512, &big) {
                Ok(_) => made += 1,
                Err(e) => break e,
            }
            assert!(made < 16, "the budget never refused");
        };
        assert!(matches!(refused, GfxError::OutOfBudget(_)), "{refused}");
        let stats = gfx.stats();
        assert!(stats.card_committed_bytes <= 4 << 20 && stats.card_committed_bytes > before);
        assert_eq!(stats.card_refusals, 1);
        gfx.present().unwrap();
    }

    #[test]
    fn a_second_run_takes_shaders_and_pipelines_from_disk() {
        let dir = scratch("cache");
        let Some(mut first) = open(Some(&dir), small()) else { return };
        first.create_pipeline(VERTEX, PIXEL).unwrap();
        let cold = first.stats();
        assert_eq!((cold.shaders_compiled, cold.shader_cache_hits, cold.pipelines_cold, cold.pipelines_from_cache), (2, 0, 1, 0));
        drop(first);

        let mut second = open(Some(&dir), small()).unwrap();
        let pipeline = second.create_pipeline(VERTEX, PIXEL).unwrap();
        let warm = second.stats();
        assert_eq!((warm.shaders_compiled, warm.shader_cache_hits, warm.pipelines_cold, warm.pipelines_from_cache), (0, 2, 0, 1));
        // The pipeline from disk draws like a fresh one.
        let quad = second.create_vertex_buffer(&full_quad([1.0, 0.0, 1.0, 1.0])).unwrap();
        let mut commands = Commands::default();
        commands.pipeline(pipeline).vertices(quad).draw(6, 0, 1);
        second.submit(&commands.0).unwrap();
        second.present().unwrap();
        assert_eq!(pixel(&second.capture().unwrap(), 20, 40), [255, 0, 255, 255]);
        drop(second);

        // Damage every stored pipeline blob: the driver's refusal must end in
        // a cold build, not an error.
        let mut damaged = 0;
        for entry in walk(&dir) {
            if entry.to_string_lossy().contains("pso") {
                let mut bytes = std::fs::read(&entry).unwrap();
                let end = bytes.len();
                for b in &mut bytes[end / 2..] {
                    *b ^= 0x5a;
                }
                std::fs::write(&entry, bytes).unwrap();
                damaged += 1;
            }
        }
        assert!(damaged > 0, "no pipeline blob was stored under {}", dir.display());
        let mut third = open(Some(&dir), small()).unwrap();
        third.create_pipeline(VERTEX, PIXEL).unwrap();
        let stats = third.stats();
        assert_eq!((stats.pipelines_cold, stats.pipelines_from_cache), (1, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() { out.extend(walk(&path)) } else { out.push(path) }
        }
        out
    }

    #[test]
    fn other_threads_are_turned_away() {
        let Some(mut gfx) = open(None, small()) else { return };
        let inner: &mut Gfx = &mut gfx;
        let result = std::thread::scope(|s| s.spawn(|| inner.present().map(|_| ())).join().unwrap());
        assert!(matches!(result, Err(GfxError::WrongThread)));
        gfx.present().unwrap();
    }

    #[test]
    fn a_removed_device_is_reported_with_its_diagnostics() {
        let Some(mut gfx) = open(None, GfxOptions { removal_diagnostics: true, ..small() }) else { return };
        gfx.present().unwrap();
        if gfx.inject_removal().is_err() {
            return;
        }
        let mut lost = None;
        for _ in 0..4 {
            if let Err(e) = gfx.present() {
                lost = Some(e);
                break;
            }
        }
        let lost = lost.expect("the removed device kept presenting");
        assert!(matches!(lost, GfxError::DeviceLost(_)), "{lost}");
        assert!(gfx.stats().removal.is_some());
    }

    #[test]
    fn a_window_presents_and_paces_frames() {
        let Some(mut gfx) = open(None, GfxOptions { width: 320, height: 180, headless: false, vsync: true, ..Default::default() }) else { return };
        let mut commands = Commands::default();
        commands.clear([0.1, 0.0, 0.2, 1.0]);
        for _ in 0..20 {
            gfx.submit(&commands.0).unwrap();
            assert_eq!(gfx.present().unwrap().close_requested, 0);
        }
        let stats = gfx.stats();
        assert_eq!(stats.frames, 20);
        let frame = stats.frame.expect("frame times");
        // Paced by the display: nowhere near an unthrottled loop.
        assert!(frame.median_ms > 1.0, "{frame:?}");
        assert_eq!(pixel_at(&gfx.capture().unwrap(), 320, 5, 5), [26, 0, 51, 255]);
    }

    fn pixel_at(pixels: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
        let at = (y * width + x) * 4;
        [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
    }
}
