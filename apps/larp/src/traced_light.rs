//! Has the title light its scene with a texture of ours, which the card's rays fill
//! (`larp_gpu::tracedlight`): its hooks, and what of the title's frame they read. Nothing is
//! placed unless the lighting is asked for at the start, the card can run it and every byte is as
//! it is known.
//!
//! Adapted from larp-more-better v0.9.1 (`apps/larp/src/native/pt_frontdoor.rs` and
//! `reflection_cut.rs`, GPL-3.0-or-later).
//!
//! The title makes its render targets at its frame reset, and we make ours behind them, with its
//! own function. Where a pass asks for the view of the indirect light it is given ours, but only
//! after a frame in which ours was written; where the scene is about to be lit, ours is written.
//! A frame that was told to read ours and cannot be traced gets the title's own light in it.

use larp_hle::tracedlight::{self, Lane, Light, Mode, Refusal, Scene, Surfaces};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::{AcqRel, Acquire, Relaxed, Release}};

/// Where the title keeps what a frame is lit with. Offsets in the image.
const DEPTH: usize = 0x766_5BC0;
const NORMAL: usize = 0x918_8B48;
/// Both 1 while the title computes its indirect light.
const LIGHT_ON: [usize; 2] = [0x876_A0D8, 0x876_A180];
/// Which of the two targets the next frame writes, the views of both and the targets.
const LIGHT_TURN: usize = 0x876_A128;
const LIGHT_VIEWS: usize = 0x876_A210;
const LIGHT_TARGETS: usize = 0x876_A1F0;
/// The mask of the sun's shadows, and what the scene's lighting reads it as.
const SUN_TARGET: usize = 0x84D_CC30;
const SUN_KEY: usize = 0x8FC_F874;
/// The strongest light in the sky: where it is, how strong, its colour; and where the sun is.
const SKY_LIGHT: [usize; 3] = [0x861_7F90, 0x861_7FA0, 0x861_7FB0];
const SUN: usize = 0x861_7E50;
/// How many resources have a state the title tracks.
const TRACKED: usize = 0xA94_3AB8;
const VIEWPORTS: usize = 0xA94_BBB0;
const VIEWPORT_BYTES: usize = 0x730;
/// The viewport of the threads that prepare, and of those that draw.
const VIEWPORT_INDEX: [usize; 2] = [0xA21_0D10, 0xA21_0D14];
const SCENE: usize = 0x852_7DC8;
const FAR_SELECTOR: usize = 0x852_7E02;

/// Functions of the title.
const LIGHTING: usize = 0x35D_B660;
const LIGHT_VIEW: usize = 0x55B_EEA0;
const BIND_SUN: usize = 0x1D_9830;
const BIND_TEXTURE: usize = 0x4E2_F6F0;
const SUN_OF_FRAME: usize = 0x329_3020;
const MAKE_TARGETS: usize = 0x570_6610;
const FREE_TARGETS: usize = 0x355_CBE0;
const TELL_JITTER: usize = 0x6E_3250;
const DESCRIBE_TARGET: usize = 0x501_F4A0;
const MAKE_TARGET: usize = 0x164_7940;
const FREE_TARGET: usize = 0x529_C130;
const CHANGE_STATE: usize = 0x4DB_CE00;
const FLUSH_STATES: usize = 0x4E3_4020;
const OPEN_LIST: usize = 0x18_8430;
const FAR_STRUCTURE: usize = 0x515_4180;
const STRUCTURE_READY: usize = 0x4FD_8570;

const CALL: u8 = 0xE8;
const JUMP: u8 = 0xE9;

/// A place that branches to a function of the title, and what stands in for the function there.
struct Site {
    opcode: u8,
    at: usize,
    to: usize,
    hook: usize,
}

impl Site {
    /// The instruction as the title has it.
    fn bytes(&self) -> [u8; 5] {
        let mut bytes = [self.opcode; 5];
        bytes[1..].copy_from_slice(&(self.to as i32 - self.at as i32 - 5).to_le_bytes());
        bytes
    }
}

