//! The compute passes of traced lighting and the memory they work in, made only while one is on.
//! Adapted from larp-more-better v0.9.1 (`crates/larp-gpu/src/pt/gpu.rs`, GPL-3.0-or-later),
//! with one set of textures for all frames, descriptor heaps of its own and no counters read back.

use super::camera::WORDS;
use crate::host::{Host, HostList, transition};
use crate::hostmem::Pool;
use std::mem::ManuallyDrop;
use std::sync::{Arc, OnceLock};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

pub(super) const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATES(
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0,
);
const UAV: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
/// Frames that may be in flight at once; one more is refused, not waited for.
const RING: usize = 16;
const CONSTANT_BYTES: u64 = 256;
const _: () = assert!(WORDS * 4 <= CONSTANT_BYTES as usize);
/// Where the half-resolution passes' own words begin in the constants.
const HALF_WORDS_AT: u64 = 48 * 4;
/// The counters the shaders add to. Nobody reads them; the root signatures want a buffer.
const COUNTER_BYTES: u64 = 256;
/// A slot's descriptors: four of the pass that traces, five of the one behind it.
const VIEWS: usize = 9;
const SECOND: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(super) enum Shader {
    Occlusion,
    HalfTrace,
    HalfApply,
    Filter,
    Contact,
    Sun,
}

const SHADERS: [(&str, &[u8]); 6] = [
    ("ambient occlusion", include_bytes!("shaders/pt_standalone_ao.dxil")),
    ("half-resolution ambient occlusion", include_bytes!("shaders/pt_ao_trace.dxil")),
    ("half-resolution ambient occlusion, applied", include_bytes!("shaders/pt_ao_apply.dxil")),
    ("filter", include_bytes!("shaders/filter.dxil")),
    ("contact shading", include_bytes!("shaders/pt_contact_ao.dxil")),
    ("sun shadows", include_bytes!("shaders/pt_sun_shadow.dxil")),
];

pub(super) struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

/// A shader's pipeline, made once: a driver that refuses it is not asked every frame.
pub(super) fn pass(device: &ID3D12Device, shader: Shader) -> Option<&'static Pass> {
    static MADE: [OnceLock<Option<Pass>>; SHADERS.len()] = [const { OnceLock::new() }; SHADERS.len()];
    MADE[shader as usize]
        .get_or_init(|| {
            let (name, code) = SHADERS[shader as usize];
            make_pass(device, code)
                .inspect_err(|error| tracing::warn!(name, %error, "traced light: no pipeline"))
                .ok()
        })
        .as_ref()
}

fn make_pass(device: &ID3D12Device, code: &[u8]) -> windows::core::Result<Pass> {
    // SAFETY: the shader's own bytes, which carry their root signature.
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, code)? };
    let mut desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
        ..Default::default()
    };
    // SAFETY: the description's pointers live through the call; its reference is given back once.
    let pso = unsafe { device.CreateComputePipelineState(&desc) };
    unsafe { ManuallyDrop::drop(&mut desc.pRootSignature) };
    Ok(Pass { root, pso: pso? })
}

pub(super) const NO_RAYS: &str = "the graphics card or its driver has no ray tracing 1.1 (DXR 1.1)";
pub(super) const NO_MODEL: &str = "the graphics card or its driver has no shader model 6.6";

pub(super) fn verdict(rays: Option<i32>, model: Option<i32>) -> Result<(), &'static str> {
    if rays.is_none_or(|tier| tier < D3D12_RAYTRACING_TIER_1_1.0) {
        return Err(NO_RAYS);
    }
    if model.is_none_or(|model| model < D3D_SHADER_MODEL_6_6.0) {
        return Err(NO_MODEL);
    }
    Ok(())
}

pub(super) const NO_HEAPS: &str = "the graphics card or its driver has no resource binding tier 3";

