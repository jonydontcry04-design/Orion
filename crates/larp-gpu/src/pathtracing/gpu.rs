//! The passes on ORION's own root signature: their pipelines, and the order they run in.
//! Adapted from VIPT, commit 759e553 (`crates/larp-gpu/src/full_pt.rs`, GPL-3.0). Changed: groups
//! by the size of the picture, the passes of ORION's denoiser, glass and water only with room.

use super::config::{CACHE, GRID, HINTED, REFERENCE};
use super::memory::{HINTS, Room, TODO};
use crate::hostmem::Pool;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering::{Acquire, Relaxed, Release}};
use windows::Win32::Graphics::Direct3D12::*;

macro_rules! code {
    ($name:literal) => {
        ($name, include_bytes!(concat!("shaders/", $name, ".dxil")) as &'static [u8])
    };
}
pub(super) use code;

macro_rules! programs {
    ($($name:ident)*) => {
        /// Named as their entry points are.
        #[allow(non_snake_case)]
        pub(super) struct Programs { $(pub(super) $name: ID3D12PipelineState),* }
        impl Programs {
            fn new(root: &ID3D12RootSignature) -> windows::core::Result<Programs> {
                Ok(Programs { $($name: compute(root, include_bytes!(concat!("shaders/", stringify!($name), ".dxil")))
                    .inspect_err(|e| tracing::warn!(name = stringify!($name), %e, "path tracing: pipeline refused"))?),* })
            }
        }
    };
}
programs! {
    settings ready grid cellsFind paths tally tallyMore tallyNone hints cellsAim cellsSettle aim shoot
    shade shadeHeavy leafSun goOn settle choose look mix evenFind even skin fog notes sunTrace sunCompose
    glassFind glassTally glassTrace glassMix waterFind waterTally waterTrace waterMix
    cleanKeep cleanSpread sunTurn sunKeep
}

pub(super) fn compute(root: &ID3D12RootSignature, code: &[u8]) -> windows::core::Result<ID3D12PipelineState> {
    let device = &crate::host::host().ok_or_else(windows::core::Error::empty)?.device;
    // SAFETY: the description borrows the live root and code for the call.
    unsafe {
        device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        })
    }
}

pub(super) struct Own {
    pub(super) root: ID3D12RootSignature,
    pub(super) run: Programs,
    /// Five counts of groups, 16 bytes apart.
    orders: ID3D12Resource,
    /// Of glass and of water: the title may run them beside others.
    glass_orders: ID3D12Resource,
    water_orders: ID3D12Resource,
    indirect: ID3D12CommandSignature,
}

static OWN: AtomicPtr<Own> = AtomicPtr::new(std::ptr::null_mut());
static REFUSED: AtomicBool = AtomicBool::new(false);

/// Our passes; none while they are being made: the title's own light stays until all are there.
pub(super) fn own() -> Option<&'static Own> {
    // SAFETY: made whole by `prepare`, and never freed.
    unsafe { OWN.load(Acquire).as_ref() }
}
pub(super) fn refused() -> bool {
    REFUSED.load(Relaxed)
}
pub(super) fn refuse() {
    REFUSED.store(true, Relaxed);
}

/// Makes our passes beside the game, from its start on. A driver that never saw them may need
/// half a minute, and the title closes itself when one frame lasts that long.
pub(super) fn prepare() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let make = || {
            let start = std::time::Instant::now();
            match Own::new() {
                Ok(made) => {
                    OWN.store(Box::into_raw(Box::new(made)), Release);
                    tracing::info!(ms = start.elapsed().as_millis() as u64, "path tracing: passes ready");
                }
                Err(e) => {
                    refuse();
                    tracing::warn!(%e, "path tracing: passes refused");
                }
            }
        };
        if let Err(e) = std::thread::Builder::new().name("pt-prepare".into()).spawn(make) {
            refuse();
            tracing::warn!(%e, "path tracing: passes not made");
        }
    });
}

