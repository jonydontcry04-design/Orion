//! Lighting traced by the card in place of what the title estimates on the screen: off unless
//! asked for: how much of its indirect light reaches corners and contacts, and the sun's shadows.
//!
//! Adapted from larp-more-better v0.9.1 (`crates/larp-gpu/src/pt`, GPL-3.0-or-later). The title's
//! hooks (`apps/larp`, `traced_light`) have the title sample a texture of ours in place of its own
//! indirect light, and call [`trace`] where the title is about to light the scene. That reads the
//! title's depth, normals, light and ray tracing structures, and writes the texture. Any maker's
//! card with DXR 1.1 and shader model 6.6 runs it, and no maker's denoiser is needed: `filter.hlsl`
//! averages the few rays and the upscaler gathers them over frames.
//!
//! What its passes need beyond that (hit materials, light lists, reservoirs) it does not have
//! here: nothing bounces, so nothing here is called path tracing.

mod camera;
mod config;
mod gpu;
mod state;
mod surfaces;
#[cfg(test)]
mod tests;

pub use state::{State, ask, state};
pub use surfaces::{Lane, Surfaces};

use camera::{Frame, Lens, NearSphere, Rays};
use config::Params;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::{Acquire, Relaxed, Release}};

/// What is traced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    #[default]
    Off = 0,
    /// Ambient occlusion with a ray for every sample of every pixel.
    Occlusion = 1,
    /// The same at half the width and height, gathered over frames. Costs least.
    OcclusionHalf = 2,
    /// Short rays from every pixel, out to 100 m: only what touches or nearly does darkens.
    Contact = 3,
    /// The same, and rays towards the sun in place of the title's shadow maps.
    ContactAndSun = 4,
}

impl Mode {
    pub const ALL: [Mode; 5] =
        [Mode::Off, Mode::Occlusion, Mode::OcclusionHalf, Mode::Contact, Mode::ContactAndSun];

    fn of(word: u8) -> Self {
        Self::ALL.into_iter().find(|mode| *mode as u8 == word).unwrap_or(Self::Off)
    }

    /// As the variables of this start ask for it.
    pub fn at_start(read: impl Fn(&str) -> Option<String>) -> Self {
        let on = |name: &str| config::opted_in(read(name).as_deref());
        if on("LARP_PT_LITE") {
            return if on("LARP_PT_ENABLE_SUN") { Self::ContactAndSun } else { Self::Contact };
        }
        match (on("LARP_STANDALONE_RTAO"), on("LARP_RTAO_HALF_RES")) {
            (false, _) => Self::Off,
            (true, false) => Self::Occlusion,
            (true, true) => Self::OcclusionHalf,
        }
    }

    /// For the settings menu and the log.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Occlusion => "Traced ambient occlusion",
            Self::OcclusionHalf => "Traced ambient occlusion, half resolution",
            Self::Contact => "Traced contact shading",
            Self::ContactAndSun => "Traced contact shading and sun shadows",
        }
    }

    pub fn traces(self, lane: Lane) -> bool {
        match lane {
            Lane::Indirect => self != Self::Off,
            Lane::Sun => self == Self::ContactAndSun,
        }
    }
}

/// Why a frame kept the title's own light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Refusal {
    /// The title records no list of the graphics queue here.
    NoContext,
    /// No camera, or the upscaler told no jitter this frame.
    NoView,
    /// Our texture is not made.
    NoTarget,
    /// The title computes no indirect light in this scene.
    LightOff,
    /// Its ray tracing structures are not there or not built.
    NoScene,
    Format,
    Surface,
    Layout,
    /// No memory, no pipeline, or too many frames in flight.
    Dispatch,
}

impl Refusal {
    const ALL: [Refusal; 9] = [
        Refusal::NoContext,
        Refusal::NoView,
        Refusal::NoTarget,
        Refusal::LightOff,
        Refusal::NoScene,
        Refusal::Format,
        Refusal::Surface,
        Refusal::Layout,
        Refusal::Dispatch,
    ];

    pub fn text(self) -> &'static str {
        match self {
            Refusal::NoContext => "the game records its lighting where it cannot be traced",
            Refusal::NoView => "the game's camera is not known",
            Refusal::NoTarget => "the lighting texture is not there yet",
            Refusal::LightOff => "the game computes no indirect light in this scene",
            Refusal::NoScene => "the game's ray tracing scene is not ready",
            Refusal::Format => "the game's lighting has an unexpected format",
            Refusal::Surface => "the game's depth, normals or light are not there",
            Refusal::Layout => "the state of the game's lighting is not known",
            Refusal::Dispatch => gpu::NO_MEMORY,
        }
    }
}

