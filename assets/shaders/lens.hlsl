// The island's Liquid Glass (ARCHITECTURE 8.1): the desktop behind the island, seen through a
// slab of glass whose edge curves down like a lens. Compiled by scripts/shaders.ps1 into the
// .cso files beside this one, which the exe embeds; nothing is compiled at run time.
//
// All positions are window pixels (the island's window is the render target).

cbuffer Lens : register(b0)
{
    float4 body;     // x, y, width, height
    float4 corner;   // top radius, bottom radius, ear radius (notch) or -1 (floating), corner power
    float4 optics;   // DPI scale, bezel width, lens strength (px), colour split
    float4 tint;     // rgb, alpha over a dark backdrop
    float4 tone;     // alpha over a white backdrop, saturation, gain, body softness 0..1
    float4 light;    // direction x, y, rim strength, sheen
    float4 pointer;  // x, y, strength, -
    float4 frame;    // scene texture size (px), offset of window (0, 0) inside it
    float4 step_;    // blur step in uv (x, y), -, -
};

Texture2D scene : register(t0);
Texture2D soft : register(t1);
SamplerState smp : register(s0);

struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

// One triangle over the viewport.
V vs(uint id : SV_VertexID)
{
    V o;
    o.uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}

// One axis of a 13-tap Gaussian in 7 bilinear reads. The first pass also halves the size.
float4 blur(V i) : SV_Target
{
    static const float w[4] = { 0.1964825501511404, 0.2969069646728344, 0.09447039785044732, 0.010381362401148057 };
    static const float o[4] = { 0.0, 1.411764705882353, 3.2941176470588234, 5.176470588235294 };
    float3 c = scene.Sample(smp, i.uv).rgb * w[0];
    [unroll] for (int k = 1; k < 4; k++)
    {
        c += scene.Sample(smp, i.uv + step_.xy * o[k]).rgb * w[k];
        c += scene.Sample(smp, i.uv - step_.xy * o[k]).rgb * w[k];
    }
    return float4(c, 1);
}

// Keeps only the pixels where two captures differ; an occlusion query counts them.
float diff(V i) : SV_Target
{
    int3 p = int3(i.pos.xy, 0);
    if (all(scene.Load(p).rgb == soft.Load(p).rgb)) discard;
    return 1;
}

float plen(float2 q, float n)
{
    q = max(q, 0.0);
    float m = max(q.x, q.y);
    if (m <= 0.0) return 0.0;
    q /= m;
    return m * pow(pow(q.x, n) + pow(q.y, n), 1.0 / n);
}

// Distance to the outline, negative inside. Notch: no top edge (the glass goes on past the
// screen) and the sides flare out into the ears.
float sdf(float2 p)
{
    float2 a = body.xy, b = body.xy + body.zw;
    float l = a.x - p.x, r = p.x - b.x, u = a.y - p.y, d = p.y - b.y;
    float ear = corner.z;
    if (ear >= 0.0)
    {
        if (ear > 0.5 && p.y < a.y + ear)
        {
            l = ear - length(p - float2(a.x - ear, a.y + ear));
            r = ear - length(p - float2(b.x + ear, a.y + ear));
        }
        float side = max(l, r);
        float rb = corner.y;
        float2 q = float2(side + rb, d + rb);
        return min(max(q.x, q.y), 0.0) + plen(q, corner.w) - rb;
    }
    float side = max(l, r);
    bool low = p.y > (a.y + b.y) * 0.5;
    float rad = low ? corner.y : corner.x;
    float2 q = float2(side + rad, (low ? d : u) + rad);
    return min(max(q.x, q.y), 0.0) + plen(q, corner.w) - rad;
}

float2 uv_of(float2 p) { return (p + frame.zw) / frame.xy; }
float lum(float3 c) { return dot(c, float3(0.2126, 0.7152, 0.0722)); }

