//! Path traced light in place of the title's probes, reflections, lamps and shadow masks: off
//! unless asked for (`path_tracing`, `LARP_PATH_TRACING`). Rays walk the title's own top level,
//! bounce, and read its own textures, lights, sun and sky; the colour of what they meet is the one
//! its picture shows, where it does (`drawn.rs`, `shaders/base.hlsli`). ORION's denoiser
//! (`shaders/clean.hlsl`) makes a picture of what they find, on any maker's card with DXR 1.1 and
//! shader model 6.6.
//!
//! The path tracer is adapted from VIPT, commit 759e553 (`crates/larp-gpu/src/full_pt.rs` and
//! `full_pt/`, GPL-3.0), which needs DLSS Ray Reconstruction. ORION's are the denoiser, the
//! base colours, the memory by the size of the picture (`memory.rs`), the profiles and their budget (`config.rs`),
//! the clock, and the state the settings menu shows.
//!
//! The title's passes are found by the hash of their programs and used on their own bindings:
//! the probe trace names the material records of the frame, the irradiance cache's shading holds
//! the lights, the sun and the sky, and the final gather holds the view. Where one is missing,
//! or the card, the memory or our pipelines are not there, the title's own light stays.

mod clock;
mod config;
mod drawn;
mod gpu;
mod memory;
mod notes;
mod state;
#[cfg(test)]
mod tests;

pub use config::Profile;
pub use state::{State, state};
pub(crate) use drawn::note_targets;

use crate::host::HostList;
use crate::pipeline::host::HostPipeline;
use config::{CLEAN, Control, EARLY, sun_words, words};
use gpu::{Own, code, everything, own};
use memory::World;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::{Relaxed, Release}};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

const PROBE_TRACE: &str = "f22a76fcb967ee59";
const LIGHTS: &str = "a53a7977fe762268";
const SUN_RECORDS: &str = "a1b20bc47e3c9597";
/// Binds the map of the title's waves.
const MATERIALS: &str = "32738648a576fea0";
/// The passes of the sun's shadow mask, in the title's order; the first has the bindings ours read.
const SUN_FIRST: &str = "191ecaed66eea3b1";
const SUN_LAST: &str = "f133e35efed2a48a";
const GATHER_A: &str = "2dc364df5d3278b8";
const GATHER_B: &str = "940c2635dc1312f4";
/// The title's filter of the gathered light: reads the motion vectors.
const MOTION: &str = "34fb51b8a0312e82";
/// The last of its passes over the lamps that shine in the haze.
const HAZE: &str = "9c15f00bc28065f6";
/// The first pass that reads what each surface is of: it knows which way threads run.
const MATTER: &str = "f0c91b4d2578f5bf";
/// Where the title puts its light probes, and its lists of tiles that mirror.
const PROBES: &str = "b538852f58c99307";
const TILES: &str = "2cc4c197ee29e291";
const LAMP_SHADOWS: &str = "559d9f0184e15fe3";
/// The title's lists of the lamps of each tile of the picture, the last pass over its reflections
/// and the blur that may follow it.
const LAMP_TILES: &str = "307e048e4cdd99d4";
const GLEAM_FILTER: &str = "71883e40620a567a";
const GLEAM_BLUR: &str = "dce085c07b9414b6";
/// How open each pixel is, that the title darkens its mirrors by.
const CONES: &str = "117143a278e9a631";
/// Of the glass in front of the picture: its tiles, and the last pass over what it mirrors.
const PANE_TILES: &str = "a14c1da4be7b9837";
const PANES: &str = "34992f2b65a789a5";
/// The last pass over what its water mirrors.
const WATERS: &str = "9a33a94e28209a2f";

/// This start asked for it and the card runs it: set before the title's first pipeline is made,
/// never cleared. The root signatures of [`takes_world`] follow from it.
static ARMED: AtomicBool = AtomicBool::new(false);
/// The profile of this run.
static RUNNING: AtomicU8 = AtomicU8::new(0);

/// Whether this run has the path tracing at all. False costs a hook one load.
#[inline]
pub fn enabled() -> bool {
    ARMED.load(Relaxed)
}

pub fn running() -> Profile {
    Profile::of(RUNNING.load(Relaxed))
}

