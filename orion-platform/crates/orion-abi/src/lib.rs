//! The Orion guest ABI: what a guest program and the runtime agree on.
//!
//! A guest is a 64-bit PE module that imports its services by name from
//! [`IMPORT_LIBRARY`] and exports [`ENTRY_EXPORT`]. Every service uses the
//! platform's C calling convention, takes plain integers, floats and pointers,
//! and returns a status from [`status`] or a handle (zero is never a handle).
//! This crate has no code that runs: it is the shared vocabulary.
#![no_std]

/// Raised when a service changes meaning. A guest built for another major
/// version is refused before any of its code runs.
pub const ABI_VERSION: u32 = 1;
pub const IMPORT_LIBRARY: &str = "orion_abi.dll";
pub const ENTRY_EXPORT: &str = "orion_main";
/// Optional export: a `u32` holding the ABI version the guest was built for.
pub const VERSION_EXPORT: &str = "orion_guest_abi";

pub mod status {
    pub const OK: i32 = 0;
    pub const BAD_HANDLE: i32 = -1;
    pub const BAD_POINTER: i32 = -2;
    pub const BAD_ARGUMENT: i32 = -3;
    pub const DENIED: i32 = -4;
    pub const NOT_FOUND: i32 = -5;
    pub const OUT_OF_BUDGET: i32 = -6;
    pub const TIMEOUT: i32 = -7;
    pub const IO: i32 = -8;
    pub const UNSUPPORTED: i32 = -9;
    pub const WRONG_THREAD: i32 = -10;
    pub const DEVICE_LOST: i32 = -11;
    pub const END: i32 = -12;

    pub fn name(code: i32) -> &'static str {
        match code {
            OK => "ok",
            BAD_HANDLE => "bad handle",
            BAD_POINTER => "bad pointer",
            BAD_ARGUMENT => "bad argument",
            DENIED => "denied",
            NOT_FOUND => "not found",
            OUT_OF_BUDGET => "out of budget",
            TIMEOUT => "timeout",
            IO => "input/output error",
            UNSUPPORTED => "unsupported",
            WRONG_THREAD => "wrong thread",
            DEVICE_LOST => "device lost",
            END => "end",
            _ => "unknown status",
        }
    }
}

pub mod log_level {
    pub const DEBUG: u32 = 0;
    pub const INFO: u32 = 1;
    pub const WARN: u32 = 2;
    pub const ERROR: u32 = 3;
}

pub mod file_mode {
    pub const READ: u32 = 0;
    /// Create or truncate, then write.
    pub const WRITE: u32 = 1;
    pub const APPEND: u32 = 2;
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemStats {
    pub budget_bytes: u64,
    pub committed_bytes: u64,
    pub peak_bytes: u64,
    pub live_allocations: u64,
    pub refused: u64,
}

pub mod pad {
    pub const A: u32 = 1 << 0;
    pub const B: u32 = 1 << 1;
    pub const X: u32 = 1 << 2;
    pub const Y: u32 = 1 << 3;
    pub const UP: u32 = 1 << 4;
    pub const DOWN: u32 = 1 << 5;
    pub const LEFT: u32 = 1 << 6;
    pub const RIGHT: u32 = 1 << 7;
    pub const START: u32 = 1 << 8;
    pub const BACK: u32 = 1 << 9;
    pub const LB: u32 = 1 << 10;
    pub const RB: u32 = 1 << 11;
    pub const L3: u32 = 1 << 12;
    pub const R3: u32 = 1 << 13;
    pub const SLOTS: u32 = 4;
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PadState {
    pub connected: u32,
    pub buttons: u32,
    /// Sticks in -1..=1 with the dead zone already removed; triggers in 0..=1.
    pub left_x: f32,
    pub left_y: f32,
    pub right_x: f32,
    pub right_y: f32,
    pub left_trigger: f32,
    pub right_trigger: f32,
    /// Changes whenever the state does.
    pub sequence: u32,
    /// 0 none, 1 controller, 2 keyboard, 3 script.
    pub source: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioStats {
    pub submitted_frames: u64,
    pub played_frames: u64,
    pub queued_frames: u64,
    /// Device periods in which the queue ran dry while the stream was fed.
    pub underruns: u64,
    pub period_ns: u64,
    /// 0 none, 1 a real output device, 2 the silent timed device.
    pub backend: u32,
    pub rate: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    pub frame: u64,
    pub last_frame_ns: u64,
    pub card_committed_bytes: u64,
    pub card_budget_bytes: u64,
    pub width: u32,
    pub height: u32,
    /// Non-zero once the window was asked to close.
    pub close_requested: u32,
    pub draws_last_frame: u32,
}

/// The graphics command stream. A buffer is a run of commands; each starts
/// with a 32-bit opcode followed by the fixed payload listed here, all little
/// endian. The runtime checks every command before it reaches the device.
pub mod gfx {
    /// Payload: 4 × f32 colour.
    pub const CLEAR: u32 = 1;
    /// Payload: u32 pipeline id.
    pub const PIPELINE: u32 = 2;
    /// Payload: u32 vertex buffer id.
    pub const VERTICES: u32 = 3;
    /// Payload: 16 × f32, visible to both shader stages at register b0.
    pub const CONSTANTS: u32 = 4;
    /// Payload: u32 vertex count, u32 first vertex, u32 instance count.
    pub const DRAW: u32 = 5;
    /// Payload: u32 texture id, bound at t0 with a linear sampler at s0.
    pub const TEXTURE: u32 = 6;
    /// Payload: u32 index buffer id.
    pub const INDICES: u32 = 7;
    /// Payload: u32 index count, u32 first index, u32 instance count, u32
    /// vertex added to every index.
    pub const DRAW_INDEXED: u32 = 8;

    pub const fn payload_bytes(opcode: u32) -> Option<usize> {
        match opcode {
            CLEAR => Some(16),
            PIPELINE | VERTICES | TEXTURE | INDICES => Some(4),
            DRAW_INDEXED => Some(16),
            CONSTANTS => Some(64),
            DRAW => Some(12),
            _ => None,
        }
    }

    /// One vertex: position, colour, texture coordinate.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Vertex {
        pub position: [f32; 3],
        pub color: [f32; 4],
        pub uv: [f32; 2],
    }
    pub const VERTEX_BYTES: usize = 36;

    /// How a pipeline treats depth and what is already in the target.
    pub mod pipeline_flags {
        /// Keep a fragment only if it is nearer than what was drawn there.
        pub const DEPTH_TEST: u32 = 1 << 0;
        /// Record the depth of what is drawn.
        pub const DEPTH_WRITE: u32 = 1 << 1;
        /// Mix with the target by the fragment's alpha.
        pub const BLEND_ALPHA: u32 = 1 << 2;
        /// Add to the target.
        pub const BLEND_ADDITIVE: u32 = 1 << 3;
        /// Skip triangles that face away (clockwise is the front).
        pub const CULL_BACK: u32 = 1 << 4;
        pub const ALL: u32 = (1 << 5) - 1;
    }

    pub mod open_flags {
        /// Render to an off-screen target; no window is created.
        pub const HEADLESS: u32 = 1 << 0;
        pub const VSYNC: u32 = 1 << 1;
    }
    pub const MAX_COMMAND_BYTES: usize = 16 << 20;
    pub const MAX_DRAWS_PER_FRAME: u32 = 1 << 20;
}

pub mod net {
    /// Hosts a guest may reach unless its profile says otherwise.
    pub const LOOPBACK_ONLY: &str = "127.0.0.1";
}
