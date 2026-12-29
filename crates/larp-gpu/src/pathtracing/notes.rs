//! What the passes counted, in the log now and then: whether each step of a frame took place, and
//! how bright the title's light was against ours. Adapted from VIPT, commit 759e553
//! (`crates/larp-gpu/src/full_pt.rs`, `notes` and `tell`, GPL-3.0), much shortened.

use super::gpu::{Own, everything};
use crate::host::{Host, HostList};
use crate::hostmem::Pool;
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

const DUMP: usize = 4096;

struct Shot {
    /// Keeps the bytes mapped.
    _buffer: ID3D12Resource,
    at: usize,
    frame: u64,
}

/// In the frame's list, after its passes, with their root signature still set.
pub(super) fn take(list: &HostList, host: &Host, own: &Own, frame: u64) {
    if frame != 60 && !frame.is_multiple_of(600) {
        return;
    }
    let Some((buffer, at)) = host.shared_buffer(Pool::ReadBack, DUMP as u64) else { return };
    let l = &list.list;
    // SAFETY: a new buffer of that size, mapped as long as it lives, which the list holds.
    unsafe {
        std::ptr::write_bytes(at, 0, DUMP);
        l.SetComputeRootUnorderedAccessView(4, buffer.GetGPUVirtualAddress());
        l.SetPipelineState(&own.run.notes);
        l.Dispatch(1, 1, 1);
        l.ResourceBarrier(&[everything()]);
    }
    list.hold(Box::new(Shot { _buffer: buffer, at: at as usize, frame }));
}

impl Drop for Shot {
    fn drop(&mut self) {
        // SAFETY: the list that wrote it has retired, or never ran and left the zeros.
        let words = unsafe { std::slice::from_raw_parts(self.at as *const u32, DUMP / 4) };
        if words[0] != 0 {
            tell(self.frame, words);
        }
    }
}

fn tell(frame: u64, words: &[u32]) {
    let word = |at: usize| words[at / 4];
    let real = |at: usize| f32::from_bits(word(at));
    const PATH: usize = 1024;
    let share = word(PATH + 472).max(1) as f32 * 4096.0;
    let mean = |at: usize| word(PATH + at) as f32 / share;
    let marks = word(PATH + 128);
    let order: Vec<u32> = (0..marks.min(64)).map(|i| word(PATH + 132 + 4 * ((marks - marks.min(64) + i) as usize & 63)) & 255).collect();
    tracing::info!(
        frame, tick = word(0), picture = ?[word(16), word(20)], room = word(8), exposure = real(28), records = ?[word(32), word(36), word(40)],
        sun = ?[real(48), real(52), real(56)], sun_on = word(60), lamps = word(76), lamp_tick = word(92), sky_tick = word(96),
        rays = word(384), sky = word(388), cells_lit = word(2176), cells = word(2180), moved_tick = word(2192), clean_tick = word(2196),
        light_tick = word(PATH + 400), light_game = mean(464), light_ours = mean(468), gleam_game = mean(476), gleam_ours = mean(480),
        ?order, "path tracing: counted"
    );
    let reals = |at: usize, n: usize| (0..n).map(|i| real(at + 4 * i)).collect::<Vec<_>>();
    // By height, on the ground and on the side that gets the most.
    let lamps: Vec<String> = (0..6)
        .map(|i| (i, 2240 + i * 32))
        .map(|(i, at)| {
            format!(
                "{} m {}: all {:.4}, most {:.4} by {} (type {}, power {:.3}, bounds {:x}, reach {:.0} m) {:.0} m off",
                i / 2 * 8, if i % 2 == 0 { "up" } else { "sides" }, real(at), real(at + 4), word(at + 8) as i32, word(at + 16), real(at + 20), word(at + 24),
                1.0 / real(at + 28).max(1e-12).sqrt(), real(at + 12)
            )
        })
        .collect();
    tracing::info!(
        frame, sun = ?reals(64, 3), usual = real(124), changes = real(992), remembered = real(996), sky_by_height = ?reals(2208, 6), ?lamps,
        "path tracing: where the light comes from"
    );
}