fn sites() -> Vec<Site> {
    let site = |opcode, at, to, hook| Site { opcode, at, to, hook };
    vec![
        site(CALL, 0x15B_6596, LIGHTING, lighting as *const () as usize),
        site(CALL, 0x20_667B, LIGHT_VIEW, light_view as *const () as usize),
        site(CALL, 0x35D_B817, LIGHT_VIEW, light_view_again as *const () as usize),
        site(CALL, 0x1D_9615, BIND_SUN, bind_sun as *const () as usize),
        site(CALL, 0x35D_BF42, SUN_OF_FRAME, sun_again as *const () as usize),
        site(JUMP, 0x356_3140, MAKE_TARGETS, make_targets as *const () as usize),
        site(CALL, 0x56F_EF0C, MAKE_TARGETS, make_targets as *const () as usize),
        site(CALL, 0x355_CB6E, FREE_TARGETS, free_targets as *const () as usize),
        site(CALL, 0x28E_F664, TELL_JITTER, tell_jitter as *const () as usize),
    ]
}

/// The title's image, once the hooks are in it.
static BASE: AtomicUsize = AtomicUsize::new(0);

fn base() -> usize {
    BASE.load(Acquire)
}

/// # Safety
/// `at` is mapped memory of a `T`.
unsafe fn read<T: Copy>(at: usize) -> T {
    // SAFETY: by contract.
    unsafe { (at as *const T).read_unaligned() }
}

/// # Safety
/// `rva` is a pointer of the title's in its image.
unsafe fn global(rva: usize) -> usize {
    // SAFETY: by contract.
    unsafe { read(base() + rva) }
}

/// The texture of the title's that a view or a target is of.
unsafe fn backing(view: usize) -> usize {
    // SAFETY: a live view of the title's, or none.
    if view == 0 { 0 } else { unsafe { read(view + 8) } }
}

/// The resource behind a view.
unsafe fn resource(view: usize) -> usize {
    // SAFETY: as `backing`.
    unsafe {
        let texture = backing(view);
        if texture == 0 { 0 } else { read(texture + 0x20) }
    }
}

/// A target's own view for shaders.
unsafe fn shown(target: usize) -> Option<usize> {
    // SAFETY: as `backing`.
    unsafe {
        let texture = backing(target);
        if texture == 0 { None } else { Some(read::<usize>(texture + 0x28)).filter(|&view| view != 0) }
    }
}

/// The size of the level a target is of.
unsafe fn extent(target: usize) -> Option<[u32; 2]> {
    // SAFETY: as `backing`.
    unsafe {
        let texture = backing(target);
        if texture == 0 {
            return None;
        }
        let level = read::<u8>(target + 0x12) >> 1 & 15;
        let size = [0x38, 0x3A].map(|at| u32::from(read::<u16>(texture + at)) >> level);
        (!size.contains(&0)).then_some(size)
    }
}

/// Which of the title's two viewports the calling thread draws.
fn viewport() -> Option<usize> {
    let tls = crate::hooks::title_tls_block();
    if tls == 0 {
        return None;
    }
    // SAFETY: the thread's block of the title's static data, and the title's globals.
    let index = unsafe {
        let draws = read::<u32>(tls + 0x12D8) & 0x26 != 0;
        read::<u32>(base() + VIEWPORT_INDEX[usize::from(draws)])
    };
    (index < 2).then_some(index as usize)
}

/// The title's context of the graphics queue the calling thread records into.
fn context() -> Option<usize> {
    let tls = crate::hooks::title_tls_block();
    if tls == 0 {
        return None;
    }
    // SAFETY: as above; the context is the thread's own.
    unsafe {
        let context = read::<usize>(tls + 0x12A8);
        (context != 0 && read::<u8>(context + 0x1_220C) == 1).then_some(context)
    }
}

/// Asks the title for a view's texture to be readable by shaders, as its own passes do. One it
/// tracks no state of needs none.
unsafe fn readable(context: usize, view: usize) {
    const BY_SHADERS: u16 = 0x103;
    // SAFETY: a live view, and the calling thread's context; the call is the title's own.
    unsafe {
        let texture = backing(view);
        let mut range = [0u32; 2];
        std::ptr::copy_nonoverlapping((view + 0x12) as *const u8, range.as_mut_ptr().cast(), 6);
        ((context + 0x1_21A4) as *mut u8).write(1);
        let change: unsafe extern "system" fn(usize, usize, usize, *const u32, u16) =
            std::mem::transmute(base() + CHANGE_STATE);
        change(context, 0, texture, range.as_ptr(), BY_SHADERS);
    }
}

