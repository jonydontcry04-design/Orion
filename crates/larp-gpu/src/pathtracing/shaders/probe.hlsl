// ORION's own, for the tests alone (tests.rs): what base.hlsli says of places they write down.
// 64 bytes each: 0 the place, from the camera; 12 its record; 16 which way it faces; 28 how wide
// the ray is. Over them comes the answer: from 32 the colour and how sure the picture is.
#include "path.hlsl"
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void probe(uint3 id : SV_DispatchThreadID)
{
    header();
    uint at = id.x * 64u;
    uint4 a = dump.Load4(at), b = dump.Load4(at + 16u);
    Hit h = (Hit)0;
    h.kind = 1u; h.position = asfloat(a.xyz); h.record = a.w; h.normal = asfloat(b.xyz);
    h.worldArea = 1.0; h.shaped = true;
    float sure = drawn(h.position, h.normal).a;
    dump.Store4(at + 32u, asuint(float4(baseColour(h, asfloat(b.w)), sure)));
}
