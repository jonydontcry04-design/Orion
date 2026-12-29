//! The title's textures a traced lighting pass reads, and the one it fills, on the title's list.
//! Adapted from larp-more-better v0.9.1 (`crates/larp-gpu/src/rr_frontdoor.rs`,
//! `validate_light_surfaces` and `light_pass_detailed`, GPL-3.0-or-later).

use super::Refusal;
use super::gpu::{READ, Source};
use crate::barriers;
use crate::host::{HostList, transition};
use crate::object::This;
use crate::resource::{Held, HostTexture};
use crate::rrraw::Binding;
use std::sync::Arc;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// Which of the title's lights a pass stands in for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Lane {
    /// The indirect light the scene is lit with.
    Indirect = 0,
    /// The mask of the sun's shadows, the square root of how much of it is seen.
    Sun = 1,
}

/// The scene's depth, its normals, the title's light and the target of ours, as the title made
/// each, with the shader views of the last two.
#[derive(Clone, Copy, Debug)]
pub struct Surfaces {
    pub lane: Lane,
    pub size: [u32; 2],
    pub ids: [usize; 4],
    pub light: u64,
    pub target: u64,
}

struct Surface {
    id: Held,
    copy: Arc<HostTexture>,
}

impl Surface {
    fn of(id: usize) -> Result<Self, Refusal> {
        let id = crate::resource::held_texture(id).ok_or(Refusal::Surface)?;
        // Shown through another texture's memory: which of the two holds the picture is not known.
        if crate::resource::alias_of(id.get()).is_some() {
            return Err(Refusal::Surface);
        }
        // One that rests in a state of the layer's choosing is not the title's own.
        let copy = crate::resource::host_copy(id.get()).filter(|copy| copy.rest().is_none()).ok_or(Refusal::Surface)?;
        Ok(Self { id, copy })
    }

    fn texture(&self) -> &ID3D12Resource {
        &self.copy.texture
    }
}

/// The format the title's shaders read texture `expected` in through the view at `handle`.
fn typed(handle: u64, expected: usize) -> Option<DXGI_FORMAT> {
    use crate::descriptor::View;
    let (id, words) = match crate::descriptor::view(handle)? {
        View::Shader(id, words) => (id, words?),
        View::Placed(false, desc, words) => {
            let address = u64::from(words[10]) | u64::from(words[11]) << 32;
            let (id, _) = crate::resource::cast_at(address, &desc, words[0])?.ok()?;
            (id as usize, words[..10].try_into().ok()?)
        }
        _ => return None,
    };
    shown(id, expected, &words)
}

/// Of a plain view of the whole first level of a flat texture.
fn shown(id: usize, expected: usize, words: &[u32; 10]) -> Option<DXGI_FORMAT> {
    let plain = id == expected
        && words[1] == D3D12_SRV_DIMENSION_TEXTURE2D.0 as u32
        && words[2] == D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING
        && words[4] == 0
        && words[6] == 0;
    plain.then(|| DXGI_FORMAT(crate::resource::pc_format(words[0]) as i32))
}

fn family(format: DXGI_FORMAT, typeless: DXGI_FORMAT) -> bool {
    matches!(
        (typeless, format),
        (DXGI_FORMAT_R8_TYPELESS, DXGI_FORMAT_R8_UNORM)
            | (DXGI_FORMAT_R16G16B16A16_TYPELESS, DXGI_FORMAT_R16G16B16A16_FLOAT)
    )
}

/// The formats the title's light may be read in; the target is as our textures are.
fn formats(lane: Lane, stock: DXGI_FORMAT, target: DXGI_FORMAT) -> Result<(), Refusal> {
    let (readable, ours) = match lane {
        Lane::Indirect => (
            matches!(stock, DXGI_FORMAT_R9G9B9E5_SHAREDEXP | DXGI_FORMAT_R16G16B16A16_FLOAT),
            DXGI_FORMAT_R16G16B16A16_FLOAT,
        ),
        Lane::Sun => (stock == DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8_UNORM),
    };
    if readable && target == ours { Ok(()) } else { Err(Refusal::Format) }
}