/// The context's open list, with the states asked for on it.
unsafe fn open_list(context: usize) -> usize {
    // SAFETY: the calling thread's context; the calls are the title's own.
    unsafe {
        let call = |rva: usize| {
            let f: unsafe extern "system" fn(usize) = std::mem::transmute(base() + rva);
            f(context + 0x1_2780);
        };
        call(FLUSH_STATES);
        if read::<usize>(context + 0x1_27C8) == 0 {
            call(OPEN_LIST);
        }
        read(context + 0x1_27C8)
    }
}

/// Whether the title may be told to read a target of ours. It asks before the target is written,
/// so what it is told goes by the frame before.
struct Gate {
    written: AtomicBool,
    told: AtomicU64,
}

impl Gate {
    const fn new() -> Self {
        Self { written: AtomicBool::new(false), told: AtomicU64::new(0) }
    }

    fn clear(&self) {
        self.written.store(false, Release);
        self.told.store(0, Release);
    }

    fn wrote(&self, whole: bool) {
        self.written.store(whole, Release);
    }

    /// The first question of frame `frame`.
    fn tell(&self, frame: u64) -> bool {
        let written = self.written.load(Acquire);
        if written {
            self.told.store(frame, Release);
        }
        written
    }

    /// What the first was told.
    fn told(&self, frame: u64) -> bool {
        self.told.load(Acquire) == frame
    }
}

/// The lights of a frame, by [`Lane`].
const LANES: [Lane; 2] = [Lane::Indirect, Lane::Sun];
const LIGHTS: usize = LANES.len();
/// The title's numbers for the formats of our targets: half floats in four channels, and a byte.
const FORMATS: [u8; LIGHTS] = [10, 61];

static TARGETS: [AtomicUsize; LIGHTS] = [const { AtomicUsize::new(0) }; LIGHTS];
static GATES: [Gate; LIGHTS] = [const { Gate::new() }; LIGHTS];

/// A frame, named by the jitter its upscaler was told: only then is the picture to be gathered
/// over frames, and only then is its camera the one the scene was drawn with.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Told {
    jitter: [f32; 2],
    frame: u64,
    epoch: u64,
}

static FRAMES: AtomicU64 = AtomicU64::new(1);
static TOLD: Mutex<[Option<Told>; 2]> = Mutex::new([None; 2]);

/// The frame of viewport `i`, unless a frame reset has gone by since it was told.
fn frame_of(i: usize) -> Option<Told> {
    TOLD.lock().unwrap_or_else(|e| e.into_inner())[i].filter(|told| told.epoch == tracedlight::epoch())
}

/// The offset in pixels of the projection offset the title gives its upscaler.
fn pixels([x, y]: [f32; 2]) -> [f32; 2] {
    [-0.5 * x, 0.5 * y]
}

/// In place of the title telling its upscaler the frame's offset.
unsafe extern "system" fn tell_jitter(upscaler: usize, clip: *const [f32; 2]) {
    // SAFETY: the title's own arguments: its upscaler, and two floats.
    unsafe {
        if tracedlight::running() != Mode::Off && upscaler != 0 && !clip.is_null() {
            let i = read::<u32>(base() + VIEWPORT_INDEX[0]) as usize;
            let inverted = read::<u8>(upscaler + 0x147) != 0;
            if let Some(told) = TOLD.lock().unwrap_or_else(|e| e.into_inner()).get_mut(i) {
                let frame = FRAMES.fetch_add(1, Relaxed);
                *told = inverted.then(|| Told { jitter: pixels(clip.read()), frame, epoch: tracedlight::epoch() });
            }
        }
        let original: unsafe extern "system" fn(usize, *const [f32; 2]) = std::mem::transmute(base() + TELL_JITTER);
        original(upscaler, clip);
    }
}

/// Our target for light `i`, if it is whole.
unsafe fn target(i: usize) -> Option<usize> {
    let target = TARGETS[i].load(Acquire);
    // SAFETY: a target of ours, live until `free_targets`.
    unsafe { shown(target) }.map(|_| target)
}

/// The view of the title's own light that the frame reads.
unsafe fn stock(lane: Lane) -> Result<usize, Refusal> {
    // SAFETY: the title's globals.
    unsafe {
        if lane == Lane::Sun {
            return shown(global(SUN_TARGET)).ok_or(Refusal::Surface);
        }
        if LIGHT_ON.iter().any(|&rva| read::<u8>(base() + rva) != 1) {
            return Err(Refusal::LightOff);
        }
        let turn = read::<u32>(base() + LIGHT_TURN);
        if turn > 1 {
            return Err(Refusal::Surface);
        }
        let at = 8 * (1 - turn as usize);
        let view = global(LIGHT_VIEWS + at);
        if view == 0 || backing(view) != backing(global(LIGHT_TARGETS + at)) {
            return Err(Refusal::Surface);
        }
        Ok(view)
    }
}

