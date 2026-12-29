//! The private buffer of the path tracer: how long it is, when it is made, and who holds it.
//! VIPT's is as long as the largest picture it takes. ORION's is as long as the picture being
//! drawn, is not there while the option is off, and is made beside the game.
use crate::hostmem::Pool;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Release}};
use std::sync::{Arc, Mutex};
use windows::Win32::Graphics::Direct3D12::*;

/// Cells that may get new light in one frame (`TODO_MAX`), and places known by where their
/// light comes from (`HINTS`).
pub(super) const TODO: u64 = 1 << 16;
pub(super) const HINTS: u64 = 1 << 14;
/// The rows of the light cache and of the rays need so many, however small the picture.
const LEAST: u32 = 1 << 18;
/// `ray.x` of `stages.hlsl` has 23 bits for a pixel.
pub(super) const MOST: u32 = 1 << 23;

/// What the lengths of the areas of `shared.hlsli` follow from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Room {
    pub(super) pixels: u32,
    pub(super) cells_log2: u32,
    /// Whether water, or glass, in front of the picture has rays of ours; and whether glass has.
    pub(super) panes: bool,
    pub(super) glazed: bool,
    /// Whether a pixel sends two ways of each kind: twice the rays.
    pub(super) twice: bool,
}

/// The areas that do not grow with the picture, one after another up to `OFF_PATHS`.
const SMALL: u64 =
    4096 + 256 * 256 * 8 + 256 * 256 * 8 + 256 * 256 + (64 + 64 * 36 * 24 * 16) + (48 * 48 * 12 * 32 + 1088);

impl Room {
    /// Room for a picture of this size, in whole tiles of 8 x 8.
    pub(super) fn of([width, height]: [u32; 2], cells_log2: u32, panes: bool, twice: bool) -> Option<Room> {
        let tiles = u64::from(width.div_ceil(8)) * u64::from(height.div_ceil(8));
        let pixels = u32::try_from((tiles * 64).next_multiple_of(1024)).ok()?.max(LEAST);
        (width != 0 && height != 0 && pixels < MOST).then_some(Room { pixels, cells_log2, panes, glazed: false, twice })
    }

    /// The same with room for what glass mirrors.
    pub(super) fn glazed(self, glazed: bool) -> Room {
        Room { panes: self.panes || glazed, glazed, ..self }
    }

    /// The second word a shader reads its room from (`gRoom`).
    pub(super) fn word(self) -> u32 {
        self.cells_log2 | u32::from(self.panes) << 5 | u32::from(self.twice) << 6 | u32::from(self.glazed) << 7
    }

    /// In how many goes the rays run: one for each pixel at a time.
    pub(super) fn parts(self) -> u32 {
        if self.twice { 4 } else { 2 }
    }

    /// Where the title's own base colours are copied to: `OFF_TINT` of `shared.hlsli`.
    pub(super) fn tints(self) -> u64 {
        let p = u64::from(self.pixels);
        let part = |there: bool| if there { p } else { 0 };
        let light = 65536 + p * 40 + p / 16 + SMALL + p * 56;
        let cache = 256 + (1u64 << self.cells_log2) * 56 + TODO * 4;
        let rays = 64 + p * 16 * u64::from(self.parts()) + p * 4;
        let hints = HINTS * (16 + 512 + 512 + 32) + p * 4;
        let known = 256 + p / 4 * 16 + 16384 * 16 + p / 4 * 3 + 49152 + 17664 + 133120;
        let front = 256 + part(self.panes) * 12 + part(self.glazed) * 24 + p / 8 + 8192 + 4096 + 16 + p / 4 + 16384 + 256 + part(self.panes) * 16;
        let clean = 256 + p * (56 + 8 + 8);
        (light + cache + rays + hints + known + front + TODO * 24 + clean).next_multiple_of(512)
    }

    /// The length of that area: rows are a little longer than the picture is wide.
    pub(super) fn tint_bytes(self) -> u64 {
        u64::from(self.pixels) * 4 + (1 << 19)
    }

    /// `OFF_END` of `shared.hlsli`; a test holds them together.
    pub(super) fn bytes(self) -> u64 {
        self.tints() + self.tint_bytes()
    }