static INSTALLED: AtomicBool = AtomicBool::new(false);
/// [`Mode`] as asked, and as taken up at the title's last frame reset.
static ASKED: AtomicU8 = AtomicU8::new(0);
static RUNNING: AtomicU8 = AtomicU8::new(0);
/// Frame resets so far: what a frame left behind serves no later than the next.
static EPOCH: AtomicU64 = AtomicU64::new(0);
static WORK: Mutex<Option<gpu::Work>> = Mutex::new(None);

fn work() -> std::sync::MutexGuard<'static, Option<gpu::Work>> {
    WORK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the card runs `mode`, and if not, why.
pub fn supported(mode: Mode) -> Result<(), &'static str> {
    if mode == Mode::Off {
        return Ok(());
    }
    let host = crate::host::host().ok_or("there is no Direct3D 12 graphics card")?;
    gpu::supported(&host.device)?;
    if mode.traces(Lane::Sun) { gpu::binds_sun(&host.device) } else { Ok(()) }
}

/// Whether the card runs the path tracer (`crate::pathtracing`), which needs what the sun's rays
/// here do: it names the title's textures by their place in the heap too.
pub(crate) fn runs_paths() -> Result<(), &'static str> {
    supported(Mode::ContactAndSun)
}

/// Nothing was placed though `mode` was asked for at this start, for the settings menu to tell.
pub fn not_installed(mode: Mode, why: &'static str) {
    ASKED.store(mode as u8, Release);
    state::never(why);
}

/// The title's hooks are in place, and `mode` was asked for at this start.
pub fn installed(mode: Mode) {
    ASKED.store(mode as u8, Release);
    RUNNING.store(mode as u8, Release);
    INSTALLED.store(true, Release);
}

pub fn asked() -> Mode {
    Mode::of(ASKED.load(Acquire))
}

/// What is traced now: nothing without an upscaler of ours, whose jitter tells which frame it is.
pub fn running() -> Mode {
    match RUNNING.load(Relaxed) {
        0 => Mode::Off,
        mode if crate::dlss::answers() => Mode::of(mode),
        _ => Mode::Off,
    }
}

pub fn epoch() -> u64 {
    EPOCH.load(Acquire)
}

/// A change waits for the title's frame reset, which makes our textures too.
pub(crate) fn wants_reset() -> bool {
    INSTALLED.load(Relaxed) && ASKED.load(Relaxed) != RUNNING.load(Relaxed)
}

/// The title's frame reset: what is asked is taken from here on.
pub(crate) fn frame_reset() {
    if !INSTALLED.load(Acquire) {
        return;
    }
    let (mode, was) = (asked(), Mode::of(RUNNING.load(Relaxed)));
    RUNNING.store(mode as u8, Release);
    EPOCH.fetch_add(1, Release);
    if mode != was {
        // Every list that names what this frees holds it too.
        *work() = None;
        state::changed();
        tracing::info!(mode = mode.name(), "traced light: the choice taken at the title's frame reset");
    }
}

/// A frame at render size `size` is to come: what it needs is made now, not in the frame.
pub fn prepare(size: [u32; 2]) {
    use gpu::Shader;
    let shaders: &[Shader] = match running() {
        Mode::Off => return,
        Mode::Occlusion => &[Shader::Occlusion, Shader::Filter],
        Mode::OcclusionHalf => &[Shader::HalfTrace, Shader::HalfApply, Shader::Filter],
        Mode::Contact => &[Shader::Contact, Shader::Filter],
        Mode::ContactAndSun => &[Shader::Contact, Shader::Sun, Shader::Filter],
    };
    let Some(host) = crate::host::host() else { return };
    for &shader in shaders {
        gpu::pass(&host.device, shader);
    }
    let _ = with_work(host, size, |_| ());
}

fn with_work<R>(host: &crate::host::Host, size: [u32; 2], run: impl FnOnce(&mut gpu::Work) -> R) -> Result<R, Refusal> {
    if size.contains(&0) {
        return Err(Refusal::Surface);
    }
    let mut work = work();
    if work.as_ref().is_none_or(|work| work.size() != size) {
        *work = gpu::Work::new(host, size);
    }
    work.as_mut().map(run).ok_or(Refusal::Dispatch)
}