/// Our target to give the title in place of its own light. `first`: where a frame asks for it the
/// first time.
unsafe fn ours(lane: Lane, first: bool) -> Option<usize> {
    let i = lane as usize;
    let told = frame_of(viewport()?)?;
    // SAFETY: as these functions'.
    unsafe {
        let target = target(i)?;
        let gate = &GATES[i];
        let ours = if first { wanted()[i] && stock(lane).is_ok() && gate.tell(told.frame) } else { gate.told(told.frame) };
        ours.then_some(target)
    }
}

/// The lights to trace: no sun is where it is down, too weak to throw a shadow or not the
/// strongest light of the sky. The title's mask holds the moon's shadows then.
fn wanted() -> [bool; LIGHTS] {
    let mode = tracedlight::running();
    LANES.map(|lane| mode.traces(lane) && (lane == Lane::Indirect || to_sun().is_some()))
}

/// Towards the sun, one long, if its light is the one that throws shadows.
fn to_sun() -> Option<[f32; 3]> {
    // SAFETY: four floats of the title's image each.
    let vector = |rva: usize| unsafe { read::<[f32; 4]>(base() + rva) };
    let [direction, strength, tint] = SKY_LIGHT.map(vector);
    sun_of(direction, vector(SUN), strength[0], tint)
}

fn sun_of(direction: [f32; 4], sun: [f32; 4], strength: f32, tint: [f32; 4]) -> Option<[f32; 3]> {
    const DARKEST: f32 = 1e-4;
    let [direction, sun, tint] = [direction, sun, tint].map(|[x, y, z, _]| [x, y, z]);
    let dot = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
    let one_long = direction.iter().all(|v| v.is_finite()) && (0.98..1.02).contains(&dot(direction, direction));
    let is_sun = dot(direction, sun) > 0.9999 * (dot(direction, direction) * dot(sun, sun)).sqrt();
    let shines = tint.iter().any(|v| v * strength > DARKEST);
    (one_long && is_sun && direction[2] > 0.0 && shines).then_some(direction)
}

unsafe fn title_light_view() -> usize {
    // SAFETY: the title's own function, which takes nothing.
    unsafe {
        let original: unsafe extern "system" fn() -> usize = std::mem::transmute(base() + LIGHT_VIEW);
        original()
    }
}

/// In place of the view the scene's lighting reads the indirect light through.
unsafe extern "system" fn light_view() -> usize {
    // SAFETY: called where the title asks for its own.
    unsafe {
        let title = title_light_view();
        ours(Lane::Indirect, true).and_then(|target| shown(target)).unwrap_or(title)
    }
}

/// The same where the title asks for the state of what it was given.
unsafe extern "system" fn light_view_again() -> usize {
    // SAFETY: as above.
    unsafe {
        let title = title_light_view();
        ours(Lane::Indirect, false).and_then(|target| shown(target)).unwrap_or(title)
    }
}

/// In place of the title giving the scene's lighting the mask of the sun's shadows.
unsafe extern "system" fn bind_sun() {
    // SAFETY: called where the title binds its own; the call is the title's for any texture.
    unsafe {
        if let Some(target) = ours(Lane::Sun, true) {
            let bind: unsafe extern "system" fn(u32, usize) = std::mem::transmute(base() + BIND_TEXTURE);
            bind(u32::from(read::<u16>(base() + SUN_KEY)), backing(target));
            return;
        }
        let original: unsafe extern "system" fn() = std::mem::transmute(base() + BIND_SUN);
        original();
    }
}

/// The target of that mask where the title asks for its state.
unsafe extern "system" fn sun_again() -> usize {
    // SAFETY: as above.
    unsafe {
        let original: unsafe extern "system" fn() -> usize = std::mem::transmute(base() + SUN_OF_FRAME);
        ours(Lane::Sun, false).unwrap_or_else(|| original())
    }
}

/// The near structure and the far one, of `count`: the far one has to be the one the title uses.
fn structures(count: u32, far: u8, expected: u8) -> Option<[usize; 2]> {
    let used = far != 0 && far == expected && u32::from(far) < count && count <= 64;
    used.then_some([0, usize::from(far)])
}