/// The sun's shader names its textures by their place in the heap, though none is told here.
pub(super) fn binds_sun(device: &ID3D12Device) -> Result<(), &'static str> {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    let (data, size) = ((&raw mut options).cast(), size_of_val(&options) as u32);
    // SAFETY: the feature's own structure, of the size told.
    let told = unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS, data, size) };
    let tier = told.is_ok().then_some(options.ResourceBindingTier.0);
    if tier.is_some_and(|tier| tier >= D3D12_RESOURCE_BINDING_TIER_3.0) { Ok(()) } else { Err(NO_HEAPS) }
}

/// Whether `device` runs these shaders, whoever made it.
pub(super) fn supported(device: &ID3D12Device) -> Result<(), &'static str> {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
    let mut model = D3D12_FEATURE_DATA_SHADER_MODEL { HighestShaderModel: D3D_SHADER_MODEL_6_6 };
    // SAFETY: each structure is the feature's own, of the size told.
    let (rays, shaders) = unsafe {
        (
            device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS5,
                (&raw mut options).cast(),
                size_of_val(&options) as u32,
            ),
            device.CheckFeatureSupport(D3D12_FEATURE_SHADER_MODEL, (&raw mut model).cast(), size_of_val(&model) as u32),
        )
    };
    verdict(
        rays.is_ok().then_some(options.RaytracingTier.0),
        shaders.is_ok().then_some(model.HighestShaderModel.0),
    )
}

#[derive(Clone, Copy)]
pub(super) struct Source<'a> {
    pub(super) resource: &'a ID3D12Resource,
    pub(super) format: DXGI_FORMAT,
}

/// The textures of ours, by what each holds. They rest in [`READ`] between lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(super) enum Image {
    /// What the rays left.
    Traced,
    /// What the title's texture is given.
    Light,
    /// The half-resolution occlusion of this frame and the one before, in turns.
    HalfA,
    HalfB,
    /// As [`Self::Traced`] and [`Self::Light`], of the sun's mask.
    TracedSun,
    Sun,
}

const IMAGES: usize = 6;

impl Image {
    pub(super) fn format(self) -> DXGI_FORMAT {
        match self {
            Self::Traced | Self::Light => DXGI_FORMAT_R16G16B16A16_FLOAT,
            Self::HalfA | Self::HalfB => DXGI_FORMAT_R16G16_FLOAT,
            Self::TracedSun | Self::Sun => DXGI_FORMAT_R8_UNORM,
        }
    }

    fn size(self, full: [u32; 2]) -> [u32; 2] {
        match self {
            Self::HalfA | Self::HalfB => super::camera::half_size(full),
            _ => full,
        }
    }
}

/// A frame's constants and descriptors. Every list that names it holds it until its reset, after
/// it ran or without running.
pub(super) struct Slot {
    upload: ID3D12Resource,
    words: *mut u8,
    heap: ID3D12DescriptorHeap,
}

// SAFETY: the mapped constants are written only while no list holds the slot.
unsafe impl Send for Slot {}
// SAFETY: as above; the rest are free-threaded interfaces.
unsafe impl Sync for Slot {}

impl Slot {
    fn new(host: &Host) -> Option<Self> {
        let (upload, words) = host.upload_buffer(Pool::Upload, CONSTANT_BYTES)?;
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: VIEWS as u32,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        // SAFETY: a plain creation.
        let heap = unsafe { host.device.CreateDescriptorHeap(&desc) }.ok()?;
        Some(Self { upload, words, heap })
    }

    fn put(&self, words: &[u32; WORDS]) {
        // SAFETY: the buffer is longer than the words, mapped for its whole life.
        unsafe { std::ptr::copy_nonoverlapping(words.as_ptr().cast::<u8>(), self.words, size_of_val(words)) };
    }

    fn constants(&self) -> u64 {
        // SAFETY: a live buffer.
        unsafe { self.upload.GetGPUVirtualAddress() }
    }
}

