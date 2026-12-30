// ORION. Runs on the root signature of the title's temporal filter of its indirect light
// (34fb51b8a0312e82), before it: where each pixel was in the last frame, by the title's own
// motion vectors, for our denoiser (clean.hlsl).
#include "shared.hlsli"
cbuffer UserData : register(b0, space0) { uint4 ud[2]; };
cbuffer CbMain : register(b128, space1) { uint4 cbMain_d[33]; };
ByteAddressBuffer camBuf : register(t128, space1);
Texture2D<float4> mvTex : register(t6, space2);

[numthreads(8, 8, 1)]
void moved(uint3 id : SV_DispatchThreadID)
{
    uint2 f = world.Load2(16);
    if (all(id.xy == 0u))
        world.Store(OFF_CLEAN, all(f == uint2(asfloat(cbMain_d[1].xy) + 0.5)) && f.x * f.y <= PIXELS ? world.Load(0) : 0u);
    if (any(id.xy >= f) || f.x * f.y > PIXELS) return;
    float2 uv = (float2(id.xy) + 0.5) / float2(f), scale = asfloat(camBuf.Load2(((ud[1].w & 3u) << 2) + 76u));
    uint2 size;
    mvTex.GetDimensions(size.x, size.y);
    float2 was = (uv + scale * mvTex.Load(int3(uint2(uv * float2(size)), 0)).xy) * float2(f) - 0.5;
    bool known = all(isfinite(was)) && all(was > -2.0) && all(was < float2(f) + 1.0);
    uint2 q = uint2(round((clamp(was, -2.0, 7600.0) + 512.0) * 8.0));
    world.Store(OFF_MOVED + (id.y * f.x + id.x) * 4u, known ? q.x | q.y << 16 : 0xffffffffu);
}