/// How far from the camera the near structure of `scene` was filled, or is to be.
unsafe fn near_radius(scene: usize) -> Option<f32> {
    const FILLED: usize = 0x2B0;
    const ASKED: usize = 0x140;
    [FILLED, ASKED]
        // SAFETY: the title's scene, by contract.
        .map(|settings| unsafe { read::<f32>(scene + settings + 0xE4) })
        .into_iter()
        .find(|radius| radius.is_finite() && *radius > 0.0)
}

unsafe fn scene() -> Option<Scene> {
    // SAFETY: the title's globals and its scene, on a thread that records a pass that reads both.
    unsafe {
        let scene = global(SCENE);
        if scene == 0 {
            return None;
        }
        let far: unsafe extern "system" fn() -> u8 = std::mem::transmute(base() + FAR_STRUCTURE);
        let count = read::<u32>(scene + 0x10C);
        let pair = structures(count, far(), read(base() + FAR_SELECTOR))?;
        let (views, builds) = (read::<usize>(scene + 8), read::<usize>(scene + 0x18));
        let ready: unsafe extern "system" fn(usize, u32) -> u8 = std::mem::transmute(base() + STRUCTURE_READY);
        if views == 0
            || builds == 0
            || read::<u32>(scene + 4) < count
            || read::<u32>(scene + 0x14) < count
            || pair.iter().any(|&i| ready(scene, i as u32) == 0)
        {
            return None;
        }
        let views = pair.map(|i| read::<usize>(views + 8 * i));
        if views.contains(&0) {
            return None;
        }
        Some(Scene {
            views: views.map(|view| read(view + 0x18)),
            roots: pair.map(|i| read(builds + 0x70 * i + 0x18)),
            near_radius: near_radius(scene)?,
        })
    }
}

/// The calling thread's list and what a light is made from, all asked to be readable on it.
unsafe fn surfaces(lane: Lane) -> Result<(usize, Surfaces), Refusal> {
    let context = context().ok_or(Refusal::NoContext)?;
    // SAFETY: the title's globals and live views.
    unsafe {
        let ours = shown(TARGETS[lane as usize].load(Acquire)).ok_or(Refusal::NoTarget)?;
        let light = stock(lane)?;
        let depth = global(DEPTH);
        let size = extent(depth).ok_or(Refusal::Surface)?;
        let depth = shown(depth).ok_or(Refusal::Surface)?;
        let normal = shown(global(NORMAL)).ok_or(Refusal::Surface)?;
        let views = [depth, normal, light, ours];
        let tracked = read::<u16>(base() + TRACKED);
        let untracked =
            |&view: &usize| backing(view) == 0 || read::<u16>(backing(view) + 0x12).wrapping_sub(1) >= tracked;
        if views.iter().any(untracked) {
            return Err(Refusal::Surface);
        }
        views.iter().for_each(|&view| readable(context, view));
        let ids = views.map(|view| resource(view));
        let surfaces = Surfaces { lane, size, ids, light: read(light + 0x18), target: read(ours + 0x18) };
        Ok((open_list(context), surfaces))
    }
}

unsafe fn trace(lane: Lane, viewport: usize, told: Told, scene: Option<Scene>) -> Result<(), Refusal> {
    let scene = scene.ok_or(Refusal::NoScene)?;
    // SAFETY: a viewport record of the title's; the rest as `surfaces`.
    unsafe {
        let (list, surfaces) = surfaces(lane)?;
        let record = base() + VIEWPORTS + VIEWPORT_BYTES * viewport;
        let [near, far, fov_degrees, aspect] = read::<[f32; 4]>(record + 0x6D0);
        let camera = larp_hle::dlssfg::Camera { matrix: read(record + 0xC0), near, far, fov_degrees, aspect };
        let to_sun = to_sun();
        tracedlight::trace(list, &Light { surfaces, scene, camera, jitter: told.jitter, to_sun, frame: told.frame })
    }
}

/// A frame's lighting: each light wanted is traced, and each the title was already told to read
/// from us is given the title's own where it could not be.
fn light_frame<S: Copy>(
    gates: &[Gate; LIGHTS],
    frame: Option<u64>,
    wanted: [bool; LIGHTS],
    scene: impl FnOnce() -> Option<S>,
    mut trace: impl FnMut(usize, Option<S>) -> bool,
    mut keep: impl FnMut(usize) -> bool,
) {
    let Some(frame) = frame else {
        gates.iter().for_each(|gate| gate.wrote(false));
        return;
    };
    let scene = if wanted.contains(&true) { scene() } else { None };
    for (i, gate) in gates.iter().enumerate() {
        let written = wanted[i] && trace(i, scene);
        let written = written || (gate.told(frame) && keep(i));
        gate.wrote(wanted[i] && written);
    }
}