/// How the half-resolution occlusion of a frame goes on from the one before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct History {
    writes_b: bool,
    frames: u32,
    last: Option<(u64, u64)>,
}

impl History {
    /// The images to read and to write, and the frames the one read has gathered: none after a
    /// frame reset or a frame that was not traced, whose blocks lie elsewhere.
    pub(super) fn advance(&mut self, epoch: u64, frame: u64) -> ([Image; 2], u32) {
        if self.last != frame.checked_sub(1).map(|before| (epoch, before)) {
            self.frames = 0;
        }
        self.last = Some((epoch, frame));
        let prior = self.frames.min(7);
        self.frames = (self.frames + 1).min(8);
        let images = if self.writes_b { [Image::HalfA, Image::HalfB] } else { [Image::HalfB, Image::HalfA] };
        self.writes_b = !self.writes_b;
        (images, prior)
    }
}

/// Everything the passes hold at one render size.
pub(super) struct Work {
    size: [u32; 2],
    counters: ID3D12Resource,
    images: [Option<ID3D12Resource>; IMAGES],
    slots: Vec<Arc<Slot>>,
    pub(super) history: History,
}

pub(super) const NO_MEMORY: &str = "no graphics memory for traced light";

impl Work {
    pub(super) fn new(host: &Host, size: [u32; 2]) -> Option<Self> {
        Some(Self {
            size,
            counters: host.uav_buffer(Pool::RayTracing, COUNTER_BYTES)?,
            images: [const { None }; IMAGES],
            slots: Vec::new(),
            history: History::default(),
        })
    }

    pub(super) fn size(&self) -> [u32; 2] {
        self.size
    }

    pub(super) fn image(&mut self, host: &Host, image: Image) -> Option<ID3D12Resource> {
        let made = &mut self.images[image as usize];
        if made.is_none() {
            *made = texture(host, image.size(self.size), image.format());
        }
        made.clone()
    }

    pub(super) fn slot(&mut self, host: &Host) -> Option<Arc<Slot>> {
        if let Some(slot) = self.slots.iter().find(|slot| Arc::strong_count(slot) == 1) {
            return Some(slot.clone());
        }
        if self.slots.len() >= RING {
            return None;
        }
        let slot = Arc::new(Slot::new(host)?);
        self.slots.push(slot.clone());
        Some(slot)
    }

    #[cfg(test)]
    pub(super) fn made(&self) -> (usize, usize) {
        (self.slots.len(), self.images.iter().flatten().count())
    }
}

fn texture(host: &Host, size: [u32; 2], format: DXGI_FORMAT) -> Option<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain creation.
    unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, READ, None, &mut made) }.ok()?;
    let made = made?;
    crate::hostmem::committed(Pool::RayTracing, &heap, &made);
    Some(made)
}

fn step(device: &ID3D12Device) -> usize {
    // SAFETY: a plain query.
    unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize }
}

fn cpu(device: &ID3D12Device, slot: &Slot, index: usize) -> D3D12_CPU_DESCRIPTOR_HANDLE {
    // SAFETY: a plain query of a live heap.
    let start = unsafe { slot.heap.GetCPUDescriptorHandleForHeapStart() }.ptr;
    D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start + index * step(device) }
}

/// Shows `reads`, then `write`, in the slot's descriptors from `first` on.
fn show(device: &ID3D12Device, slot: &Slot, first: usize, reads: &[Source<'_>], write: Source<'_>) {
    assert!(first + reads.len() < VIEWS);
    for (index, read) in reads.iter().enumerate() {
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: read.format,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
            },
        };
        // SAFETY: a live resource and a descriptor of this heap.
        unsafe { device.CreateShaderResourceView(read.resource, Some(&desc), cpu(device, slot, first + index)) };
    }
    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: write.format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    let at = cpu(device, slot, first + reads.len());
    // SAFETY: as above.
    unsafe { device.CreateUnorderedAccessView(write.resource, None, Some(&desc), at) };
}

