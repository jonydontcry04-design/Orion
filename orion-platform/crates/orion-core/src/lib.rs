//! The parts of the Orion runtime that own state but touch no device: the
//! guest memory manager, the handle table, the sandboxed file system, the
//! on-disk cache, frame statistics, the log, and the configuration the engine
//! derives from the hardware it finds.

pub mod cache;
pub mod config;
pub mod handles;
pub mod hash;
pub mod log;
pub mod memory;
pub mod metrics;
pub mod vfs;
pub mod jobs;
pub mod telemetry;
