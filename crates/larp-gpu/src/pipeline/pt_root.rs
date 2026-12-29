//! One more place in the root signatures of the few title passes the path tracer works with
//! (`crate::pathtracing::takes_world`): its private buffer, `u247` of space 1. The idea is VIPT's
//! (commit 759e553, `pipeline/host.rs`, GPL-3.0), whose change lies in the builder itself.
//!
//! The builder's text keys the shader cache, so it stays as it is: it finds `root_signature` here,
//! which passes everything on untouched unless [`with_place`] is around it. That is so only for
//! those passes and only in a run that asked for path tracing.

use super::*;
use std::cell::Cell;

const REGISTER: u32 = 247;
/// A root descriptor takes two DWORDs of the 64 there are.
const ROOM: u32 = larp_shader::emit::ROOT_SIGNATURE_DWORDS - 2;

#[derive(Clone, Copy, PartialEq)]
enum Place {
    None,
    Wanted,
    At(u32),
}
thread_local! {
    static PLACE: Cell<Place> = const { Cell::new(Place::None) };
}

/// Runs `build` for `shaders`; with what it made, the root parameter of the private buffer if they
/// are one compute shader that takes it and there was room.
pub(super) fn with_place<T>(shaders: &[Arc<Shader>], build: impl FnOnce() -> T) -> (T, Option<u32>) {
    let wanted = matches!(shaders, [s] if s.stage == "compute" && crate::pathtracing::takes_world(&s.hash));
    if !wanted {
        return (build(), None);
    }
    crate::pathtracing::prepare();
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            PLACE.set(Place::None);
        }
    }
    let _restore = Restore;
    PLACE.set(Place::Wanted);
    let made = build();
    let at = match PLACE.get() {
        Place::At(at) => Some(at),
        _ => {
            ::tracing::warn!(?shaders, "path tracing: no place in this pass's root signature");
            None
        }
    };
    (made, at)
}

pub(super) fn root_signature(
    device: &ID3D12Device,
    params: &[D3D12_ROOT_PARAMETER1],
    samplers: &[D3D12_STATIC_SAMPLER_DESC],
    flags: D3D12_ROOT_SIGNATURE_FLAGS,
) -> windows::core::Result<(ID3D12RootSignature, Arc<[u8]>)> {
    if PLACE.get() == Place::None {
        return super::root_signature(device, params, samplers, flags);
    }
    // The last layout that is tried is the one the pipeline has.
    PLACE.set(Place::Wanted);
    let taken = params.iter().any(|p| {
        // SAFETY: the union's member the parameter's type names.
        p.ParameterType == D3D12_ROOT_PARAMETER_TYPE_UAV && unsafe { p.Anonymous.Descriptor.ShaderRegister } == REGISTER
    });
    if taken || root_param_dwords(params) > ROOM {
        return super::root_signature(device, params, samplers, flags);
    }
    let mut more = params.to_vec();
    more.push(D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                ShaderRegister: REGISTER,
                RegisterSpace: ROOT_CBV_SPACE,
                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    });
    let made = super::root_signature(device, &more, samplers, flags)?;
    PLACE.set(Place::At(params.len() as u32));
    Ok(made)
}