/// Runs `pass` over `size` pixels, its result `output` left to be read. `roots` sets what comes
/// before the descriptors, which begin at parameter `tables`.
#[allow(clippy::too_many_arguments)]
fn run(
    list: &HostList,
    device: &ID3D12Device,
    pass: &'static Pass,
    slot: &Slot,
    (first, views): (usize, usize),
    tables: u32,
    output: &ID3D12Resource,
    size: [u32; 2],
    roots: impl FnOnce(&ID3D12GraphicsCommandList),
) {
    list.keep(&pass.root);
    list.keep(&pass.pso);
    list.keep(output);
    let cmd = &list.list;
    // SAFETY: an open list; everything named is held by it.
    unsafe {
        cmd.ResourceBarrier(&[transition(output, READ, UAV)]);
        cmd.SetDescriptorHeaps(&[Some(slot.heap.clone())]);
        cmd.SetComputeRootSignature(&pass.root);
        cmd.SetPipelineState(&pass.pso);
        cmd.SetComputeRootConstantBufferView(0, slot.constants());
        roots(cmd);
        let start = slot.heap.GetGPUDescriptorHandleForHeapStart().ptr;
        for view in 0..views {
            let ptr = start + ((first + view) * step(device)) as u64;
            cmd.SetComputeRootDescriptorTable(tables + view as u32, D3D12_GPU_DESCRIPTOR_HANDLE { ptr });
        }
        cmd.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        cmd.ResourceBarrier(&[transition(output, UAV, READ)]);
    }
}

/// What the filter averages ([`Shader::Filter`], `filter.hlsl`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(super) enum Kind {
    /// Nothing: the title's light as it is.
    Stock = 0,
    /// The part of the title's light that was kept.
    Share = 1,
    /// The part of the sun that is seen, of which the title's mask holds the square root.
    Sun = 2,
}

/// One frame's work on `list`, over the title's depth, normals and light.
pub(super) struct Job<'a> {
    pub(super) list: &'a HostList,
    pub(super) host: &'a Host,
    pub(super) work: &'a mut Work,
    pub(super) reads: [Source<'a>; 3],
}