/// The profile `LARP_PATH_TRACING` asks for, which wins over the option; none if it is not set.
pub fn at_start(read: impl Fn(&str) -> Option<String>) -> Option<Profile> {
    let word = read("LARP_PATH_TRACING")?;
    let word = word.trim();
    if matches!(word, "" | "0") {
        return Some(Profile::Off);
    }
    let found = Profile::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(word));
    if found.is_none() {
        tracing::warn!(word, "LARP_PATH_TRACING: off, lite, balanced, high or ultra; ignored");
    }
    found
}

/// Whether the card runs it, and if not, why.
pub fn supported() -> Result<(), &'static str> {
    crate::tracedlight::runs_paths()
}

/// Takes `profile` up for this start, before the title makes its first pipeline.
pub fn start(profile: Profile) -> Result<(), &'static str> {
    if profile == Profile::Off {
        return Ok(());
    }
    state::asked(profile);
    if let Err(why) = supported() {
        state::never(why);
        tracing::warn!(profile = profile.name(), why, "path tracing: off");
        return Err(why);
    }
    RUNNING.store(profile as u8, Relaxed);
    ARMED.store(true, Release);
    tracing::info!(profile = profile.name(), "path tracing: on, once the game draws a scene");
    Ok(())
}

/// What the names of the pipelines of this run follow from beside its environment.
/// (The number goes up with each change of [`takes`].)
pub(crate) fn identity() -> Option<(Vec<u8>, Vec<u8>)> {
    enabled().then(|| (b"LARP_PATH_TRACING".to_vec(), b"2".to_vec()))
}

/// Whether the stage of this program takes the private buffer (`u247`).
pub(crate) fn takes_world(hash: &str) -> bool {
    enabled() && takes(hash)
}
fn takes(hash: &str) -> bool {
    matches!(
        hash,
        PROBE_TRACE | LIGHTS | GATHER_A | GATHER_B | SUN_RECORDS | SUN_FIRST | MATERIALS | LAMP_SHADOWS | MOTION
            | LAMP_TILES | GLEAM_FILTER | GLEAM_BLUR | CONES | PROBES | TILES | HAZE | MATTER | PANE_TILES | PANES | WATERS
    )
}

/// Makes our own passes beside the game: called when a pipeline of [`takes_world`] is made.
pub(crate) fn prepare() {
    if enabled() {
        gpu::prepare();
    }
}

/// Makes our own passes while the game's shaders are prepared, so that the first start does not:
/// a driver that never saw them takes minutes beside a game that loads.
pub fn prepare_ahead(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device, told: &(dyn Fn([u32; 2]) + Sync)) -> windows::core::Result<()> {
    gpu::ahead(device, told)
}

/// What our passes may take each frame, in milliseconds (`LARP_PT_BUDGET_MS`, 0 for no bound).
fn budget() -> Option<f32> {
    static OWN: OnceLock<Option<f32>> = OnceLock::new();
    match *OWN.get_or_init(|| std::env::var("LARP_PT_BUDGET_MS").ok()?.trim().parse().ok()) {
        Some(ms) => (ms > 0.0).then_some(ms),
        None => running().budget(),
    }
}

/// The settings of this frame.
fn control() -> Control {
    static LAST: Mutex<Option<(u32, Control)>> = Mutex::new(None);
    let (profile, step) = (running(), clock::step());
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, control)) = last.filter(|(at, _)| *at == step) {
        return control;
    }
    let control = profile.control().lowered(step).with_env(profile.panes(), |name| std::env::var(name).ok());
    *last = Some((step, control));
    control
}

/// What of the title's own light is left out while ours stands in its place: 1 its probes, 2 its
/// mirrors, 4 its filter of the light, 8 its cones, 16 its gather of the probes.
static CUT: AtomicU32 = AtomicU32::new(0);
/// What this frame's light is made of: 1 paths on every pixel, 2 the lamps too, 4 mirrors too.
/// 0 none: the picture is the title's.
static WHOLE: AtomicU32 = AtomicU32::new(0);
/// Where the last frame's base colours are ([`drawn::word`]), 0 if they are not.
static TINTS: AtomicU32 = AtomicU32::new(0);
/// Whether this frame has light of ours for the haze.
static FOG: AtomicBool = AtomicBool::new(false);
/// The setting `glass`, as the last frame's gather read it.
static GLASS: AtomicU32 = AtomicU32::new(0);
/// The settings of the water, likewise, as "samples" of glass.hlsl holds them.
static WATER: AtomicU32 = AtomicU32::new(0);

