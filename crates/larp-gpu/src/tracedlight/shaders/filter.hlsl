// One edge-aware pass over what few rays a pixel left noisy, so no vendor's denoiser is needed.
// Written for ORION. It reads the frame block and the surface helpers of pt_common.hlsli
// (larp-more-better v0.9.1, GPL-3.0-or-later).
#include "pt_common.hlsli"

cbuffer Kind : register(b1) {
    uint kind;
    uint radius;
};

static const uint COPY_STOCK = 0u;
static const uint SHARE_OF_STOCK = 1u;

Texture2D<float4>   in_stock  : register(t2);
Texture2D<float4>   in_traced : register(t3);
RWTexture2D<float4> filtered  : register(u0);

#define FILTER_ROOT \
    "CBV(b0), RootConstants(num32BitConstants=2, b1), " \
    "DescriptorTable(SRV(t0, " VIEW_FLAGS ")), " \
    "DescriptorTable(SRV(t1, " VIEW_FLAGS ")), " \
    "DescriptorTable(SRV(t2, " VIEW_FLAGS ")), " \
    "DescriptorTable(SRV(t3, " VIEW_FLAGS ")), " \
    "DescriptorTable(UAV(u0, " VIEW_FLAGS "))"

// What is averaged: the part of the title's light a pass kept, or the part of the sun a pixel
// sees (the title's mask holds its square root). Never the light itself, so its detail stays.
float Traced(int2 px) {
    float4 traced = in_traced.Load(int3(px, 0));
    if (kind != SHARE_OF_STOCK) return traced.x * traced.x;
    float3 stock = in_stock.Load(int3(px, 0)).rgb;
    float light = stock.r + stock.g + stock.b;
    float share = (traced.r + traced.g + traced.b) / light;
    return light > 0.0 && isfinite(share) ? saturate(share) : -1.0;
}

[RootSignature(FILTER_ROOT)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 px = int2(id.xy);
    if (any(id.xy >= size)) return;
    float4 stock = in_stock.Load(int3(px, 0));
    if (kind == COPY_STOCK) {
        filtered[px] = stock;
        return;
    }
    float4 traced = in_traced.Load(int3(px, 0));
    filtered[px] = traced;
    float depth = DepthAt(px);
    if (IsSky(depth) || LeftOfDivider(id.xy)) return;
    float z = LinearZ(depth);
    if (!isfinite(z) || !(z > 0.0)) return;
    float3 P = Position(px, z);
    float3 N = DecodeTitleNormal(in_normal.Load(int3(px, 0)).yzw);
    float plane_limit = max(0.01, 0.004 * z);
    int reach = int(min(radius, 3u));
    float sum = 0.0;
    float weights = 0.0;
    for (int dy = -reach; dy <= reach; ++dy) {
        for (int dx = -reach; dx <= reach; ++dx) {
            int2 at = px + int2(dx, dy);
            if (any(at < 0) || any(at >= int2(size)) || LeftOfDivider(uint2(at))) continue;
            float there = DepthAt(at);
            if (IsSky(there)) continue;
            float3 beside = Position(at, LinearZ(there)) - P;
            if (!(abs(dot(beside, N)) <= plane_limit)) continue;
            float3 facing = DecodeTitleNormal(in_normal.Load(int3(at, 0)).yzw);
            float value = Traced(at);
            if (value < 0.0) continue;
            float2 tent = 1.0 - abs(float2(dx, dy)) / float(reach + 1);
            float weight = tent.x * tent.y * saturate((dot(N, facing) - 0.8) * 5.0);
            sum += value * weight;
            weights += weight;
        }
    }
    if (!(weights > 0.0)) return;
    float value = saturate(sum / weights);
    // Light nothing was taken from stays as the title made it, to the last bit.
    if (kind == SHARE_OF_STOCK && value > 0.9999) value = 1.0;
    filtered[px] = kind == SHARE_OF_STOCK ? float4(stock.rgb * value, stock.a) : sqrt(value).xxxx;
}