    /// Whether what is there serves `wanted` too, without holding much more than it needs.
    fn serves(self, wanted: Room) -> bool {
        (self.cells_log2, self.panes, self.glazed, self.twice) == (wanted.cells_log2, wanted.panes, wanted.glazed, wanted.twice)
            && self.pixels >= wanted.pixels
            && u64::from(self.pixels) * 10 <= u64::from(wanted.pixels) * 13
    }
}

pub(super) struct World {
    pub(super) buffer: ID3D12Resource,
    pub(super) room: Room,
}

static WORLD: Mutex<Option<Arc<World>>> = Mutex::new(None);
static MAKING: AtomicBool = AtomicBool::new(false);
/// When the card last had no room for it, in milliseconds as `state` counts them; 0: it had.
static NO_MEMORY: AtomicU64 = AtomicU64::new(0);
/// How long until it is asked again: the title may have let go of textures since.
const AGAIN: u64 = 5000;

pub(super) fn world() -> Option<Arc<World>> {
    WORLD.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The card had no memory for it.
pub(super) fn refused() -> bool {
    NO_MEMORY.load(Acquire) != 0
}
/// Whether it is too soon to ask again.
fn rests(refused: u64, now: u64) -> bool {
    refused != 0 && now.saturating_sub(refused) < AGAIN
}

/// The buffer for such a picture, or none while it is being made. Lists that name the one before
/// hold it until the card is done with them.
pub(super) fn wanted(room: Room) -> Option<Arc<World>> {
    let mut world = WORLD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(there) = world.as_ref().filter(|w| w.room.serves(room)) {
        return Some(there.clone());
    }
    if rests(NO_MEMORY.load(Acquire), super::state::now()) || MAKING.swap(true, Acquire) {
        return None;
    }
    *world = None;
    drop(world);
    let make = move || {
        match make(room) {
            Some(made) => {
                tracing::info!(pixels = room.pixels, mb = room.bytes() >> 20, "path tracing: memory ready");
                NO_MEMORY.store(0, Release);
                *WORLD.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(made));
            }
            None => {
                if !refused() {
                    tracing::warn!(pixels = room.pixels, mb = room.bytes() >> 20, "path tracing: no memory on the card, asked for again now and then");
                }
                NO_MEMORY.store(super::state::now(), Release);
            }
        }
        MAKING.store(false, Release);
    };
    if std::thread::Builder::new().name("pt-memory".into()).spawn(make).is_err() {
        NO_MEMORY.store(super::state::now(), Release);
        MAKING.store(false, Release);
    }
    None
}

/// Whether the card still has this much of what the system gives this process, and some to spare.
fn fits(bytes: u64) -> bool {
    const SPARE: u64 = 256 << 20;
    crate::host::host()
        .and_then(|host| host.video_memory())
        .is_none_or(|[budget, used, ..]| used.saturating_add(bytes + SPARE) <= budget)
}

fn make(room: Room) -> Option<World> {
    if !fits(room.bytes()) {
        return None;
    }
    let host = crate::host::host()?;
    let buffer = host.uav_buffer(Pool::RayTracing, room.bytes())?;
    begin(host, &buffer, room).inspect_err(|e| tracing::warn!(%e, "path tracing: memory not begun")).ok()?;
    Some(World { buffer, room })
}

/// Writes its room into a new buffer, which is all zeros, on a queue of its own, and waits.
pub(super) fn begin(host: &crate::host::Host, buffer: &ID3D12Resource, room: Room) -> windows::core::Result<()> {
    let empty = windows::core::Error::empty;
    let (head, at) = host.shared_buffer(Pool::RayTracing, 256).ok_or_else(empty)?;
    // SAFETY: a mapped buffer of 256 bytes. The queue, the list and both buffers live until the
    // card has done the copy, which is waited for.
    unsafe {
        at.cast::<[u32; 4]>().write_unaligned([0, 0, room.pixels, room.word()]);
        let kind = D3D12_COMMAND_LIST_TYPE_COMPUTE;
        let device = &host.device;
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() })?;
        let pool: ID3D12CommandAllocator = device.CreateCommandAllocator(kind)?;
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &pool, None)?;
        list.CopyBufferRegion(buffer, 0, &head, 0, 16);
        list.Close()?;
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list)?)]);
        queue.Signal(&fence, 1)?;
        fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default())
    }
}