impl Own {
    pub(super) fn new() -> windows::core::Result<Own> {
        let empty = windows::core::Error::empty;
        let host = crate::host::host().ok_or_else(empty)?;
        // SAFETY: the container holds the root signature it was compiled with.
        let root: ID3D12RootSignature = unsafe { host.device.CreateRootSignature(0, code!("paths").1)? };
        let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ..Default::default() };
        let desc = D3D12_COMMAND_SIGNATURE_DESC { ByteStride: 12, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0 };
        let mut indirect: Option<ID3D12CommandSignature> = None;
        // SAFETY: a description of one argument, no root arguments.
        unsafe { host.device.CreateCommandSignature(&desc, None::<&ID3D12RootSignature>, &mut indirect)? };
        let orders = || host.uav_buffer(Pool::RayTracing, 256).ok_or_else(empty);
        Ok(Own {
            run: Programs::new(&root)?,
            orders: orders()?,
            glass_orders: orders()?,
            water_orders: orders()?,
            indirect: indirect.ok_or_else(empty)?,
            root,
        })
    }

    /// What lies in the row of rays goes its way: what each meets, its colour, the sun behind
    /// leaves, and on from where nothing is known yet.
    /// # Safety
    /// `l` is open with our root signature and its arguments set.
    unsafe fn rays(&self, l: &ID3D12GraphicsCommandList, mark: &dyn Fn(&'static str), names: [&'static str; 4]) {
        let r = &self.run;
        // SAFETY: the caller's; the buffer of counts is ours alone, written by the tallies and
        // read by the card's own front end after them.
        unsafe {
            let turn = |from, to| turn(l, &self.orders, from, to);
            let count = |state: &ID3D12PipelineState| {
                l.SetPipelineState(state);
                l.Dispatch(1, 1, 1);
                l.ResourceBarrier(&[everything()]);
                turn(WRITTEN, READ);
            };
            let counted = |state: &ID3D12PipelineState, at: u64| {
                l.SetPipelineState(state);
                l.ExecuteIndirect(&self.indirect, 1, &self.orders, at, None, 0);
                l.ResourceBarrier(&[everything()]);
            };
            l.SetComputeRootUnorderedAccessView(4, self.orders.GetGPUVirtualAddress());
            mark(names[0]);
            count(&r.tally);
            counted(&r.shoot, 0);
            mark(names[1]);
            counted(&r.shade, 48);
            turn(READ, WRITTEN);
            count(&r.tallyMore);
            counted(&r.shadeHeavy, 64);
            turn(READ, WRITTEN);
            mark(names[2]);
            count(&r.tallyMore);
            counted(&r.leafSun, 16);
            mark(names[3]);
            counted(&r.goOn, 32);
            turn(READ, WRITTEN);
        }
    }

    /// All the light of a frame, from what the picture shows to what lies in the private buffer.
    /// # Safety
    /// `l` is open with our root signature and its arguments set; `words` are its constants.
    pub(super) unsafe fn passes(
        &self, l: &ID3D12GraphicsCommandList, words: &[u32; 16], [x, y]: [u32; 2], room: Room, haze: Option<f32>, mark: &dyn Fn(&'static str),
    ) {
        let r = &self.run;
        // SAFETY: the caller's.
        unsafe {
            let go = |state: &ID3D12PipelineState, x: u32, y: u32, z: u32| {
                l.SetPipelineState(state);
                l.Dispatch(x, y, z);
                l.ResourceBarrier(&[everything()]);
            };
            let word = |at: u32, word: u32| l.SetComputeRoot32BitConstants(0, 1, [word].as_ptr().cast(), at);
            mark("begin");
            go(&r.settings, 1, 1, 1);
            go(&r.ready, 1, 1, 1);
            if words[14] & HINTED != 0 {
                mark("hints");
                go(&r.hints, 256, (HINTS / 256) as u32, 1);
            }
            if words[14] & GRID != 0 {
                mark("lamp grid");
                go(&r.grid, 48 / 8, 48 * 12 / 8, 1);
            }
            if words[14] & CACHE != 0 {
                mark("cells find");
                go(&r.cellsFind, (1 << room.cells_log2) / 64, 1, 1);
                mark("cells aim");
                go(&r.cellsAim, 64, (TODO / 64 / 64) as u32, 1);
                self.rays(l, mark, ["cells shoot", "cells shade", "cells leaf sun", "cells go on"]);
                mark("cells settle");
                go(&r.cellsSettle, 64, (TODO / 64 / 64) as u32, 1);
                go(&r.tallyNone, 1, 1, 1);
            }
            if words[14] & REFERENCE != 0 {
                mark("paths");
                go(&r.paths, x, y, 1);
            } else {
                mark("aim");
                go(&r.aim, x, y, 1);
                for part in 0..room.parts() {
                    word(6, words[6] | part << 24);
                    self.rays(l, mark, ["shoot", "shade", "leaf sun", "go on"]);
                }
                word(6, words[6]);
                mark("settle");
                go(&r.settle, x, y, 1);
            }
            mark("lamps choose");
            go(&r.choose, x, y, 1);
            mark("lamps look");
            go(&r.look, x, y, 1);
            // The haze has nothing to do with the picture: it runs beside "mix".
            if let Some(haze) = haze {
                mark("haze and mix");
                word(0, words[0].min(2));
                word(11, haze.to_bits());
                l.SetPipelineState(&r.fog);
                l.Dispatch(16, 9, 6);
                word(0, words[0]);
                word(11, words[11]);
            } else {
                mark("mix");
            }
            go(&r.mix, x, y, 1);
            if words[14] & REFERENCE == 0 {
                mark("even");
                go(&r.evenFind, x, y, 1);
                go(&r.even, x, y, 1);
            }
            mark("skin");
            go(&r.skin, x, y, 1);
        }
    }

    /// ORION's denoiser over the light and what is mirrored: once over the frames before, then
    /// `times` over the surfaces around (`clean.hlsl`).
    /// # Safety
    /// As [`Self::passes`]; `moved` has run for this frame, or the frames before do not count.
    pub(super) unsafe fn clean(&self, l: &ID3D12GraphicsCommandList, [x, y]: [u32; 2], times: u32, mark: &dyn Fn(&'static str)) {
        // SAFETY: the caller's.
        unsafe {
            mark("denoise: frames");
            l.SetPipelineState(&self.run.cleanKeep);
            l.Dispatch(x, y, 1);
            l.ResourceBarrier(&[everything()]);
            mark("denoise: surfaces");
            l.SetPipelineState(&self.run.cleanSpread);
            for which in 0..times {
                l.SetComputeRoot32BitConstants(0, 2, [which, times].as_ptr().cast(), 0);
                l.Dispatch(x, y, 1);
                l.ResourceBarrier(&[everything()]);
            }
        }
    }

    /// The sun's rays, their denoiser where `clean`, and ours over the title's mask.
    /// # Safety
    /// As [`Self::passes`]; `sunInputs` has run in this list.
    pub(super) unsafe fn sun(&self, l: &ID3D12GraphicsCommandList, [x, y]: [u32; 2], clean: bool, mark: &dyn Fn(&'static str)) {
        let r = &self.run;
        // SAFETY: the caller's.
        unsafe {
            let go = |state: &ID3D12PipelineState, x: u32, y: u32| {
                l.SetPipelineState(state);
                l.Dispatch(x, y, 1);
                l.ResourceBarrier(&[everything()]);
            };
            mark("sun rays");
            go(&r.sunTrace, x, y);
            if clean {
                mark("sun denoise");
                go(&r.sunTurn, 1, 1);
                go(&r.sunKeep, x, y);
            }
            mark("sun compose");
            go(&r.sunCompose, x, y);
        }
    }

    /// What glass, or water, in front of the picture mirrors.
    /// # Safety
    /// As [`Self::passes`]; `glassInputs` or `waterInputs` has run, and the buffer has room for
    /// panes.
    pub(super) unsafe fn panes(&self, l: &ID3D12GraphicsCommandList, wet: bool, words: &[u32; 16], [x, y]: [u32; 2], mark: &dyn Fn(&'static str)) {
        let r = &self.run;
        let (orders, find, tally, trace, mix) = if wet {
            (&self.water_orders, &r.waterFind, &r.waterTally, &r.waterTrace, &r.waterMix)
        } else {
            (&self.glass_orders, &r.glassFind, &r.glassTally, &r.glassTrace, &r.glassMix)
        };
        // SAFETY: the caller's; the counts are written by the tally alone and read by the card's
        // front end after it.
        unsafe {
            let go = |state: &ID3D12PipelineState, x: u32, y: u32| {
                l.SetPipelineState(state);
                l.Dispatch(x, y, 1);
                l.ResourceBarrier(&[everything()]);
            };
            mark(if wet { "water" } else { "glass" });
            l.SetComputeRootUnorderedAccessView(4, orders.GetGPUVirtualAddress());
            go(&r.ready, 1, 1);
            if words[14] & GRID != 0 {
                go(&r.grid, 48 / 8, 48 * 12 / 8);
            }
            go(find, x, y);
            go(tally, 1, 1);
            turn(l, orders, WRITTEN, READ);
            // (water: not every pixel has a ray, but each is mixed)
            for (state, at) in [(trace, 0), (mix, if wet { 16 } else { 0 })] {
                l.SetPipelineState(state);
                l.ExecuteIndirect(&self.indirect, 1, orders, at, None, 0);
                l.ResourceBarrier(&[everything()]);
            }
            turn(l, orders, READ, WRITTEN);
        }
    }
}

const WRITTEN: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT;

/// # Safety
/// `l` is open and `what` is in the state `from`.
pub(super) unsafe fn turn(l: &ID3D12GraphicsCommandList, what: &ID3D12Resource, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) {
    let mut change = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: std::mem::ManuallyDrop::new(Some(what.clone())),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: from,
                StateAfter: to,
            }),
        },
    };
    // SAFETY: the caller's; the reference taken above is given back.
    unsafe {
        l.ResourceBarrier(std::slice::from_ref(&change));
        std::mem::ManuallyDrop::drop(&mut (*change.Anonymous.Transition).pResource);
    }
}

pub(super) fn everything() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
        },
    }
}