fn whole_of(c: &Control) -> u32 {
    if c.strength > 0.0 { 1 | u32::from(c.lamps) << 1 | u32::from(c.mirrors) << 2 } else { 0 }
}
fn cut_of(c: &Control, whole: u32) -> u32 {
    if whole == 0 || c.strength != 1.0 || c.split > 0.0 {
        return 0;
    }
    if whole & 4 == 0 { c.cut & !(2 | 8) } else { c.cut }
}
/// Which part of the title's light a pass of its is ([`CUT`]).
fn part_of(hash: &str) -> u32 {
    match hash {
        PROBE_TRACE | "39f0e9aeb156a61c" | "cb6adcc6da2613ff" | "66d8f8f6a74feddb" | "ffdb43445541c981" | "b48d48f8304e5bd3"
        | "6bb493a39685ddcc" | "8cb27ccf2d50c606" | "51b2cf55e244b3f5" | "17e736204a05a105" => 1,
        "7168dd781ca7efb9" => 2,
        MOTION => 4,
        CONES | "3811b0734e389cd6" => 8,
        GATHER_A | GATHER_B => 16,
        _ => 0,
    }
}
/// Whether this dispatch of the title's is left out.
#[inline]
pub(crate) fn skips(p: &HostPipeline) -> bool {
    if !enabled() || !p.compute {
        return false;
    }
    let cut = CUT.load(Relaxed);
    cut != 0 && p.stages.first().is_some_and(|s| cut & part_of(&s.shader.hash) != 0)
}

/// The picture's size as the upscaler was last told it.
fn picture() -> Option<[u32; 2]> {
    crate::dlss::dispatch_sizes().map(|[w, h, ..]| [w, h])
}
/// Groups of 8 x 8 that cover it.
fn groups([w, h]: [u32; 2]) -> [u32; 2] {
    [w.div_ceil(8), h.div_ceil(8)]
}

/// The title makes its upscaler for pictures of up to this size, long before it draws the world:
/// the memory is taken now, so that what the title streams finds the card that much fuller and
/// goes by it. Asked for with the first frame, it came after the textures had filled the card.
pub(crate) fn note_upscaler(most: [u32; 2]) {
    if !enabled() {
        return;
    }
    if let Some(room) = running().room(most) {
        memory::wanted(room);
    }
}

/// All that has to be there for the light to be ours in this frame, or why it is not.
fn ready() -> Result<([u32; 2], &'static Own, Arc<World>), &'static str> {
    if crate::rrraw::armed() {
        return Err(state::RAW);
    }
    if !crate::dlss::answers() {
        return Err(state::NO_UPSCALER);
    }
    let picture = picture().ok_or(state::NO_UPSCALER)?;
    let profile = running();
    let room = profile.room(picture).ok_or(state::TOO_LARGE)?;
    if gpu::refused() {
        return Err(state::REFUSED);
    }
    // (the memory first: the passes may take longer)
    let world = memory::wanted(room);
    let own = own().ok_or(state::PREPARING)?;
    match world {
        Some(world) => Ok((picture, own, world)),
        None if memory::refused() => Err(state::NO_MEMORY),
        None => Err(state::MEMORY),
    }
}

/// The title's near top level as the probe trace bound it: its address in the title's memory,
/// never the host's, which is looked up again for each list.
static SCENE: AtomicU64 = AtomicU64::new(0);
/// The second near top level: vehicles, plants, people, street furniture.
static SCENE1: AtomicU64 = AtomicU64::new(0);
#[inline]
pub(crate) fn note_scene(hash: &str, view: u32, title: Option<u64>) {
    if !enabled() || hash != PROBE_TRACE {
        return;
    }
    match (view, title) {
        (0, Some(title)) => SCENE.store(title, Relaxed),
        (1, title) => SCENE1.store(title.unwrap_or(0), Relaxed),
        _ => {}
    }
}

/// Our pipeline on the root signature of one of the title's.
fn on_root(p: &HostPipeline, name: &'static str, code: &'static [u8]) -> Option<ID3D12PipelineState> {
    // Some 40 passes; the title may make a pipeline of its own again, on another root signature,
    // and ours follow.
    const MOST: usize = 512;
    type Made = (ID3D12RootSignature, &'static str, Option<ID3D12PipelineState>);
    static MADE: Mutex<Vec<Made>> = Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, state)) = made.iter().find(|(r, n, _)| r.as_raw() == p.root.as_raw() && *n == name) {
        return state.clone();
    }
    if made.len() >= MOST {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!(name, "path tracing: too many pipelines, the light is not complete"));
        return None;
    }
    let start = std::time::Instant::now();
    let state = gpu::compute(&p.root, code)
        .map_err(|e| tracing::warn!(name, hash = %p.stages[0].shader.hash, %e, "path tracing: pipeline refused"))
        .ok();
    tracing::debug!(name, made = state.is_some(), ms = start.elapsed().as_millis() as u64, "path tracing: pipeline");
    made.push((p.root.clone(), name, state.clone()));
    state
}

