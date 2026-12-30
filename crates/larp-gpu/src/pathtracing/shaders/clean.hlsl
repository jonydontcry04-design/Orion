// ORION. The denoiser of the path traced light, for any maker's card: what a few paths a
// pixel find, gathered over frames and over the surface around before the title takes it.
//  - cleanKeep: this frame's light, bounded by what is around it, with that of the
//    frames before where the same surface was then: by the title's motion vectors, and for
//    mirrors by where what they show was; how much it still strays;
//  - cleanSpread: an edge-aware a-trous filter, a few times over with wider steps,
//    as wide as the light still strays;
//  - sunTurn, sunKeep: the same for the sun's one ray a pixel, before the title's light.
// The light has no surface colour in it yet (the title multiplies by that later), nor the
// mirrored light the mirror's share: neither can be blurred here.
// After published work: Schied and others 2017 (variance-guided filtering), Dammertz and
// others 2010 (a-trous), Karis 2014 (bounding what is kept by what is around). The code is ours.
#include "path.hlsl"
#define WHICH bounces // of the filter's passes, this one
#define PASSES samples
#define LONGEST 31.0
#define KEEP_LIGHT 24.0
#define KEEP_THRU 12.0

uint packFace(float z, float3 n)
{
    uint v = packNormal(n);
    return f32tof16(min(z, 65000.0)) << 16 | ((v & 65535u) * 255u + 32767u) / 65535u << 8 | ((v >> 16) * 255u + 32767u) / 65535u;
}
float3 unpackFace(uint v, out float z)
{
    z = f16tof32(v >> 16);
    float2 e = float2((v >> 8) & 255u, v & 255u) / 127.5 - 1.0;
    float3 n = float3(e, 1.0 - abs(e.x) - abs(e.y));
    float t = saturate(-n.z);
    n.xy += float2(n.x >= 0.0 ? -t : t, n.y >= 0.0 ? -t : t);
    return normalize(n);
}
float3 rayOf(Camera c, float2 pixel)
{
    float2 uv = (pixel + 0.5) / float2(gFull);
    return c.x * (uv.x * 2.0 - 1.0) + c.y * (1.0 - 2.0 * uv.y) + c.z;
}
bool finite(float3 v) { return all(isfinite(v)) && all(v >= 0.0); }
// The light of a pixel as the title is to have it: people's was evened ("skin") and lies elsewhere.
float3 lightOf(uint index)
{
    float4 v = unpackHalf4(world.Load2(OFF_LIGHT + index * 8u));
    uint beside = v.w > 0.5 ? world.Load(OFF_THRU + index * 4u) : 0xffffffffu;
    float3 c = beside != 0xffffffffu ? unpack9(beside) : v.rgb;
    return finite(c) ? c : 0.0;
}
uint thruOf(uint index) { return unpackHalf4(world.Load2(OFF_LIGHT + index * 8u)).w > 0.5 ? 0xffffffffu : world.Load(OFF_THRU + index * 4u); }
// How rough what this pixel mirrors is: the varnish hides what lies under it.
float roughOf(uint4 g) { return (g.w >> 31) ? min(float(g.z & 255u) / 255.0, float((g.w >> 24) & 127u) / 127.0) : float(g.z & 255u) / 255.0; }