fn counted(done: Result<(), Refusal>) -> bool {
    done.inspect_err(|&why| tracedlight::refused(why)).is_ok()
}

/// In place of the title's call of its scene lighting: our light first.
unsafe extern "system" fn lighting() {
    if tracedlight::running() != Mode::Off || GATES.iter().any(|gate| gate.written.load(Acquire)) {
        let at = viewport();
        let told = at.and_then(frame_of);
        // SAFETY: the calling thread's block, not empty where a viewport was found: the first
        // layer of the picture is the one the camera's record describes.
        let first_layer = at.is_some() && unsafe { read::<u32>(crate::hooks::title_tls_block() + 0x9A0) } == 0;
        if told.is_none() || !first_layer {
            tracedlight::refused(Refusal::NoView);
        }
        light_frame(
            &GATES,
            told.filter(|_| first_layer).map(|told| told.frame),
            wanted(),
            // SAFETY: the title is about to light the scene these describe, on this thread.
            || unsafe { scene() },
            |i, scene| match (at, told) {
                // SAFETY: as above.
                (Some(at), Some(told)) => counted(unsafe { trace(LANES[i], at, told, scene) }),
                _ => false,
            },
            // SAFETY: as above.
            |i| {
                counted(unsafe {
                    surfaces(LANES[i]).and_then(|(list, surfaces)| tracedlight::keep_stock(list, &surfaces))
                })
            },
        );
    }
    // SAFETY: the title's own function, which takes nothing.
    unsafe {
        let original: unsafe extern "system" fn() = std::mem::transmute(base() + LIGHTING);
        original();
    }
}

/// In place of the title making its render targets, at a frame reset.
unsafe extern "system" fn make_targets(argument: usize) {
    // SAFETY: the title's own function and argument; ours come behind its own.
    unsafe {
        let original: unsafe extern "system" fn(usize) = std::mem::transmute(base() + MAKE_TARGETS);
        original(argument);
        make_ours();
    }
}

unsafe fn make_ours() {
    GATES.iter().for_each(Gate::clear);
    let mode = tracedlight::running();
    // SAFETY: the title's functions, called as it calls them, on the thread that makes targets.
    unsafe {
        let size = extent(global(NORMAL));
        for (i, format) in FORMATS.into_iter().enumerate() {
            let Some([width, height]) = size.filter(|_| mode.traces(LANES[i])) else {
                free_ours(i);
                continue;
            };
            let describe: unsafe extern "system" fn(*mut u8, u8, u16, u16, u8, u8, u8, u16, u8) =
                std::mem::transmute(base() + DESCRIBE_TARGET);
            let make: unsafe extern "system" fn(
                u64,
                *const u64,
                usize,
                *const u8,
                *const [u32; 4],
                usize,
                u32,
                *mut [u32; 4],
            ) -> usize = std::mem::transmute(base() + MAKE_TARGET);
            let mut description = [0u8; 16];
            describe(description.as_mut_ptr(), format, width as u16, height as u16, 1, 0, 0xFF, 1, 1);
            // It frees the old one, if there is one.
            let old = TARGETS[i].load(Acquire);
            let made = make(0, &0, old, description.as_ptr(), &[0; 4], 0, 0x88, &mut [0; 4]);
            TARGETS[i].store(made, Release);
        }
        if let Some(size) = size {
            tracedlight::prepare(size);
        }
    }
}

unsafe fn free_ours(i: usize) {
    GATES[i].clear();
    let target = TARGETS[i].swap(0, AcqRel);
    if target != 0 {
        // SAFETY: a target the title's function made for us, named nowhere else now.
        unsafe {
            let free: unsafe extern "system" fn(usize) = std::mem::transmute(base() + FREE_TARGET);
            free(target);
        }
    }
}

/// In place of the title freeing its render targets.
unsafe extern "system" fn free_targets() {
    // SAFETY: as `make_targets`; ours go before its own.
    unsafe {
        (0..LIGHTS).for_each(|i| free_ours(i));
        let original: unsafe extern "system" fn() = std::mem::transmute(base() + FREE_TARGETS);
        original();
    }
}