type Job = (&'static str, &'static [u8], [u32; 3]);
/// Runs passes of ours on the title's root signature, whose arguments are set.
fn run(list: &HostList, p: &HostPipeline, jobs: &[Job]) -> bool {
    let mut ready = Vec::with_capacity(jobs.len());
    for &(name, code, groups) in jobs {
        match on_root(p, name, code) {
            Some(state) => ready.push((state, groups)),
            // Without it only the play of waves on hulls is missing.
            None if name == "putWaves" => {}
            None => return false,
        }
    }
    list.flush_pending_barriers();
    list.note_gpu_work();
    let l = &list.list;
    // SAFETY: an open list; the pipelines are made for the bound root signature and read what the
    // title's own dispatch reads. The title's own pipeline is set again.
    unsafe {
        for (state, [x, y, z]) in &ready {
            l.ResourceBarrier(&[everything()]);
            l.SetPipelineState(state);
            l.Dispatch(*x, *y, *z);
        }
        l.ResourceBarrier(&[everything()]);
        l.SetPipelineState(&p.pso);
    }
    true
}

/// Binds the private buffer where the title's stage has a place for it, and keeps it while the
/// list may run.
fn bind_world(list: &HostList, param: u32, world: &Arc<World>) {
    // SAFETY: an open list with the stage's root signature; the list holds the buffer.
    unsafe { list.list.SetComputeRootUnorderedAccessView(param, world.buffer.GetGPUVirtualAddress()) };
    list.hold(Box::new(world.clone()));
}

/// Before a dispatch of the title's, all of whose arguments are set. True if the list's compute
/// root signature or its arguments are others afterwards.
#[inline]
pub(crate) fn before(list: &HostList, p: &HostPipeline, shifts: impl FnOnce() -> Option<u64>) -> bool {
    enabled() && p.compute && p.pt_world.is_some_and(|param| begin(list, p, param, shifts))
}

fn begin(list: &HostList, p: &HostPipeline, param: u32, shifts: impl FnOnce() -> Option<u64>) -> bool {
    let hash = p.stages[0].shader.hash.as_str();
    if matches!(hash, GATHER_A | GATHER_B) {
        return gather(list, p, param, shifts);
    }
    let Some(world) = memory::world() else { return false };
    let whole = WHOLE.load(Relaxed);
    let Some([x, y]) = picture().map(groups) else { return false };
    let bind = || bind_world(list, param, &world);
    let mirrored = whole & 4 != 0 && world.room.panes;
    match hash {
        PROBE_TRACE => _ = { bind(); run(list, p, &[one(code!("records"))]) },
        LIGHTS => {
            static LAST: AtomicU64 = AtomicU64::new(0);
            if LAST.swap(list.id(), Relaxed) != list.id() {
                bind();
                run(list, p, &[
                    one(code!("lampsBegin")),
                    sized(code!("lampsMask"), [64, 1, 1]),
                    sized(code!("lampsCopy"), [4, 1, 1]),
                    sized(code!("sky"), [4, 4, 1]),
                    sized(code!("clouds"), [32, 32, 1]),
                    sized(code!("skyFine"), [32, 32, 1]),
                ]);
            }
        }
        SUN_RECORDS => _ = { bind(); run(list, p, &[one(code!("sunRecords"))]) },
        // Each time: the tables may move from frame to frame.
        MATERIALS => _ = { bind(); run(list, p, &[one(code!("materials"))]) },
        LAMP_SHADOWS => _ = { bind(); run(list, p, &[one(code!("nightInputs"))]) },
        SUN_FIRST => {
            SUN_LIST.store(0, Relaxed);
            if whole != 0 && control().sun > 0.0 && let Some(shifts) = shifts() {
                bind();
                if run(list, p, &[one(code!("sunInputs"))]) {
                    SHIFTS.store(shifts, Relaxed);
                    SUN_LIST.store(list.id(), Relaxed);
                }
            }
        }
        MOTION if whole != 0 && CUT.load(Relaxed) & 4 == 0 => {
            bind();
            return clean(list, p, &world, [x, y]);
        }
        PANES => {
            PANES_DONE.store(0, Relaxed);
            if mirrored && GLASS.load(Relaxed) != 0 && let Some(shifts) = shifts() {
                bind();
                return run(list, p, &[sized(code!("glassInputs"), [x, y, 1])]) && panes(list, &world, shifts, 0, [x, y]);
            }
        }
        WATERS => {
            WATERS_DONE.store(0, Relaxed);
            let how = WATER.load(Relaxed);
            if mirrored && how != 0 && let Some(shifts) = shifts() {
                bind();
                return run(list, p, &[one(code!("waterBegin")), sized(code!("waterInputs"), [x, y, 1])])
                    && panes(list, &world, shifts, how, [x, y]);
            }
        }
        _ => {}
    }
    false
}