struct Checked {
    surfaces: [Surface; 4],
    stock: DXGI_FORMAT,
}

fn check(asked: &Surfaces) -> Result<Checked, Refusal> {
    let stock = typed(asked.light, asked.ids[2]).ok_or(Refusal::Format)?;
    let target = typed(asked.target, asked.ids[3]).ok_or(Refusal::Format)?;
    formats(asked.lane, stock, target)?;
    let [d, n, l, t] = asked.ids.map(Surface::of);
    let surfaces = [d?, n?, l?, t?];
    // SAFETY: plain queries of live resources.
    let descs = surfaces.each_ref().map(|s| unsafe { s.texture().GetDesc() });
    for (i, desc) in descs.iter().enumerate() {
        let whole = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
            && desc.DepthOrArraySize == 1
            && desc.MipLevels == 1
            && desc.SampleDesc.Count == 1
            && desc.Width == u64::from(asked.size[0])
            && desc.Height == asked.size[1]
            && !desc.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE);
        if !whole || surfaces[..i].iter().any(|other| other.texture() == surfaces[i].texture()) {
            return Err(Refusal::Surface);
        }
    }
    let shows = |i: usize, format: DXGI_FORMAT| {
        let own = descs[i].Format;
        own == format || family(format, own) || surfaces[i].copy.casts().contains(&(format.0 as u32))
    };
    let fits = descs[0].Format == DXGI_FORMAT_R32G8X24_TYPELESS
        && matches!(descs[1].Format, DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM)
        && shows(2, stock)
        && (descs[3].Format == target || family(target, descs[3].Format));
    if fits { Ok(Checked { surfaces, stock }) } else { Err(Refusal::Format) }
}

/// The barriers that let the first level of `surface` be used for `access`, and back.
fn bracket(list: &HostList, surface: &Surface, access: u32) -> Result<Option<[barriers::Texture; 2]>, Refusal> {
    // Every one was asked to be readable by shaders just before, on this list or an earlier one.
    let layout = list
        .layout_behind(&surface.copy, Binding::Read)
        .filter(|&layout| layout != barriers::LAYOUT_UNDEFINED)
        .ok_or(Refusal::Layout)?;
    let held = access != barriers::ACCESS_COPY_DEST && barriers::holds(layout, access);
    Ok((!held).then(|| barriers::around(surface.texture(), [0; 6], layout, access)))
}

fn emit(list: &HostList, pairs: &[[barriers::Texture; 2]], side: usize) {
    let side: Vec<_> = pairs.iter().map(|pair| pair[side]).collect();
    barriers::record_textures7(&list.list7, &side);
}

