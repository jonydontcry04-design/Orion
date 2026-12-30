//! What Linux and macOS share: both run the Windows engine through a runner
//! that belongs to the player.
mod engine;
mod environment;
mod launch;
pub(crate) mod lease;
pub(crate) use engine::unpack_once;
pub(crate) use environment::*;
pub(crate) use launch::{RunningChild, has_game_window};
