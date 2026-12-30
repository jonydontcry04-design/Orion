//! `LARP_MESH_CONSERVATIVE_OFF=<16-digit program hashes, comma-separated|cables|all>`:
//! mesh pipelines of these programs are made without the conservative
//! rasterization the title asks for.
//!
//! ka1qux's Clancy reports (`CLANCY_MESH_CONSERVATIVE`, GPL-3.0) that RDNA 3
//! cards lose the device in the draws of the title's hanging cables under
//! AMD's Windows driver, and do not with this flag off; far cables are then
//! slightly thinner. Not reproduced here, so nothing is on unless asked, and
//! any program a hang report names can be tried, not the cables alone.
//!
//! It changes the pipeline: the blob's name says so, and the switch counts for
//! the manifest's identity like any other that a pipeline depends on.

use std::sync::LazyLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF, D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON,
    D3D12_RASTERIZER_DESC,
};

/// The mesh program of the title's hanging cables.
const CABLES: &str = "38ad582f523fd7cf";

/// What a changed pipeline's description says more.
pub(super) const CHANGE: &str = " conservative left out";

/// The programs named, and the words that name none.
fn read(value: &str) -> (Vec<String>, Vec<String>) {
    let value = value.trim().to_ascii_lowercase();
    if matches!(value.as_str(), "" | "0" | "off") {
        return (Vec::new(), Vec::new());
    }
    let words = value.split(',').map(str::trim).filter(|w| !w.is_empty());
    words
        .map(|w| if w == "cables" { CABLES } else { w }.to_owned())
        .partition(|w| w == "all" || w.len() == 16 && w.bytes().all(|b| b.is_ascii_hexdigit()))
}

static ASKED: LazyLock<Vec<String>> = LazyLock::new(|| {
    let (programs, other) = read(&std::env::var("LARP_MESH_CONSERVATIVE_OFF").unwrap_or_default());
    if !other.is_empty() {
        tracing::warn!(
            ?other,
            "LARP_MESH_CONSERVATIVE_OFF: no 16-digit hash; left out"
        );
    }
    if !programs.is_empty() {
        tracing::info!(
            ?programs,
            "LARP_MESH_CONSERVATIVE_OFF: these mesh programs lose their conservative rasterization"
        );
    }
    programs
});

/// `raster` for mesh program `hash`, and whether that differs from what the
/// title asked for.
pub(super) fn raster(raster: D3D12_RASTERIZER_DESC, hash: &str) -> (D3D12_RASTERIZER_DESC, bool) {
    without(raster, hash, &ASKED)
}

fn without(
    mut raster: D3D12_RASTERIZER_DESC,
    hash: &str,
    programs: &[String],
) -> (D3D12_RASTERIZER_DESC, bool) {
    let named = programs
        .iter()
        .any(|p| p == "all" || p.eq_ignore_ascii_case(hash));
    let change = named && raster.ConservativeRaster == D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON;
    if change {
        raster.ConservativeRaster = D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF;
    }
    (raster, change)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_named_programs_that_ask_for_it_are_changed() {
        let on = D3D12_RASTERIZER_DESC {
            ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON,
            DepthBias: 7,
            ..Default::default()
        };
        let off = D3D12_RASTERIZER_DESC::default();
        let cables = read(" Cables ").0;
        assert_eq!(cables, [CABLES]);
        let (made, change) = without(on, "38AD582F523FD7CF", &cables);
        assert!(change);
        assert_eq!(
            made.ConservativeRaster,
            D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF
        );
        assert_eq!(made.DepthBias, 7, "nothing else changes");
        assert!(!without(on, "0123456789abcdef", &cables).1);
        assert!(
            !without(off, CABLES, &cables).1,
            "a pipeline without it keeps its name"
        );
        assert!(without(on, "0123456789abcdef", &read("all").0).1);
        for unset in ["", " ", "0", "off"] {
            assert!(!without(on, CABLES, &read(unset).0).1, "{unset:?}");
        }
        assert_eq!(read("cables,xyz,").1, ["xyz"]);
    }
}