struct Past { float3 light, glow, thru; float2 square; float many, mirrored, sure, clear, away; };
// What the last frame had at a place: of the pixels around it only those of the same surface.
// "p" is where the surface was from the last camera, "n" its way; "loose": it moves by itself.
bool past(float2 at, float3 p, float3 n, Camera old, uint side, bool loose, out Past o)
{
    o = (Past)0;
    int2 base = int2(floor(at));
    float2 f = at - float2(base);
    float total = 0.0, through = 0.0, z = length(p);
    [unroll] for (uint i = 0u; i < 4u; i++)
    {
        int2 q = base + int2(i & 1u, i >> 1);
        float w = ((i & 1u) ? f.x : 1.0 - f.x) * ((i >> 1) ? f.y : 1.0 - f.y);
        if (any(q < 0) || any(q >= int2(gFull)) || w < 0.001) continue;
        uint j = uint(q.y) * gFull.x + uint(q.x);
        float far;
        float3 facing_ = unpackFace(world.Load(pastFace(j, side)), far);
        if (!(far > 0.0) || dot(facing_, n) < 0.6) continue;
        float3 gap = rayOf(old, float2(q)) * far - p;
        if (abs(dot(gap, n)) > (loose ? 0.05 + 0.03 * z : 0.015 + 0.006 * z) || dot(gap, gap) > 0.04 * z * z + 0.04) continue;
        float4 light = unpackHalf4(world.Load2(pastLight(j, side))), glow = unpackHalf4(world.Load2(pastGlow(j, side)));
        uint square = world.Load(pastSquare(j, side)), counts_ = uint(light.w + 0.5), thru = world.Load(pastThru(j, side));
        if (!all(isfinite(light)) || !all(isfinite(glow))) continue;
        o.light += light.rgb * w; o.glow += glow.rgb * w; o.away += glow.w * w;
        o.square += float2(f16tof32(square), f16tof32(square >> 16)) * w;
        o.many += float(counts_ & 31u) * w; o.mirrored += float(counts_ >> 5) * w;
        if (thru != 0xffffffffu) { o.thru += unpack9(thru) * w; through += w; }
        total += w;
    }
    if (total < 0.02) return false;
    float k = 1.0 / total;
    o.light *= k; o.glow *= k; o.square *= k; o.many *= k; o.mirrored *= k; o.away *= k;
    o.clear = through / total;
    if (through > 0.0) o.thru /= through;
    o.sure = total;
    return true;
}
// How far what is kept may lie from the mean of what is around now, and still be the same
// light: as far as the means of so many pixels and of so many frames stray by themselves.
float roomOf(float kept, float square, float stray, float mean, float parts, float frames)
{
    float over = max(stray, sqrt(max(square - kept * kept, 0.0)));
    return 3.0 * over * sqrt(1.0 / parts + 1.0 / max(frames, 1.0)) + 0.04 * max(mean, kept) + 0.25 * stray;
}
float2 place2(float3 p) { return (float2(dot(p, gX), -dot(p, gY)) / max(dot(p, gZ), 1e-4) * 0.5 + 0.5) * float2(gFull) - 0.5; }

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void cleanKeep(uint3 id : SV_DispatchThreadID)
{
    header();
    if (any(id.xy >= gFull) || gFull.x * gFull.y > PIXELS) return;
    uint index = id.y * gFull.x + id.x, side = gTick & 1u;
    uint4 g = world.Load4(OFF_FG + index * 16u);
    float z = asfloat(g.x);
    if (!(z > 0.0))
    {
        world.Store(pastFace(index, side), 0u);
        world.Store4(cleanAt(index, 0u), 0u);
        world.Store(thruAt(index, 0u), 0xffffffffu);
        return;
    }
    uint moved = world.Load(OFF_CLEAN) == gTick ? world.Load(OFF_MOVED + index * 4u) : 0xffffffffu;
    float3 n = unpackNormal(g.y), p = viewRay(id.xy) * z;
    float rough = roughOf(g);
    float3 light = lightOf(index);
    float4 seen = unpackHalf4(world.Load2(OFF_GLOW + index * 8u));
    float3 glow = finite(seen.rgb) ? seen.rgb : 0.0;
    uint thru = thruOf(index);
    // What is around on the same surface: a lone bright pixel is no brighter than the
    // brightest there, and what is kept has to be among what is found now.
    // (one that sent no way for its mirror has no say in that: "spared" in stages.hlsl)
    bool mirrors = !(seen.w < 0.0);
    float2 has = float2(1.0, mirrors ? 1.0 : 0.0), own = float2(lum(light), lum(glow)) * has, most = 0.0, sum = own, sum2 = own * own, near = own, near2 = own * own, parts = has, close = has;
    float4 beside = 0.0;
    [loop] for (int y = -2; y <= 2; y++) [loop] for (int x = -2; x <= 2; x++)
    {
        int2 q = int2(id.xy) + int2(x, y);
        if ((x == 0 && y == 0) || any(q < 0) || any(q >= int2(gFull))) continue;
        uint j = uint(q.y) * gFull.x + uint(q.x);
        uint2 f = world.Load2(OFF_FG + j * 16u);
        float far = asfloat(f.x);
        if (!(far > 0.0) || dot(unpackNormal(f.y), n) < 0.8 || abs(dot(viewRay(uint2(q)) * far - p, n)) > 0.02 + 0.006 * z) continue;
        float4 m = unpackHalf4(world.Load2(OFF_GLOW + j * 8u));
        has.y = m.w < 0.0 ? 0.0 : 1.0;
        float2 l = float2(lum(lightOf(j)), finite(m.rgb) ? lum(m.rgb) : 0.0) * has;
        most = max(most, l);
        sum += l; sum2 += l * l; parts += has;
        if (abs(x) < 2 && abs(y) < 2)
        {
            near += l; near2 += l * l; close += has;
            if (!mirrors && has.y > 0.0 && finite(m.rgb)) beside += m;
        }
    }
    if (!mirrors) { seen.w = 0.0; if (close.y > 0.0) { glow = beside.rgb / close.y; seen.w = beside.w / close.y; own.y = lum(glow); } }
    parts = max(parts, 1.0); close = max(close, 1.0);
    float2 mean = sum / parts, stray = sqrt(max(sum2 / parts - mean * mean, 0.0));
    // How bright a pixel may be by what is around; by what it was before too, below: where
    // light comes seldom but strong, to cut all of it off would make the picture darker.
    float2 bound = select(parts > 4.0, max(most, 4.0 * mean), 1e20);
    if (rough <= 0.08) bound.y = 1e20;
    float many = 0.0, mirrored = 0.0;
    float2 square = pow(min(own, bound), 2.0);
    float3 through = thru != 0xffffffffu ? unpack9(thru) : 0.0;
    float away = seen.w;
    Camera now = gCam, old = camera(side ^ 1u);
    bool usable = moved != 0xffffffffu && world.Load(OFF_CLEAN + 4u) + 1u == gTick && old.exposure > 0.0 && !anotherDay();
    if (usable)
    {
        float2 was = float2(moved & 65535u, moved >> 16) / 8.0 - 512.0;
        float3 went = now.position - old.position, from = p + went;
        axes(old);
        float2 still = place2(from), by = was - still;
        bool loose = dot(by, by) > 1.0;
        float power = now.exposure / old.exposure;
        // Its own depth from the last camera, if it moved: by the way the pixel then looked.
        float3 then = loose ? rayOf(old, was) * max(dot(from, gZ), 0.05) : from;
        Past o;
        if (past(was, then, n, old, side ^ 1u, loose, o))
        {
            // How long light may be remembered (settings: lamps that blink, a sun that jumps).
            float longest = clamp(asfloat(world.Load(996)), 4.0, KEEP_LIGHT);
            many = min(o.many, longest - 1.0);
            float3 kept = o.light * power;
            float l = lum(kept), room = roomOf(l, o.square.x * power * power, stray.x, mean.x, parts.x, many), to = clamp(l, mean.x - room, mean.x + room);
            // Light that changed: less of what was before counts.
            if (l > 0.0 && to != l) { many *= saturate(1.0 - 0.5 * abs(l - to) / max(max(l, to), 1e-20)); kept *= to / l; }
            float part = 1.0 / (many + 1.0);
            bound.x = max(bound.x, 10.0 * lum(kept));
            light *= min(1.0, bound.x / max(own.x, 1e-20));
            light = lerp(kept, light, part);
            square.x = lerp(o.square.x * power * power, pow(min(own.x, bound.x), 2.0), max(part, 0.05));
            bound.x = 1e20;
            if (thru != 0xffffffffu && o.clear > 0.5) through = lerp(o.thru * power, through, max(part, 1.0 / KEEP_THRU));
        }
        // A smooth mirror shows what lies behind it as far as it is before it.
        Past r;
        float sharp = 1.0 - smoothstep(0.15, 0.5, rough);
        float2 at = place2(from + normalize(p) * (min(seen.w, 1000.0) * sharp)) + by;
        if (past(at, sharp > 0.0 ? rayOf(old, at) * dot(from, n) / min(dot(rayOf(old, at), n), -1e-3) : then, n, old, side ^ 1u, loose || sharp > 0.0, r))
        {
            float longest = lerp(6.0, KEEP_LIGHT, smoothstep(0.05, 0.4, rough));
            // Another thing in the mirror than was there.
            if (rough < 0.4 && max(r.away, seen.w) > 2.0 * min(r.away, seen.w) + 0.5) r.mirrored = min(r.mirrored, 3.0);
            mirrored = min(r.mirrored, longest - 1.0);
            float3 kept = r.glow * power;
            float2 mean_ = near / close;
            float tight = rough < 0.25 ? sqrt(max(near2.y / close.y - mean_.y * mean_.y, 0.0)) : stray.y, middle = rough < 0.25 ? mean_.y : mean.y;
            float l = lum(kept), room = roomOf(l, r.square.y * power * power, tight, middle, rough < 0.25 ? close.y : parts.y, mirrored), to = clamp(l, middle - room, middle + room);
            if (l > 0.0 && to != l) { mirrored *= saturate(1.0 - 0.5 * abs(l - to) / max(max(l, to), 1e-20)); kept *= to / l; }
            float part = 1.0 / (mirrored + 1.0);
            bound.y = max(bound.y, 10.0 * lum(kept));
            glow *= min(1.0, bound.y / max(own.y, 1e-20));
            glow = lerp(kept, glow, part);
            away = lerp(r.away, away, max(part, 0.2));
            square.y = lerp(r.square.y * power * power, pow(min(own.y, bound.y), 2.0), max(part, 0.05));
            bound.y = 1e20;
        }
    }
    // (nothing kept: only by what is around)
    light *= min(1.0, bound.x / max(lum(light), 1e-20));
    glow *= min(1.0, bound.y / max(lum(glow), 1e-20));
    many = min(many + 1.0, LONGEST); mirrored = min(mirrored + 1.0, LONGEST);
    // How much the mean still strays: by what the frames had, by the pixels around until
    // there are enough of them. (Neighbours share their ways: not all of them count.)
    float2 value = float2(lum(light), lum(glow)), over = sqrt(max(square - value * value, 0.0));
    over = lerp(stray, over, saturate((float2(many, mirrored) - 2.0) / 6.0));
    over /= sqrt(1.0 + 0.5 * (float2(many, mirrored) - 1.0));
    // Of few frames most pixels are too dark and few far too bright: told apart by that, the
    // dark ones would only take from each other.
    over *= 1.0 + 3.0 * saturate((8.0 - float2(many, mirrored)) / 6.0);
    world.Store2(pastLight(index, side), packHalf4(light, floor(many + 0.5) + 32.0 * floor(mirrored + 0.5)));
    world.Store2(pastGlow(index, side), packHalf4(glow, away));
    world.Store(pastSquare(index, side), f32tof16(min(square.x, 65000.0)) | f32tof16(min(square.y, 65000.0)) << 16);
    world.Store(pastFace(index, side), packFace(z, n));
    uint clear_ = thru != 0xffffffffu ? pack9(through) : 0xffffffffu;
    world.Store(pastThru(index, side), clear_);
    world.Store4(cleanAt(index, 0u), uint4(packHalf4(light, over.x), packHalf4(glow, over.y)));
    // (The first half of what comes through is written over where the pixel was: read above.)
    world.Store(thruAt(index, 0u), clear_);
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void cleanSpread(uint3 id : SV_DispatchThreadID)
{
    header();
    uint from = WHICH & 1u, to = from ^ 1u;
    if (all(id.xy == 0u) && WHICH + 1u >= PASSES) world.Store2(OFF_CLEAN + 4u, uint2(gTick, to));
    if (any(id.xy >= gFull) || gFull.x * gFull.y > PIXELS) return;
    uint index = id.y * gFull.x + id.x, side = gTick & 1u;
    uint4 v = world.Load4(cleanAt(index, from));
    uint thru = world.Load(thruAt(index, from));
    float z;
    float3 n = unpackFace(world.Load(pastFace(index, side)), z);
    if (!(z > 0.0)) { world.Store4(cleanAt(index, to), v); world.Store(thruAt(index, to), thru); return; }
    uint4 g = world.Load4(OFF_FG + index * 16u);
    float rough = roughOf(g);
    float4 light = unpackHalf4(v.xy), glow = unpackHalf4(v.zw);
    float away = unpackHalf4(world.Load2(pastGlow(index, side))).w;
    int step_ = int(1u << WHICH);
    float3 p = viewRay(id.xy) * z;
    // A mirror's picture is as soft as it is rough and as what it shows is far.
    float wide = 0.6 * rough * rough * away / (away + z) * float(gFull.y) * 0.25 + 40.0 * smoothstep(0.35, 0.7, rough);
    float mirror_ = saturate(wide / float(step_) - 0.5), leaf = thru != 0xffffffffu ? 1.0 : 0.0;
    if ((g.w >> 31) != 0u) leaf *= mirror_;
    // How much it strays by itself and beside it: a dark pixel that has not found its light yet
    // takes that of the others, or the picture as a whole would grow darker.
    float2 wide_ = 0.0; float all_ = 0.0;
    [loop] for (int y = -1; y <= 1; y++) [loop] for (int x = -1; x <= 1; x++)
    {
        int2 q = int2(id.xy) + int2(x, y);
        if (any(q < 0) || any(q >= int2(gFull))) continue;
        uint4 u = world.Load4(cleanAt(uint(q.y) * gFull.x + uint(q.x), from));
        float2 s = float2(f16tof32(u.y >> 16), f16tof32(u.w >> 16));
        float part = (x == 0 ? 2.0 : 1.0) * (y == 0 ? 2.0 : 1.0);
        wide_ += s * s * part; all_ += part;
    }
    wide_ = sqrt(wide_ / all_);
    float2 l = float2(lum(light.rgb), lum(glow.rgb)), k = 1.0 / (float2(4.0, 3.0) * max(wide_, float2(light.w, glow.w)) + 0.01 * l + 1e-6);
    float3 through = leaf > 0.0 ? unpack9(thru) : 0.0;
    float lt = lum(through), kt = 1.0 / (0.6 * lt + 1e-5), room = 1.0 / (0.01 + 0.0035 * z);
    float3 sum = light.rgb, sumGlow = glow.rgb, sumThru = through;
    float total = 1.0, totalGlow = 1.0, totalThru = 1.0, var = light.w * light.w, varGlow = glow.w * glow.w;
    [loop] for (uint i = 0u; i < 8u; i++)
    {
        static const int2 beside_[8] = { int2(-1, -1), int2(0, -1), int2(1, -1), int2(-1, 0), int2(1, 0), int2(-1, 1), int2(0, 1), int2(1, 1) };
        int2 q = int2(id.xy) + beside_[i] * step_;
        if (any(q < 0) || any(q >= int2(gFull))) continue;
        uint j = uint(q.y) * gFull.x + uint(q.x);
        float far;
        float3 facing_ = unpackFace(world.Load(pastFace(j, side)), far);
        if (!(far > 0.0)) continue;
        float gap = abs(dot(viewRay(uint2(q)) * far - p, n)) * room, same = saturate(dot(facing_, n));
        if (gap > 4.0 || same < 0.5) continue;
        float w = (beside_[i].x == 0 || beside_[i].y == 0 ? 0.5 : 0.25) * exp(-gap);
        same *= same; same *= same; same *= same; same *= same; // to the 16th
        uint4 u = world.Load4(cleanAt(j, from));
        float4 a = unpackHalf4(u.xy), b = unpackHalf4(u.zw);
        float wa = w * same * exp(-abs(lum(a.rgb) - l.x) * k.x);
        sum += a.rgb * wa; total += wa; var += a.w * a.w * wa * wa;
        [branch] if (mirror_ > 0.0)
        {
            float wb = w * same * same * same * mirror_ * exp(-abs(lum(b.rgb) - l.y) * k.y);
            sumGlow += b.rgb * wb; totalGlow += wb; varGlow += b.w * b.w * wb * wb;
        }
        [branch] if (leaf > 0.0)
        {
            uint t = world.Load(thruAt(j, from));
            if (t != 0xffffffffu)
            {
                float3 c = unpack9(t);
                float wc = w * same * leaf * exp(-abs(lum(c) - lt) * kt);
                sumThru += c * wc; totalThru += wc;
            }
        }
    }
    light = float4(sum / total, sqrt(var) / total);
    glow = float4(sumGlow / totalGlow, sqrt(varGlow) / totalGlow);
    world.Store4(cleanAt(index, to), uint4(packHalf4(light.rgb, light.w), packHalf4(glow.rgb, glow.w)));
    world.Store(thruAt(index, to), leaf > 0.0 ? pack9(sumThru / totalThru) : thru);
    // What is kept has been through the first, narrowest pass: it settles sooner.
    if (WHICH == 0u)
    {
        uint had = world.Load(pastLight(index, side) + 4u);
        uint2 h = packHalf4(light.rgb, 0.0);
        world.Store2(pastLight(index, side), uint2(h.x, (h.y & 0xffffu) | (had & 0xffff0000u)));
    }
}

// ------------------------------------------------------------------- the sun
#define SUN_KEEP 12.0
Camera shoneCamera(uint side)
{
    uint a = OFF_CLEAN + 64u + side * 64u;
    float4 v0 = asfloat(world.Load4(a)), v1 = asfloat(world.Load4(a + 16u)), v2 = asfloat(world.Load4(a + 32u)), v3 = asfloat(world.Load4(a + 48u));
    Camera c;
    c.x = v0.xyz; c.y = v1.xyz; c.z = v2.xyz; c.position = v3.xyz; c.exposure = v3.w;
    return c;
}
// This frame's sun camera in the place of the one before the last.
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void sunTurn()
{
    sunHeader();
    uint turn = world.Load(OFF_CLEAN + 16u) + 1u, size = gSize.x | gSize.y << 16, a = OFF_CLEAN + 64u + (turn & 1u) * 64u;
    if (turn == 0u) turn = 2u;
    // (exposure: whether what the other half has is of this size)
    float same = world.Load(OFF_CLEAN + 20u) == size && turn > 1u ? 1.0 : 0.0;
    world.Store4(a, uint4(asuint(gView8.z), asuint(gView24.y), asuint(gView40.x), 0u));
    world.Store4(a + 16u, uint4(asuint(gView8.w), asuint(gView24.z), asuint(gView40.y), 0u));
    world.Store4(a + 32u, uint4(asuint(gView24.x), asuint(gView24.w), asuint(gView40.z), 0u));
    world.Store4(a + 48u, uint4(world.Load3(912), asuint(same)));
    world.Store2(OFF_CLEAN + 16u, uint2(turn, size));
}
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void sunKeep(uint3 id : SV_DispatchThreadID)
{
    sunHeader();
    if (any(id.xy >= gSize) || gSize.x * gSize.y > PIXELS) return;
    uint index = id.y * gSize.x + id.x, side = world.Load(OFF_CLEAN + 16u) & 1u;
    float z = sunDepth(id.xy), sun = unpackSun(world.Load(OFF_SUN + index * 4u)).x;
    if (!(z > 0.0)) { world.Store(shoneAt(index, side), 0u); return; }
    float3 n = sunNormal(id.xy), p = sunRay(id.xy) * z;
    float sum = sun, parts = 1.0;
    [loop] for (int y = -2; y <= 2; y++) [loop] for (int x = -2; x <= 2; x++)
    {
        int2 q = int2(id.xy) + int2(x, y);
        if ((x == 0 && y == 0) || any(q < 0) || any(q >= int2(gSize))) continue;
        float far = sunDepth(uint2(q));
        if (!(far > 0.0) || abs(dot(sunRay(uint2(q)) * far - p, n)) > 0.01 + 0.004 * z) continue;
        sum += unpackSun(world.Load(OFF_SUN + (uint(q.y) * gSize.x + uint(q.x)) * 4u)).x; parts += 1.0;
    }
    float mean = sum / parts, stray = sqrt(mean * (1.0 - mean)), many = 0.0, value = sun;
    Camera now = shoneCamera(side), old = shoneCamera(side ^ 1u);
    gFull = gSize;
    if (now.exposure > 0.0)
    {
        axes(old);
        float3 from = p + now.position - old.position;
        float2 at = place2(from);
        float expected = dot(from, gZ), kept = 0.0, total = 0.0, lasts = 0.0;
        int2 base = int2(floor(at));
        float2 f = at - float2(base);
        [unroll] for (uint i = 0u; i < 4u; i++)
        {
            int2 q = base + int2(i & 1u, i >> 1);
            float w = ((i & 1u) ? f.x : 1.0 - f.x) * ((i >> 1) ? f.y : 1.0 - f.y);
            if (any(q < 0) || any(q >= int2(gSize)) || w < 0.001) continue;
            uint v = world.Load(shoneAt(uint(q.y) * gSize.x + uint(q.x), side ^ 1u));
            float far = f16tof32(v >> 16);
            if (!(far > 0.0) || abs(dot(rayOf(old, float2(q)) * far - from, n)) > 0.015 + 0.005 * z) continue;
            kept += float((v >> 8) & 255u) / 255.0 * w; lasts += float(v & 255u) / 8.0 * w; total += w;
        }
        if (total > 0.02 && expected > 0.0)
        {
            kept /= total; many = min(lasts / total, SUN_KEEP - 1.0);
            // All lit or all dark around: a shadow that moved on leaves nothing behind.
            float to = clamp(kept, mean - 0.75 * stray - 0.02, mean + 0.75 * stray + 0.02);
            if (abs(to - kept) > 0.1) many = min(many, 3.0);
            kept = to;
            value = lerp(kept, sun, 1.0 / (many + 1.0));
        }
    }
    if (many < 3.0) value = lerp(mean, value, many / 3.0);
    many = min(many + 1.0, SUN_KEEP);
    world.Store(shoneAt(index, side), f32tof16(z) << 16 | uint(round(saturate(value) * 255.0)) << 8 | uint(round(many * 8.0)));
}