fn sized((name, code): (&'static str, &'static [u8]), groups: [u32; 3]) -> Job {
    (name, code, groups)
}
fn one(code: (&'static str, &'static [u8])) -> Job {
    sized(code, [1, 1, 1])
}

/// What every pass of ours on its own root signature binds.
fn own_root(list: &HostList, own: &Own, world: &World, at: [u64; 5], shifts: u64, words: &[u32; 16]) {
    let [scene, instances, scene1, instances1, pool] = at;
    let l = &list.list;
    list.flush_pending_barriers();
    list.note_gpu_work();
    // SAFETY: the title's view heap is bound; our root signature indexes it as the title's own ray
    // tracing passes do. All buffers outlive the list.
    unsafe {
        l.ResourceBarrier(&[everything()]);
        l.SetComputeRootSignature(&own.root);
        l.SetComputeRootUnorderedAccessView(1, world.buffer.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(2, instances);
        l.SetComputeRootUnorderedAccessView(3, pool);
        l.SetComputeRootUnorderedAccessView(4, world.buffer.GetGPUVirtualAddress());
        l.SetComputeRootShaderResourceView(5, scene);
        l.SetComputeRootShaderResourceView(6, shifts);
        l.SetComputeRootShaderResourceView(7, scene1);
        l.SetComputeRootUnorderedAccessView(8, instances1);
        l.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
    }
}
/// The near top levels as this list may read them, and whether there are two.
fn scenes(list: &HostList) -> Option<([u64; 5], bool)> {
    let title = SCENE.load(Relaxed);
    if title == 0 {
        return None;
    }
    let (scene, instances) = crate::rt::structure(list, Some(title), PROBE_TRACE, 0)?;
    let title1 = SCENE1.load(Relaxed);
    let near = if title1 == 0 { None } else { crate::rt::structure(list, Some(title1), PROBE_TRACE, 1) };
    let (scene1, instances1) = near.unwrap_or((scene, instances));
    Some(([scene, instances, scene1, instances1, crate::rt::pool()?], near.is_some()))
}

/// `work` with a name for each of its parts, for the diagnostics and for our own clock.
fn timed(list: &HostList, frame: bool, work: impl FnOnce(&dyn Fn(&'static str))) {
    let span = clock::Span::open();
    work(&|name| {
        crate::cardzones::own(list, name);
        if let Some(span) = &span {
            span.mark(&list.list, name);
        }
    });
    if let Some(span) = span {
        span.close(list, frame);
    }
}

/// The last list whose title shadow passes ours is laid over, and the shifts its heap has.
static SUN_LIST: AtomicU64 = AtomicU64::new(0);
static SHIFTS: AtomicU64 = AtomicU64::new(0);
/// After the last of the title's shadow mask passes: a ray to the sun where they found it lit, one
/// to what is near for each pixel, and ours over the title's.
fn sun_over(list: &HostList) -> bool {
    if SUN_LIST.swap(0, Relaxed) != list.id() {
        return false;
    }
    let (c, Some(size)) = (control(), picture()) else { return false };
    let (Some(own), Some(world), Some((at, second))) = (own(), memory::world(), scenes(list)) else { return false };
    let words = sun_words(&c, second);
    own_root(list, own, &world, at, SHIFTS.load(Relaxed), &words);
    // SAFETY: as in `own_root`; the depth, the normals and the mask are what the title's
    // dispatches before this used, in this list.
    timed(list, false, |mark| unsafe { own.sun(&list.list, groups(size), words[14] & CLEAN != 0, mark) });
    true
}

/// Before the title's filter of its light: where each pixel was, by its motion vectors, and then
/// our denoiser, so that `putLight` and `putGleam` take what it made.
fn clean(list: &HostList, p: &HostPipeline, world: &Arc<World>, size: [u32; 2]) -> bool {
    let c = control();
    if c.spread == 0 || c.still {
        return false;
    }
    let Some(own) = own() else { return false };
    if !run(list, p, &[sized(code!("moved"), [size[0], size[1], 1])]) {
        return false;
    }
    let words = words(&c, WHOLE.load(Relaxed), CUT.load(Relaxed), false);
    let l = &list.list;
    // SAFETY: `run` left a barrier; these passes read and write the private buffer alone, and the
    // caller binds the title's own root signature and arguments again.
    unsafe {
        l.SetComputeRootSignature(&own.root);
        l.SetComputeRootUnorderedAccessView(1, world.buffer.GetGPUVirtualAddress());
        l.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
    }
    // SAFETY: as above.
    timed(list, false, |mark| unsafe { own.clean(l, size, c.spread, mark) });
    true
}

/// The lists ours of the glass and of the water were last recorded in.
static PANES_DONE: AtomicU64 = AtomicU64::new(0);
static WATERS_DONE: AtomicU64 = AtomicU64::new(0);
/// What windows and windscreens mirror (`glass.hlsl`); `glassPut` brings it into the title's
/// picture of it after the title's own pass. `water`: 0 for the glass, else as [`WATER`] has it.
/// True if the list's compute root signature is another afterwards.
fn panes(list: &HostList, world: &World, shifts: u64, water: u32, size: [u32; 2]) -> bool {
    let (c, Some(own), Some((at, near))) = (control(), own(), scenes(list)) else { return false };
    let mut words = words(&c, WHOLE.load(Relaxed), CUT.load(Relaxed), near);
    words[14] |= EARLY;
    words[7] |= TINTS.load(Relaxed);
    if water != 0 {
        words[1] = water;
    }
    own_root(list, own, world, at, shifts, &words);
    // SAFETY: as in `own_root`; the inputs have run.
    timed(list, false, |mark| unsafe { own.panes(&list.list, water != 0, &words, size, mark) });
    if water != 0 { &WATERS_DONE } else { &PANES_DONE }.store(list.id(), Relaxed);
    true
}

/// The title's own light again, from here on.
fn step_back(why: &'static str) {
    CUT.store(0, Relaxed);
    FOG.store(false, Relaxed);
    if WHOLE.swap(0, Relaxed) != 0 {
        tracing::info!(why, "path tracing: the game's own light is back");
    }
    state::refused(why);
}

/// Before the title gathers its light: all of ours.
fn gather(list: &HostList, p: &HostPipeline, param: u32, shifts: impl FnOnce() -> Option<u64>) -> bool {
    // Once per frame, before its first gather: both are in one list. (Lists are recorded side by
    // side: no count of frames holds here.)
    static DONE: AtomicU64 = AtomicU64::new(0);
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    if DONE.swap(list.id(), Relaxed) == list.id() {
        return false;
    }
    let c = control();
    let (picture, own, world) = match ready() {
        Ok(ready) => ready,
        Err(why) => {
            step_back(why);
            return false;
        }
    };
    let (Some((at, near)), Some(shifts), Some(host)) = (scenes(list), shifts(), crate::host::host()) else {
        step_back(state::NO_SCENE);
        return false;
    };
    let whole = whole_of(&c);
    let cut = cut_of(&c, whole);
    if whole == 0 {
        step_back(state::OFF);
        return false;
    }
    let size @ [x, y] = groups(picture);
    let second = p.stages[0].shader.hash == GATHER_B;
    let every = |code| sized(code, [x, y, 1]);
    let mut jobs = vec![every(if second { code!("gbufferFullB") } else { code!("gbufferFullA") })];
    if whole & 2 != 0 {
        jobs.push(sized(code!("lampsSame"), [4, 1, 1]));
    }
    jobs.push(one(code!("begin")));
    bind_world(list, param, &world);
    if !run(list, p, &jobs) {
        gpu::refuse();
        step_back(state::REFUSED);
        return false;
    }
    if whole & 4 != 0 {
        // Without it car paint has no varnish: no reason to stop.
        run(list, p, &[every(if second { code!("paintB") } else { code!("paintA") })]);
    }
    let tints = drawn::copy(list, &world, picture).unwrap_or_else(|why| {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::info!(why, "path tracing: no base colours of the picture in this frame (said once)"));
        0
    });
    TINTS.store(tints, Relaxed);
    // Beside the title's own picture its own rays are needed.
    GLASS.store(if c.glass == 2 && (c.split > 0.0 || c.strength != 1.0) { 1 } else { c.glass }, Relaxed);
    let sixteenths = |v: f32| ((v * 16.0).round() as u32).min(255);
    WATER.store(
        if c.water == 0 {
            0
        } else {
            c.water | ((c.see * 63.0).round() as u32).min(63) << 2 | sixteenths(c.wet) << 8 | sixteenths(c.glints) << 16 | sixteenths(c.drown) << 24
        },
        Relaxed,
    );
    let haze = c.fog > 0.0 && c.split == 0.0;
    FOG.store(haze, Relaxed);
    let frame = FRAMES.fetch_add(1, Relaxed);
    let mut words = words(&c, whole, cut, near);
    words[7] |= tints;
    own_root(list, own, &world, at, shifts, &words);
    // SAFETY: as in `own_root`.
    timed(list, true, |mark| unsafe {
        own.passes(&list.list, &words, size, world.room, haze.then_some(c.fog), mark);
    });
    notes::take(list, host, own, frame);
    // Only now is the light ours, and the title's may be left out.
    CUT.store(cut, Relaxed);
    let was = WHOLE.swap(whole, Relaxed);
    if state::traced() || was != whole {
        tracing::info!(
            profile = running().name(), picture = ?picture, mb = world.room.bytes() >> 20, samples = c.samples, bounces = c.bounces,
            half = c.half, cells_k = c.cells, denoiser = c.spread, whole, cut, drawn = tints != 0, two_scenes = near, step = clock::step(),
            "path tracing: active"
        );
    }
    true
}

/// After the title's dispatch, with its arguments still set. True if the list's compute root
/// signature is another afterwards.
#[inline]
pub(crate) fn after(list: &HostList, p: &HostPipeline) -> bool {
    enabled() && p.compute && WHOLE.load(Relaxed) != 0 && put(list, p)
}

fn put(list: &HostList, p: &HostPipeline) -> bool {
    let Some(s) = p.stages.first() else { return false };
    let hash = s.shader.hash.as_str();
    if hash == SUN_LAST {
        return sun_over(list);
    }
    let Some(param) = p.pt_world else { return false };
    let (Some(world), Some([x, y])) = (memory::world(), picture().map(groups)) else { return false };
    let (whole, cut) = (WHOLE.load(Relaxed), CUT.load(Relaxed));
    let every = |code| vec![sized(code, [x, y, 1])];
    let jobs = match hash {
        HAZE if FOG.load(Relaxed) => every(code!("fogLight")),
        MOTION => vec![sized(code!("putLight"), [x, y, 1]), sized(code!("putWaves"), [x.div_ceil(2), y.div_ceil(2), 1])],
        MATTER if !s.promoted_table_srvs.is_empty() => every(code!("matter")),
        MATTER => every(code!("matterLists")),
        GLEAM_FILTER if whole & 4 != 0 => every(code!("putGleam")),
        GLEAM_BLUR if whole & 4 != 0 => every(code!("putGleamB")),
        CONES if whole & 4 != 0 => every(code!("wideCone")),
        PROBES if cut & 1 != 0 => vec![sized(code!("noProbes"), [64, 32, 1])],
        TILES if cut & 2 != 0 => vec![one(code!("noTiles"))],
        PANE_TILES if whole & 4 != 0 && world.room.panes && GLASS.load(Relaxed) == 2 => vec![one(code!("noPanes"))],
        PANES if PANES_DONE.swap(0, Relaxed) == list.id() => every(code!("glassPut")),
        WATERS if WATERS_DONE.swap(0, Relaxed) == list.id() => every(code!("waterPut")),
        LAMP_TILES if whole & 2 != 0 => vec![
            one(code!("lampsNone")),
            sized(code!("lampsKnown"), [16, 1, 1]),
            sized(code!("lampsTaken"), [60, 34, 1]),
        ],
        _ => return false,
    };
    bind_world(list, param, &world);
    run(list, p, &jobs);
    false
}
