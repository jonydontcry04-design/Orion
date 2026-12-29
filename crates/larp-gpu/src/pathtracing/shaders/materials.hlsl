// Adapted from VIPT, commit 759e553 (crates/larp-gpu/src/full_pt, GPL-3.0). Changes in ORION: the
// private buffer is as long as the picture needs, and no maker's denoiser is asked for.
// Runs on the root signature of standard:CS_RaytracingResolve
// (32738648a576fea0): where the title keeps the map of its waves.
//  976 set
#include "shared.hlsli"
cbuffer UserData : register(b0, space0) { uint4 ud[4]; };
ByteAddressBuffer lists : register(t252, space1);
ByteAddressBuffer shifts : register(t253, space1);
uint kindOf(uint slot) { return (shifts.Load(KINDS_AT + (slot & ~3u)) >> ((slot & 3u) << 3u)) & 127u; }
uint2 bufferOf(uint entry)
{
    uint v = lists.Load((ud[1].x >> 5u << 2u) + entry * 4u);
    if (v >> 31u) return uint2(606783u, v << 4u);
    uint slot = min(v & 0xfffffffu, 999999u);
    return uint2(slot, shifts.Load(slot << 2u));
}
[numthreads(1, 1, 1)]
void materials()
{
    // The map of where waves throw light, and what stretch of the world it is of ("putWaves").
    // (0, "none", where the slots hold something else)
    uint2 about = bufferOf(31u);
    uint tells = lists.Load((ud[1].x >> 5u << 2u) + 372u);
    if ((kindOf(about.x) & 63u) != 11u) about.x = 0u;
    if (kindOf(min(tells & 0xfffffffu, 606782u)) != 2u) tells = 0u;
    world.Store3(OFF_WAVES, uint3(about, tells));
    world.Store(976, 1u);
}