const OTHER_TITLE: &str = "this version of the game is not known";
const PATHS: &str = "path tracing is on and has its place";
const OTHER_CODE: &str = "the game's code is not as expected";

/// Puts the hooks in, if this start asks for traced light. What stands in the way is kept for the
/// settings menu (`tracedlight::state`).
///
/// # Safety
/// `image` is the title's mapped image with the hash `hash`; none of its threads runs yet.
pub(crate) unsafe fn install(hash: &str, image: usize) {
    // The separate variables are for tests and win over the option.
    let mode = match Mode::at_start(|name| std::env::var(name).ok()) {
        Mode::Off => larp_hle::settings::traced_light(),
        mode => mode,
    };
    if mode == Mode::Off {
        return;
    }
    // SAFETY: as this function's contract.
    match unsafe { place(hash, image, mode) } {
        Ok(()) => {
            tracedlight::installed(mode);
            tracing::info!(mode = mode.name(), "traced light: installed");
        }
        Err(why) => {
            tracedlight::not_installed(mode, why);
            tracing::warn!(mode = mode.name(), why, "traced light: off");
        }
    }
}

/// # Safety
/// As [`install`].
unsafe fn place(hash: &str, image: usize, mode: Mode) -> Result<(), &'static str> {
    if hash != crate::run::gi_ultra::BUILD {
        return Err(OTHER_TITLE);
    }
    if larp_hle::pathtracing::enabled() {
        return Err(PATHS);
    }
    tracedlight::supported(mode)?;
    let sites = sites();
    // SAFETY: the known image: every site lies in its code.
    if sites.iter().any(|site| unsafe { read::<[u8; 5]>(image + site.at) } != site.bytes()) {
        return Err(OTHER_CODE);
    }
    // The hooks go to the title's functions by it.
    BASE.store(image, Release);
    for site in sites {
        let put = if site.opcode == CALL { larp_loader::call_site } else { larp_loader::tail_site };
        // SAFETY: a branch of this image whose bytes were compared; the hook has its function's
        // signature and calls it. One put in before another failed only passes the call on.
        unsafe { put(image + site.at, &site.bytes(), site.hook) }.map_err(|error| {
            tracing::warn!(%error, at = format_args!("{:#x}", site.at), "traced light: hook not placed");
            OTHER_CODE
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_site_is_a_branch_to_the_function_it_stands_in_for() {
        // As the title's image has them.
        let known: [(usize, [u8; 5]); 3] = [
            (0x356_3140, [0xE9, 0xCB, 0x34, 0x1A, 0x02]),
            (0x56F_EF0C, [0xE8, 0xFF, 0x76, 0x00, 0x00]),
            (0x28E_F664, [0xE8, 0xE7, 0x3B, 0xDF, 0xFD]),
        ];
        let sites = sites();
        for (at, bytes) in known {
            assert_eq!(sites.iter().find(|site| site.at == at).unwrap().bytes(), bytes, "{at:#x}");
        }
        let places: std::collections::BTreeSet<_> = sites.iter().map(|site| site.at).collect();
        assert_eq!(places.len(), sites.len());
    }

    /// One frame as the title goes through it: the bind, the lighting, the state of the bind.
    fn frame(gate: &Gate, frame: u64, traced: bool) -> bool {
        let told = gate.tell(frame);
        gate.wrote(traced);
        assert_eq!(gate.told(frame), told, "both questions of a frame get one answer");
        told
    }

    #[test]
    fn the_title_reads_our_light_from_the_frame_after_the_first_written_on() {
        let gate = Gate::new();
        assert!(!frame(&gate, 1, true));
        assert!(frame(&gate, 2, true));
        assert!(frame(&gate, 3, false), "a failure is known only after the bind");
        assert!(!frame(&gate, 4, true));
        assert!(frame(&gate, 5, true));
        gate.clear();
        assert!(!gate.told(5) && !gate.tell(6));
    }

    #[derive(Debug, Default, PartialEq)]
    struct Work {
        scenes: u32,
        traced: Vec<usize>,
        kept: Vec<usize>,
    }

    fn lit(gates: &[Gate; LIGHTS], frame: Option<u64>, wanted: [bool; LIGHTS], traces: bool) -> Work {
        let work = std::cell::RefCell::new(Work::default());
        light_frame(
            gates,
            frame,
            wanted,
            || {
                work.borrow_mut().scenes += 1;
                Some(())
            },
            |i, _| {
                work.borrow_mut().traced.push(i);
                traces
            },
            |i| {
                work.borrow_mut().kept.push(i);
                true
            },
        );
        work.into_inner()
    }

    #[test]
    fn a_frame_with_no_jitter_told_costs_nothing_and_is_not_read() {
        let gates = [const { Gate::new() }; LIGHTS];
        gates[0].wrote(true);
        assert_eq!(lit(&gates, None, [true; LIGHTS], true), Work::default());
        assert!(!gates[0].tell(1));
    }

    #[test]
    fn the_titles_light_is_copied_only_into_a_target_it_was_told_to_read() {
        let gates = [const { Gate::new() }; LIGHTS];
        let on = [true; LIGHTS];
        let refused = Work { scenes: 1, traced: (0..LIGHTS).collect(), kept: vec![] };
        assert!(!gates[0].tell(1));
        assert_eq!(lit(&gates, Some(1), on, false), refused);
        assert_eq!(lit(&gates, Some(2), on, true), refused);
        gates.iter().for_each(|gate| assert!(gate.tell(3)));
        assert_eq!(lit(&gates, Some(3), on, false), Work { kept: (0..LIGHTS).collect(), ..refused });
        // Turned off with a target still bound: filled this once, and read no more.
        gates.iter().for_each(|gate| assert!(gate.tell(4)));
        assert_eq!(lit(&gates, Some(4), [false; LIGHTS], true), Work { kept: (0..LIGHTS).collect(), ..Work::default() });
        assert!(gates.iter().all(|gate| !gate.tell(5)));
    }

    #[test]
    fn only_the_far_structure_the_title_uses_is_taken() {
        assert_eq!(structures(4, 1, 1), Some([0, 1]));
        for (count, far, expected) in [(4, 0, 0), (4, 2, 1), (1, 1, 1), (65, 1, 1)] {
            assert_eq!(structures(count, far, expected), None);
        }
    }

    #[test]
    fn the_near_radius_is_the_one_the_scene_was_filled_with() {
        let mut scene = vec![0u8; 0x420];
        let at = scene.as_ptr() as usize;
        // SAFETY: our own bytes, as long as what is read of them.
        let radius = || unsafe { near_radius(at) };
        assert_eq!(radius(), None);
        scene[0x224..0x228].copy_from_slice(&250f32.to_le_bytes());
        assert_eq!(radius(), Some(250.0));
        scene[0x394..0x398].copy_from_slice(&300f32.to_le_bytes());
        assert_eq!(radius(), Some(300.0));
        scene[0x394..0x398].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(radius(), Some(250.0));
    }

    #[test]
    fn only_the_sun_when_it_shines_is_traced() {
        let sun = [0.4277, -0.3309, 0.8412, 0.0];
        let white = [1.0; 4];
        let day = Some([0.4277, -0.3309, 0.8412]);
        assert_eq!(sun_of(sun, sun, 96660.14, white), day);
        for scale in [0.5, 0.993, 1.007, 20000.0] {
            let scaled = sun.map(|v| v * scale);
            assert_eq!(sun_of(sun, scaled, 96660.14, white), day, "{scale}");
            assert_eq!(sun_of([0.0, 0.6, 0.8, 0.0], scaled, 0.3, white), None, "the moon, {scale}");
        }
        let down = [0.4277, -0.3309, -0.8412, 0.0];
        assert_eq!(sun_of(down, down, 96660.14, white), None);
        for dark in [0.0, 1e-5, -1.0, f32::NAN] {
            assert_eq!(sun_of(sun, sun, dark, white), None, "{dark}");
        }
        for unusable in [[0.0; 4], [f32::NAN; 4], [f32::INFINITY; 4]] {
            assert_eq!(sun_of(unusable, sun, 1.0, white), None, "{unusable:?}");
            assert_eq!(sun_of(sun, unusable, 1.0, white), None, "{unusable:?}");
        }
    }

    #[test]
    fn a_light_that_is_not_wanted_leaves_the_other_alone() {
        let gates = [const { Gate::new() }; LIGHTS];
        let work = lit(&gates, Some(1), [true, false], true);
        assert_eq!(work, Work { scenes: 1, traced: vec![0], kept: vec![] });
        assert!(gates[0].tell(2) && !gates[1].tell(2));
    }

    #[test]
    fn the_offset_told_in_clip_space_is_one_in_pixels() {
        assert_eq!(pixels([0.5, -0.25]), [-0.25, -0.125]);
    }
}
