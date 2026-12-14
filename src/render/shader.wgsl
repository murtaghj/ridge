// Ridge's two instanced draws: solid rects, then glyphs.
//
// Colours arrive sRGB-encoded and are blended in sRGB space on a non-sRGB
// surface, which keeps light-on-dark text from looking thin (as it does
// when coverage is blended in linear space). Output is premultiplied alpha.

struct Globals {
    viewport: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var mask_tex: texture_2d<f32>;
@group(0) @binding(2) var colour_tex: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

// Triangle strip over a unit quad: (0,0) (1,0) (0,1) (1,1).
fn corner(vi: u32) -> vec2<f32> {
    return vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
}

fn to_clip(p: vec2<f32>) -> vec4<f32> {
    let n = p / globals.viewport * 2.0 - 1.0;
    return vec4<f32>(n.x, -n.y, 0.0, 1.0);
}

struct RectOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) colour: vec4<f32>,
    // Position inside the rect, physical px from its top-left.
    @location(1) local: vec2<f32>,
    @location(2) size: vec2<f32>,
    @location(3) @interpolate(flat) shape: u32,
    @location(4) radius: f32,
};

@vertex
fn rect_vs(
    @builtin(vertex_index) vi: u32,
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) colour: vec4<f32>,
    @location(3) shape: u32,
    @location(4) radius: f32,
) -> RectOut {
    var out: RectOut;
    let c = corner(vi);
    out.clip = to_clip(pos + c * size);
    out.colour = vec4<f32>(colour.rgb * colour.a, colour.a);
    out.local = c * size;
    out.size = size;
    out.shape = shape;
    out.radius = radius;
    return out;
}

// Signed distance to a box of half-size `half` with corner radius `r`.
fn rounded_box(p: vec2<f32>, half: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - half + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// Shapes match RectShape in cells.rs. Coverage has a 1 px soft edge.
@fragment
fn rect_fs(in: RectOut) -> @location(0) vec4<f32> {
    var coverage = 1.0;
    let half = in.size * 0.5;
    let p = in.local - half;
    switch in.shape {
        case 1u, 6u: { // RoundedTop and TabGlow
            let r = select(0.0, in.radius, p.y < 0.0);
            coverage = clamp(0.5 - rounded_box(p, half, r), 0.0, 1.0);
            if in.shape == 6u {
                // A soft highlight along the top, fading into the tab's base.
                let uv = in.local / in.size;
                let top = 1.0 - smoothstep(0.0, 1.0, uv.y);
                let rim = 1.0 - smoothstep(0.0, 0.06, uv.y);
                coverage *= (0.45 * top + 0.55 * rim) * (1.0 - 0.55 * uv.x * uv.x);
            }
        }
        case 2u: { // RoundedAll
            coverage = clamp(0.5 - rounded_box(p, half, in.radius), 0.0, 1.0);
        }
        case 3u: { // FlareLeft: empty inside a circle at the top-left corner
            coverage = clamp(length(in.local) - in.radius + 0.5, 0.0, 1.0);
        }
        case 4u: { // FlareRight: circle at the top-right corner
            coverage = clamp(length(in.local - vec2<f32>(in.size.x, 0.0)) - in.radius + 0.5, 0.0, 1.0);
        }
        case 5u: { // Circle
            coverage = clamp(0.5 - (length(p) - min(half.x, half.y)), 0.0, 1.0);
        }
        default: {}
    }
    return in.colour * coverage;
}

struct GlyphOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) colour: vec4<f32>,
    @location(2) @interpolate(flat) kind: u32,
};

@vertex
fn glyph_vs(
    @builtin(vertex_index) vi: u32,
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) uv_pos: vec2<f32>,
    @location(3) uv_size: vec2<f32>,
    @location(4) colour: vec4<f32>,
    @location(5) kind: u32,
) -> GlyphOut {
    let c = corner(vi);
    var out: GlyphOut;
    out.clip = to_clip(pos + c * size);
    out.uv = uv_pos + c * uv_size;
    out.colour = colour;
    out.kind = kind;
    return out;
}

@fragment
fn glyph_fs(in: GlyphOut) -> @location(0) vec4<f32> {
    // Sample both before branching: textureSample needs uniform control flow.
    let mask = textureSample(mask_tex, samp, in.uv).r * in.colour.a;
    let c = textureSample(colour_tex, samp, in.uv);
    let tinted = vec4<f32>(in.colour.rgb * mask, mask);
    let coloured = vec4<f32>(c.rgb * c.a, c.a);
    return select(coloured, tinted, in.kind == 0u);
}