/// The title's near and far structures, by the views its shaders read them through and by what
/// they were built at, and how far from the camera the near one reaches.
#[derive(Clone, Copy, Debug)]
pub struct Scene {
    pub views: [u64; 2],
    pub roots: [u64; 2],
    pub near_radius: f32,
}

/// A frame to trace.
pub struct Light {
    pub surfaces: Surfaces,
    pub scene: Scene,
    pub camera: crate::dlssfg::Camera,
    /// In pixels.
    pub jitter: [f32; 2],
    /// Towards the sun, one long. Only its lane needs it.
    pub to_sun: Option<[f32; 3]>,
    /// Counts the frames.
    pub frame: u64,
}

/// The title's light was kept in a frame.
pub fn refused(why: Refusal) {
    state::refused(why);
}

/// Writes the traced light into our texture. On an error the texture is as it was.
///
/// # Safety
/// `command` is the title's open list that the calling thread records, on which the title has
/// just asked for all four textures to be readable by shaders.
pub unsafe fn trace(command: usize, light: &Light) -> Result<(), Refusal> {
    let mode = running();
    let lane = light.surfaces.lane;
    if !mode.traces(lane) {
        return Err(Refusal::LightOff);
    }
    let sun = light.to_sun.filter(|_| lane == Lane::Sun);
    let size = light.surfaces.size;
    let host = crate::host::host().ok_or(Refusal::Dispatch)?;
    let lens = Lens::of_camera(&light.camera, size, light.jitter).ok_or(Refusal::NoView)?;
    let params = Params::current();
    // SAFETY: as this function's contract.
    let done = unsafe {
        surfaces::fill(command as crate::object::This, &light.surfaces, false, |list, reads| {
            let scene = crate::rt::lighting_scene(list, light.scene.views, light.scene.roots).ok_or(Refusal::NoScene)?;
            let near = NearSphere::of_live(light.scene.near_radius);
            with_work(host, size, |work| {
                let index = light.frame as u32;
                let mut frame = Frame { rays: Rays::Occlusion, lens, size, index, params: &params, near, history: 0 };
                let (zone, shader) = match (mode, lane) {
                    (_, Lane::Sun) => {
                        frame.rays = Rays::Sun(sun?);
                        ("layer: traced sun shadows", gpu::Shader::Sun)
                    }
                    (Mode::OcclusionHalf, _) => {
                        crate::cardzones::own(list, "layer: traced ambient occlusion, half resolution");
                        let params = params.at_half();
                        frame.params = &params;
                        let (images, history) = work.history.advance(epoch(), light.frame);
                        frame.history = history;
                        let words = frame.words();
                        return gpu::Job { list, host, work, reads }.half_occlusion(scene[0], images, &words);
                    }
                    (Mode::Contact | Mode::ContactAndSun, _) => {
                        frame.rays = Rays::Contact;
                        ("layer: traced contact shading", gpu::Shader::Contact)
                    }
                    _ => ("layer: traced ambient occlusion", gpu::Shader::Occlusion),
                };
                crate::cardzones::own(list, zone);
                gpu::Job { list, host, work, reads }.full(shader, scene, &frame.words(), params.filter)
            })?
            .ok_or(Refusal::Dispatch)
        })
    };
    if done.is_ok() && lane == Lane::Indirect && state::traced() {
        tracing::info!(mode = mode.name(), ?size, "traced light: first frame");
    }
    done
}

/// Writes the title's own light into our texture, which the title was already told to read.
///
/// # Safety
/// As [`trace`].
pub unsafe fn keep_stock(command: usize, surfaces: &Surfaces) -> Result<(), Refusal> {
    let host = crate::host::host().ok_or(Refusal::Dispatch)?;
    let mut words = [0; camera::WORDS];
    words[20..22].copy_from_slice(&surfaces.size);
    let output = match surfaces.lane {
        Lane::Indirect => gpu::Image::Light,
        Lane::Sun => gpu::Image::Sun,
    };
    // SAFETY: as this function's contract.
    unsafe {
        surfaces::fill(command as crate::object::This, surfaces, true, |list, reads| {
            with_work(host, surfaces.size, |work| gpu::Job { list, host, work, reads }.copy_stock(output, &words))?
                .ok_or(Refusal::Dispatch)
        })
    }
}
