// Turns the captured picture into the planes of an NV12 frame: the limited
// range of BT.709, computed on the gamma-encoded values.

Texture2D source : register(t0);
SamplerState bilinear : register(s0);

cbuffer Content : register(b0) {
    // The content's size as a share of the texture's.
    float2 span;
    // The middle of its last pixel.
    float2 last;
};

struct Pixel {
    float4 position : SV_Position;
    float2 place : TEXCOORD;
};

// One triangle that covers the viewport, with no vertex buffer.
Pixel corner(uint id : SV_VertexID) {
    Pixel pixel;
    pixel.place = float2((id << 1) & 2, id & 2);
    pixel.position = float4(pixel.place * float2(2, -2) + float2(-1, 1), 0, 1);
    return pixel;
}

static const float3 WEIGHTS = float3(0.2126, 0.7152, 0.0722);

float3 colour(float2 place) {
    return source.Sample(bilinear, min(place * span, last)).rgb;
}

float4 luma(Pixel pixel) : SV_Target {
    float y = dot(colour(pixel.place), WEIGHTS);
    return (16 + 219 * y) / 255;
}

// Drawn at half size. For a picture that is not scaled, linear sampling then
// averages each block of four.
float4 chroma(Pixel pixel) : SV_Target {
    float3 rgb = colour(pixel.place);
    float y = dot(rgb, WEIGHTS);
    float2 difference = float2(rgb.b - y, rgb.r - y) / float2(1.8556, 1.5748);
    return float4((128 + 224 * difference) / 255, 0, 1);
}
