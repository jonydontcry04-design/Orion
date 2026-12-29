// ORION's own: the base colour of what a ray meets, for the light that bounces off it. No
// material program of the game is followed here. Three things are asked, the surest first:
//  1. the picture: where the place is on the screen and nothing stands before it, the game has
//     drawn its colour already ("drawn", from the copy in OFF_TINT);
//  2. what the cells of the light cache remember of places the picture has shown ("OFF_HUE");
//  3. the material's own diffuse texture, plain, or a grey ("textured").
// Each counts by how sure it is, so that nothing jumps where a place leaves the screen.
#define HUE_MOST 16.0     // a cell's colour is the mean of so many takes, the older ones fading
#define HUE_FADES 3600.0  // frames until a colour nobody saw again counts for half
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
// The four pixels around are asked each by itself: one on another surface has no say.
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
    float room = 0.012 + 0.004 * c, total = 0.0;
    float2 from = floor(at - 0.5), f = at - 0.5 - from;
    float3 sum = 0.0;
    [unroll] for (uint i = 0u; i < 4u; i++)
    {
        uint2 q = uint2(from) + uint2(i & 1u, i >> 1);
        if (any(q >= gFull) || q.x * 4u >= pitch) continue;
        uint2 g = world.Load2(OFF_FG + (q.y * gFull.x + q.x) * 16u);
        float z = asfloat(g.x);
        if (!(abs(z - c) < 0.1 * c + 0.1)) continue;
        float2 ndc = (float2(q) + 0.5) / size * 2.0 - 1.0;
        float3 there = (by.x * ndc.x - by.y * ndc.y + by.z) * z;
        float w = ((i & 1u) ? f.x : 1.0 - f.x) * ((i >> 1) ? f.y : 1.0 - f.y) * agrees(abs(dot(there - p, n)) / room, dot(unpackNormal(g.y), n));
        if (w <= 0.0) continue;
        sum += w * fromScreen(world.Load(OFF_TINT + q.y * pitch + q.x * 4u));
        total += w;
    }
    // Less and less sure over the last pixels before the edge.
    return total > 0.01 ? float4(sum / total, total * saturate((min(inner.x, inner.y) - 1.0) / (0.03 * size.y))) : 0.0;
}

// What a cell remembers: the square root of the colour, 8 bits each, how many takes it is the
// mean of (8); the tick of the last.
float4 remembered(uint cell)
{
    uint2 v = world.Load2(hueAt(cell));
    float many = float(v.x >> 24);
    if (many == 0.0) return 0.0;
    float3 c = float3(v.x & 255u, (v.x >> 8) & 255u, (v.x >> 16) & 255u) / 255.0;
    return float4(c * c, many / (many + 2.0) * exp2(-float(gTick - v.y) / HUE_FADES));
}
void remember(uint cell, float3 colour)
{
    uint v = world.Load(hueAt(cell)), chance = hash32(cell ^ hash32(gTick ^ gSeed));
    float many = min(float(v >> 24) + 1.0, HUE_MOST);
    float3 was = float3(v & 255u, (v >> 8) & 255u, (v >> 16) & 255u), is = sqrt(saturate(colour)) * 255.0;
    // Rounded up as often as it is near: small steps would else never be taken.
    uint3 to = uint3(clamp(lerp(was, is, 1.0 / many) + float3(chance & 1023u, (chance >> 10) & 1023u, (chance >> 20) & 1023u) / 1024.0, 0.0, 255.0));
    world.Store2(hueAt(cell), uint2(to.x | to.y << 8 | to.z << 16 | uint(many) << 24, gTick));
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

// "size" and "level": of the cell the place is in (cache.hlsli).
float3 baseColour(Hit h, float footprint, float size, uint level)
{
    uint4 head = recordWord4(h.record, 0);
    uint family = head.x & 7u;
    gCut = cutOut(head.x, h.record) || family == 3u;
    gCoat = family == 2u;
    float4 seen = drawn(h.position, h.normal), kept = 0.0;
#ifndef NO_HUE
    // People and vehicles go away and leave no colour behind. One look in four is remembered.
    bool rests = USE_CACHE && family != 1u && family != 2u, feeds = seen.a > 0.7 && (hash32(gSeed ^ gTick * 0x9e3779b9u) & 3u) == 0u;
    [branch] if (rests && (feeds || seen.a < 0.99))
    {
        uint cell = cellFind(cellKey(h.position + gCam.position, h.normal, size, level));
        if (cell != NO_CELL)
        {
            // A mirror shows more than a cell holds: there its texture says more.
            if (seen.a < 0.99) { kept = remembered(cell); kept.a *= smoothstep(0.1, 0.5, footprint / size); }
            if (feeds) remember(cell, seen.rgb);
        }
    }
#endif
    float3 colour = seen.rgb;
    [branch] if (seen.a < 0.99) colour = lerp(lerp(textured(h, head, footprint), kept.rgb, kept.a), seen.rgb, seen.a);
    return clamp(colour, 0.02, 0.9);
}