impl Job<'_> {
    fn begin(&mut self, words: &[u32; WORDS]) -> Option<Arc<Slot>> {
        let slot = self.work.slot(self.host)?;
        slot.put(words);
        self.list.hold(Box::new(slot.clone()));
        self.list.keep(&self.work.counters);
        Some(slot)
    }

    /// The title's light in our texture, for a title's texture no copy can fill.
    pub(super) fn copy_stock(mut self, output: Image, words: &[u32; WORDS]) -> Option<ID3D12Resource> {
        let pass = pass(&self.host.device, Shader::Filter)?;
        let light = self.work.image(self.host, output)?;
        let slot = self.begin(words)?;
        // Not read, but the descriptor has to be of something.
        let unread = self.reads[2];
        self.filter(&slot, pass, unread, &light, output.format(), Kind::Stock, 0);
        Some(light)
    }

    #[allow(clippy::too_many_arguments)]
    fn filter(
        &self,
        slot: &Slot,
        pass: &'static Pass,
        traced: Source<'_>,
        output: &ID3D12Resource,
        format: DXGI_FORMAT,
        kind: Kind,
        radius: u32,
    ) {
        let device = &self.host.device;
        let [depth, normal, stock] = self.reads;
        show(device, slot, SECOND, &[depth, normal, stock, traced], Source { resource: output, format });
        run(self.list, device, pass, slot, (SECOND, 5), 2, output, self.work.size, |cmd| {
            // SAFETY: two constants, as the root signature has them.
            unsafe { cmd.SetComputeRoot32BitConstants(1, 2, [kind as u32, radius].as_ptr().cast(), 0) };
        });
    }

    /// Rays at every pixel over the title's light, or towards the sun over its shadow mask.
    /// `scene`: the near structure and the far one.
    pub(super) fn full(
        mut self,
        shader: Shader,
        scene: [u64; 2],
        words: &[u32; WORDS],
        filtered: bool,
    ) -> Option<ID3D12Resource> {
        let device = &self.host.device;
        let (raw, smooth, kind, radius) = match shader {
            Shader::Sun => (Image::TracedSun, Image::Sun, Kind::Sun, 1),
            _ => (Image::Traced, Image::Light, Kind::Share, 2),
        };
        let traced_by = pass(device, shader)?;
        let filter = if filtered { Some(pass(device, Shader::Filter)?) } else { None };
        let traced = self.work.image(self.host, raw)?;
        let light = if filtered { Some(self.work.image(self.host, smooth)?) } else { None };
        let slot = self.begin(words)?;
        let format = raw.format();
        show(device, &slot, 0, &self.reads, Source { resource: &traced, format });
        run(self.list, device, traced_by, &slot, (0, 4), 4, &traced, self.work.size, |cmd| {
            self.scene(cmd, scene);
            if shader == Shader::Sun {
                for unread in 8..=13 {
                    // SAFETY: a live buffer: the shader's own checks keep it from reading what
                    // the title's hit records, constants and slots would be.
                    unsafe { cmd.SetComputeRootShaderResourceView(unread, slot.constants()) };
                }
            }
        });
        let (Some(filter), Some(light)) = (filter, light) else { return Some(traced) };
        self.filter(&slot, filter, Source { resource: &traced, format }, &light, format, kind, radius);
        Some(light)
    }

    fn scene(&self, cmd: &ID3D12GraphicsCommandList, [near, far]: [u64; 2]) {
        // SAFETY: the list holds both structures (`rt::lighting_scene`) and the counters.
        unsafe {
            cmd.SetComputeRootShaderResourceView(1, near);
            cmd.SetComputeRootShaderResourceView(2, far);
            cmd.SetComputeRootUnorderedAccessView(3, self.work.counters.GetGPUVirtualAddress());
        }
    }

    /// Ambient occlusion at one pixel of four, gathered over frames and spread to all.
    pub(super) fn half_occlusion(
        mut self,
        near: u64,
        [before, now]: [Image; 2],
        words: &[u32; WORDS],
    ) -> Option<ID3D12Resource> {
        let device = &self.host.device;
        let (trace, apply) = (pass(device, Shader::HalfTrace)?, pass(device, Shader::HalfApply)?);
        let size = self.work.size;
        let format = now.format();
        let [before, now] = [self.work.image(self.host, before)?, self.work.image(self.host, now)?];
        let light = self.work.image(self.host, Image::Light)?;
        let slot = self.begin(words)?;
        self.list.keep(&before);
        let own = slot.constants() + HALF_WORDS_AT;
        let [depth, normal, stock] = self.reads;
        let half = |resource| Source { resource, format };
        show(device, &slot, 0, &[depth, normal, half(&before)], half(&now));
        let counters = &self.work.counters;
        run(self.list, device, trace, &slot, (0, 4), 4, &now, super::camera::half_size(size), |cmd| {
            // SAFETY: the list holds all three.
            unsafe {
                cmd.SetComputeRootShaderResourceView(1, near);
                cmd.SetComputeRootShaderResourceView(2, own);
                cmd.SetComputeRootUnorderedAccessView(3, counters.GetGPUVirtualAddress());
            }
        });
        let output = Source { resource: &light, format: Image::Light.format() };
        show(device, &slot, SECOND, &[depth, normal, stock, half(&now)], output);
        run(self.list, device, apply, &slot, (SECOND, 5), 2, &light, size, |cmd| {
            // SAFETY: the slot's own constants.
            unsafe { cmd.SetComputeRootShaderResourceView(1, own) };
        });
        Some(light)
    }
}
