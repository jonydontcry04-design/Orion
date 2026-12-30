//! The base colour the title has drawn, for what our rays meet on the screen: which of its
//! targets holds it, and its copy into the private buffer before our passes (`OFF_TINT`).
//! `shaders/base.hlsli` reads it, and says what stands in for it where there is none.

use super::memory::{Room, World};
use crate::barriers::{ACCESS_COMMON, ACCESS_COPY_SOURCE, SYNC_ALL, SYNC_COPY, around, holds, record_textures};
use crate::host::HostList;
use std::sync::Mutex;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// The formats of the targets of the pass that draws the surfaces, colour first; Ray
/// Reconstruction finds it by the same (`crate::rr::BUILT_IN`).
const PASS: [u32; 6] = [29, 28, 28, 28, 34, 28];
/// Frames a target may not have been bound for and still count.
const FRESH: u64 = 4;

/// The colour targets seen last, whatever their size, and in which frame.
static SEEN: Mutex<[(usize, u64); 4]> = Mutex::new([(0, 0); 4]);

/// The title binds targets: format 0 is the texture's own.
pub(crate) fn note_targets(targets: impl ExactSizeIterator<Item = (usize, u32)> + Clone, depth: bool) {
    if !super::enabled() || !depth || !surfaces(targets.clone()) {
        return;
    }
    if let Some((colour, _)) = targets.into_iter().next() {
        seen(&mut SEEN.lock().unwrap_or_else(|e| e.into_inner()), colour, crate::queue::presented());
    }
}

fn surfaces(mut targets: impl ExactSizeIterator<Item = (usize, u32)>) -> bool {
    targets.len() == PASS.len() && PASS.iter().all(|&f| targets.next().is_some_and(|(at, format)| at != 0 && (format == 0 || format == f)))
}

fn seen(all: &mut [(usize, u64); 4], colour: usize, frame: u64) {
    let place = all.iter().position(|(at, _)| *at == colour).or_else(|| (0..all.len()).min_by_key(|&i| all[i].1)).unwrap_or(0);
    all[place] = (colour, frame);
}

/// How long a row of the copy is, as a copy wants it; none where it does not fit its area.
pub(super) fn pitch([w, h]: [u32; 2], room: Room) -> Option<u32> {
    let pitch = w.checked_mul(4)?.checked_next_multiple_of(256)?;
    (w != 0 && h != 0 && u64::from(pitch) * u64::from(h) <= room.tint_bytes()).then_some(pitch)
}

/// The word of the shaders' `scenes` for such a row; `pitch` is a multiple of 256.
pub(super) fn word(pitch: u32) -> u32 {
    pitch / 256 << 8
}

/// Copies the colour of this picture where the shaders look for it: [`word`], or why not. The
/// private buffer has been written to in this list.
pub(super) fn copy(list: &HostList, world: &World, picture: [u32; 2]) -> Result<u32, &'static str> {
    let pitch = pitch(picture, world.room).ok_or("the picture is too large")?;
    let now = crate::queue::presented();
    let mut all = *SEEN.lock().unwrap_or_else(|e| e.into_inner());
    all.sort_unstable_by_key(|(_, frame)| std::cmp::Reverse(*frame));
    let mut why = "no target seen";
    for (at, frame) in all {
        if at == 0 || now.saturating_sub(frame) > FRESH {
            continue;
        }
        why = "no target of the picture's size";
        let Some(held) = crate::resource::held_texture(at) else { continue };
        let Some(source) = crate::resource::host_copy_made(held.get()) else { continue };
        // SAFETY: the host copy pins the texture.
        let desc = unsafe { source.texture.GetDesc() };
        if (desc.Width, desc.Height) != (u64::from(picture[0]), picture[1]) || desc.DepthOrArraySize != 1 || desc.SampleDesc.Count != 1 {
            continue;
        }
        if !matches!(desc.Format, DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB) {
            return Err("another format");
        }
        // The gather reads the normals drawn beside it: the pass is over, and what a program may
        // read can be copied too, unless this very list says otherwise.
        let mut sync = Vec::new();
        if source.rest().is_none() {
            let layout = list.layout_behind(&source, crate::rrraw::Binding::Read).ok_or("its layout is not known")?;
            if !holds(layout, ACCESS_COPY_SOURCE) {
                return Err("it is still written to");
            }
            let [mut wait, _] = around(&source.texture, [0; 6], layout, ACCESS_COPY_SOURCE);
            (wait.sync, wait.access, wait.layout) = ([SYNC_ALL, SYNC_COPY], [ACCESS_COMMON, ACCESS_COPY_SOURCE], [layout; 2]);
            sync.push(wait);
        }
        const SHADER_READ: u32 = 0x40 | 0x80;
        list.note_gpu_work();
        list.flush_pending_barriers();
        if source.rest().is_some() {
            list.uses(held.get(), &source, ACCESS_COPY_SOURCE);
            list.flush_pending_barriers();
        }
        record_textures(&list.list, &sync);
        // SAFETY: an open list; the source may be copied from, and the rows fit the area.
        unsafe { rows(&list.list, &source.texture, &world.buffer, world.room.tints(), picture, pitch) };
        if source.rest().is_some() {
            list.uses(held.get(), &source, SHADER_READ);
            list.flush_pending_barriers();
        }
        list.keep(&source.texture);
        return Ok(word(pitch));
    }
    Err(why)
}

/// # Safety
/// `l` is open, `from` may be copied from and has four bytes a pixel, `to` was last written to as
/// an unordered access buffer and has room for the rows at `at`.
pub(super) unsafe fn rows(l: &ID3D12GraphicsCommandList, from: &ID3D12Resource, to: &ID3D12Resource, at: u64, [w, h]: [u32; 2], pitch: u32) {
    // SAFETY (of both copies of a pointer): a location borrows its resource and never releases it.
    let place = |r: &ID3D12Resource, kind, anonymous| D3D12_TEXTURE_COPY_LOCATION { pResource: unsafe { std::mem::transmute_copy(r) }, Type: kind, Anonymous: anonymous };
    let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: at,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R8G8B8A8_UNORM, Width: w, Height: h, Depth: 1, RowPitch: pitch },
    };
    let target = place(to, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint });
    let source = place(from, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 });
    let all = D3D12_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
    // SAFETY: the caller's.
    unsafe {
        super::gpu::turn(l, to, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST);
        l.CopyTextureRegion(&target, 0, 0, 0, &source, Some(&all));
        super::gpu::turn(l, to, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pass_is_known_by_its_formats_and_the_newest_target_wins() {
        let pass = PASS.map(|f| (1usize, f));
        assert!(surfaces(pass.into_iter()));
        assert!(surfaces(PASS.map(|_| (1usize, 0)).into_iter()), "views that name no format");
        for wrong in 0..PASS.len() {
            let mut other = pass;
            other[wrong].1 = 10;
            assert!(!surfaces(other.into_iter()), "{wrong}");
            other[wrong] = (0, PASS[wrong]);
            assert!(!surfaces(other.into_iter()), "{wrong}");
        }
        assert!(!surfaces(pass[..5].iter().copied()));
        let mut all = [(0, 0); 4];
        (1..=6).for_each(|i| seen(&mut all, i, i as u64));
        seen(&mut all, 4, 9);
        all.sort_unstable();
        assert_eq!(all, [(3, 3), (4, 9), (5, 5), (6, 6)]);
    }
}
