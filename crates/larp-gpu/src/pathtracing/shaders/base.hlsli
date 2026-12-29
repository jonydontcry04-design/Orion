// ORION's own: the base colour of what a ray meets, for the light that bounces off it. No
// material program of the game is followed here. Two things are asked, the surest first:
//  1. the picture: where the place is on the screen and nothing stands before it, the game has
//     drawn its colour already ("drawn", from the copy in OFF_TINT);
//  2. the material's own diffuse texture, plain, or a grey ("textured").
// Each counts by how sure it is, so that nothing jumps where a place leaves the screen.
// (The cells of the light cache kept the colours the picture had shown, too, and "drawn" took the
// mean of four pixels: 6 % of all the time for 1 % less error, measured in a town whose textures
// are all grey. Both are gone.)
#define GREY 0.3
static bool gCut;  // whether it is a sheet with holes: leaves, or a fence
static bool gCoat; // whether it is painted and varnished: a vehicle
#define COAT_ROUGH 0.12

float3 fromScreen(uint v)
{
    float3 c = float3(v & 255u, (v >> 8) & 255u, (v >> 16) & 255u) / 255.0;
    return select(c <= 0.04045, c / 12.92, pow((c + 0.055) / 1.055, 2.4));
}
// How far one pixel's surface is that of the place: "off" from its plane, in what is allowed;
// "same" the cosine between the two normals. The picture's has the relief of its texture.
float agrees(float off, float same) { return saturate(2.0 - off) * smoothstep(0.35, 0.7, same); }

// The colour the picture shows at a place (from the camera of this pass), and how sure that is.
// The pixel it falls on is asked: if that is on another surface it has no say.
float4 drawn(float3 place, float3 n)
{
    uint pitch = (scenes >> 8) * 256u;
    if (pitch == 0u) return 0.0;
    // The picture may be of the camera before this one's: glass is traced ahead of the gather.
    Camera by = gCam;
    if (EARLY) by = camera(gTick);
    float3 p = place + (gCam.position - by.position), yz = cross(by.y, by.z);
    float det = dot(by.x, yz), c = dot(p, cross(by.x, by.y)) / det;
    if (!(c > 0.1)) return 0.0;
    float2 size = float2(gFull), at = (float2(dot(p, yz), -dot(p, cross(by.z, by.x))) / (det * c) * 0.5 + 0.5) * size;
    float2 inner = min(at, size - at);
    if (any(inner <= 1.0)) return 0.0;
    uint2 q = min(uint2(at), gFull - 1u);
    if (q.x * 4u >= pitch) return 0.0;
    uint2 g = world.Load2(OFF_FG + (q.y * gFull.x + q.x) * 16u);
    float z = asfloat(g.x);
    if (!(abs(z - c) < 0.1 * c + 0.1)) return 0.0;
    float2 ndc = (float2(q) + 0.5) / size * 2.0 - 1.0;
    float3 there = (by.x * ndc.x - by.y * ndc.y + by.z) * z;
    float sure = agrees(abs(dot(there - p, n)) / (0.012 + 0.004 * c), dot(unpackNormal(g.y), n));
    if (sure <= 0.01) return 0.0;
    // Less and less sure over the last pixels before the edge.
    return float4(fromScreen(world.Load(OFF_TINT + q.y * pitch + q.x * 4u)), sure * saturate((min(inner.x, inner.y) - 1.0) / (0.03 * size.y)));
}

// Without the picture: the diffuse texture as wide as the ray is there, as it lies in the
// record. What the game does with it further is not known here, and not guessed.
float3 textured(Hit h, uint4 head, float footprint)
{
    uint family = head.x & 7u, slot = viewOf(recordWord(h.record, 52));
    if (family == 2u) return GREY; // vehicles: the texture is a mask, not a colour
    if (slot == 0u || !isFlat(slot)) return family == 3u ? float3(0.07, 0.10, 0.045) : GREY;
    float2 a, b, c;
    if (!texcoords(viewOf(recordWord(h.record, 16)), corners(head.w, h.prim), a, b, c)) return GREY;
    float2 uv = a + (b - a) * h.bary.x + (c - a) * h.bary.y, size;
    if (family == 3u) { float4 place = asfloat(recordWord4(h.record, 68)); uv = uv * place.xy + place.zw; }
    if (!all(isfinite(uv))) return GREY;
    Texture2D<float4> t = ResourceDescriptorHeap[NonUniformResourceIndex(slot)];
    float mips;
    t.GetDimensions(0, size.x, size.y, mips);
    if (size.x < 1.0) return GREY;
    float2 e = (b - a) * size, f = (c - a) * size;
    float texels = sqrt(abs(e.x * f.y - e.y * f.x) / max(h.worldArea, 1e-6)) * footprint;
    float3 colour = t.SampleLevel(wrapLinear, uv, clamp(h.shaped ? log2(max(texels, 1.0)) : mips - 5.0, 0.0, max(mips - 1.0, 0.0))).rgb;
    if (!all(isfinite(colour))) return GREY;
    // Some are masks or near black or white: how bright it is stays within what walls and
    // clothes are, and people keep only a little of the colour.
    float l = lum(colour), bright = clamp(l, 0.05, 0.7);
    colour = l > 1e-4 ? colour * (bright / l) : bright;
    return family == 1u ? lerp(min(bright, 0.4), colour, 0.25) : colour;
}

float3 baseColour(Hit h, float footprint)
{
    uint4 head = recordWord4(h.record, 0);
    uint family = head.x & 7u;
    gCut = cutOut(head.x, h.record) || family == 3u;
    gCoat = family == 2u;
    float4 seen = drawn(h.position, h.normal);
    float3 colour = seen.rgb;
    [branch] if (seen.a < 0.99) colour = lerp(textured(h, head, footprint), seen.rgb, seen.a);
    return clamp(colour, 0.02, 0.9);
}