/// Has `run` make the light of the frame from the title's depth, normals and light, and copies it
/// into the target: a whole copy, which also begins a target that shares its memory with another.
/// With `straight`, the title's own light is copied where the formats allow it.
///
/// # Safety
/// `command` is the title's open list that the calling thread records.
pub(super) unsafe fn fill(
    command: This,
    asked: &Surfaces,
    straight: bool,
    run: impl FnOnce(&HostList, [Source<'_>; 3]) -> Result<ID3D12Resource, Refusal>,
) -> Result<(), Refusal> {
    let Checked { surfaces, stock } = check(asked)?;
    let mut outcome = Err(Refusal::NoContext);
    crate::list::with_state(command, |list, state| {
        // SAFETY: an open list.
        if unsafe { list.list.GetType() } != D3D12_COMMAND_LIST_TYPE_DIRECT {
            return;
        }
        outcome = record(list, &surfaces, stock, straight, run);
        // Whatever `run` recorded before it gave up set a pipeline of its own.
        state.after_foreign(list);
    });
    outcome
}

fn record(
    list: &HostList,
    surfaces: &[Surface; 4],
    stock: DXGI_FORMAT,
    straight: bool,
    run: impl FnOnce(&HostList, [Source<'_>; 3]) -> Result<ID3D12Resource, Refusal>,
) -> Result<(), Refusal> {
    const READS: u32 = 0x40;
    const COPIED_TO: u32 = 0x400;
    let [depth, normal, light, target] = surfaces;
    // SAFETY: plain queries of live resources.
    let same = unsafe { light.texture().GetDesc().Format == target.texture().GetDesc().Format };
    let straight = straight && same;
    if !straight {
        [depth, normal].into_iter().for_each(|read| _ = list.uses(read.id.get(), &read.copy, READS));
    }
    list.uses(light.id.get(), &light.copy, READS);
    list.uses(target.id.get(), &target.copy, COPIED_TO);
    // What those queued goes first, then the layouts are the ones our commands find.
    barriers::flush(list);
    list.mark_work();
    let to = bracket(list, target, barriers::ACCESS_COPY_DEST)?;
    let write = |from: &ID3D12Resource| {
        emit(list, to.as_slice(), 0);
        // SAFETY: two whole textures of one size and family, both held by the list.
        unsafe { list.list.CopyResource(target.texture(), from) };
        emit(list, to.as_slice(), 1);
    };
    if straight {
        let from = bracket(list, light, barriers::ACCESS_COPY_SOURCE)?;
        emit(list, from.as_slice(), 0);
        write(light.texture());
        emit(list, from.as_slice(), 1);
        return Ok(());
    }
    let mut pairs = Vec::new();
    for surface in [depth, normal, light] {
        pairs.extend(bracket(list, surface, barriers::ACCESS_SHADER_RESOURCE)?);
    }
    emit(list, &pairs, 0);
    let made = run(
        list,
        [
            Source { resource: depth.texture(), format: DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS },
            Source { resource: normal.texture(), format: DXGI_FORMAT_R8G8B8A8_UNORM },
            Source { resource: light.texture(), format: stock },
        ],
    );
    if let Ok(made) = &made {
        let copied = D3D12_RESOURCE_STATE_COPY_SOURCE;
        // SAFETY: a texture of ours that rests in `READ`, held by the list.
        unsafe { list.list.ResourceBarrier(&[transition(made, READ, copied)]) };
        write(made);
        // SAFETY: as above.
        unsafe { list.list.ResourceBarrier(&[transition(made, copied, READ)]) };
    }
    emit(list, &pairs, 1);
    made.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_view_of_the_named_texture_tells_its_format() {
        let plain = [67, 4, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, 0, 0, 1, 0, 0, 0, 0];
        assert_eq!(shown(7, 7, &plain), Some(DXGI_FORMAT_R9G9B9E5_SHAREDEXP));
        assert_eq!(shown(8, 7, &plain), None);
        for (at, value) in [(1, 5), (2, 0), (4, 1), (6, 1)] {
            let mut other = plain;
            other[at] = value;
            assert_eq!(shown(7, 7, &other), None, "word {at}");
        }
    }

    #[test]
    fn the_light_is_read_as_the_title_reads_it_and_written_as_ours() {
        let (shared, float) = (DXGI_FORMAT_R9G9B9E5_SHAREDEXP, DXGI_FORMAT_R16G16B16A16_FLOAT);
        assert_eq!([shared, float].map(|stock| formats(Lane::Indirect, stock, float)), [Ok(()); 2]);
        assert_eq!(formats(Lane::Indirect, shared, shared), Err(Refusal::Format));
        let mask = DXGI_FORMAT_R8_UNORM;
        assert_eq!(formats(Lane::Sun, mask, mask), Ok(()));
        assert_eq!(formats(Lane::Indirect, mask, float), Err(Refusal::Format));
        assert_eq!(formats(Lane::Sun, float, float), Err(Refusal::Format));
        assert!(family(float, DXGI_FORMAT_R16G16B16A16_TYPELESS) && !family(float, DXGI_FORMAT_R8_TYPELESS));
    }
}