float4 glass(V i) : SV_Target
{
    float2 p = i.pos.xy;
    float s = optics.x;
    float d = sdf(p);

    // The bezel: t = 0 at the edge, 1 where the glass is flat. Its profile is a convex
    // squircle, so the surface is steepest at the very edge.
    float bezel = optics.y;
    float depth = max(-d, 0.0);
    // Outside the outline only a moving body can show a pixel for a frame: plain glass there.
    float t = saturate(abs(d) / bezel);
    float m = 1.0 - t;
    float m4 = m * m * m * m;
    float2 pg = uv_of(p);
    float2 n = 0;
    float3 c;
    [branch] if (t < 1.0)
    {
        // Outward normal, over a step wide enough to stay smooth where two edges meet.
        float e = 1.0;
        n = float2(sdf(p + float2(e, 0)) - sdf(p - float2(e, 0)),
                   sdf(p + float2(0, e)) - sdf(p - float2(0, e)));
        n /= max(length(n), 1e-4);
        float h = pow(max(1.0 - m4, 1e-4), 0.25);
        float slope = m * m * m / max(h * h * h, 1e-3);
        // Snell, air to glass (n = 1.5), for light that comes straight down.
        float a1 = atan(slope);
        float a2 = asin(sin(a1) / 1.5);
        float bend = tan(a1 - a2) * (0.35 + 0.65 * h) * optics.z;

        // The three channels bend a little differently.
        float split = optics.w;
        float2 pr = uv_of(p - n * bend * (1.0 - split));
        pg = uv_of(p - n * bend);
        float2 pb = uv_of(p - n * bend * (1.0 + split));
        float3 sharp = float3(scene.SampleLevel(smp, pr, 0).r, scene.SampleLevel(smp, pg, 0).g, scene.SampleLevel(smp, pb, 0).b);
        float3 haze = float3(soft.SampleLevel(smp, pr, 0).r, soft.SampleLevel(smp, pg, 0).g, soft.SampleLevel(smp, pb, 0).b);
        // Flat glass is slightly frosted, so text stays readable; the lens at the edge is clear.
        c = lerp(sharp, haze, tone.w * smoothstep(0.0, 0.9, t));
    }
    else
    {
        // Flat glass bends nothing: most of a big window, so it takes the short way.
        c = soft.SampleLevel(smp, pg, 0).rgb;
        [branch] if (tone.w < 1.0) c = lerp(scene.SampleLevel(smp, pg, 0).rgb, c, tone.w);
    }

    c = lerp(lum(c).xxx, c, tone.y) * tone.z;

    // The tint thickens where the desktop is bright: a dark wallpaper stays see-through and a
    // white page still carries white text. Read well away from the pixel, so it is even.
    float2 far = 14.0 * s / frame.xy;
    float l = lum(soft.Sample(smp, pg).rgb) * 2.0
        + lum(soft.Sample(smp, pg + float2(far.x, 0)).rgb) + lum(soft.Sample(smp, pg - float2(far.x, 0)).rgb)
        + lum(soft.Sample(smp, pg + float2(0, far.y)).rgb) + lum(soft.Sample(smp, pg - float2(0, far.y)).rgb);
    l /= 6.0;
    float alpha = lerp(tint.a, tone.x, smoothstep(0.12, 0.85, l));
    // The rim lets more through than the flat glass.
    alpha *= lerp(0.55, 1.0, smoothstep(0.0, 0.55, t));
    c = lerp(c, tint.rgb, alpha);

    // Light: a soft sheen from above, a shade on the far side of the bezel, and a thin rim that
    // is brightest where the edge faces the light and again on the opposite side.
    float2 dir = light.xy;
    float facing = dot(n, dir);
    float up = saturate(1.0 - (p.y - body.y) / max(body.w, 1.0));
    c += light.w * up * up;
    c *= 1.0 - 0.16 * m * m * saturate(-facing);
    float lobe = pow(saturate(facing), 2.5) + 0.42 * pow(saturate(-facing), 3.0);
    float line_ = 1.0 - smoothstep(0.35 * s, 1.5 * s, depth);
    float glow = exp(-depth / (3.5 * s));
    float in_ = 1.0 - smoothstep(0.75, 2.0, d);
    line_ *= in_;
    glow *= in_;
    c += light.z * (line_ * (0.20 + 0.80 * lobe) + 0.20 * glow * lobe);

    // The pointer lights the glass around it.
    float2 q = (p - pointer.xy) / (64.0 * s);
    float near = exp(-dot(q, q) * 1.6) * pointer.z;
    c += near * (0.07 + 0.30 * line_);

    return float4(saturate(c), 1);
}
