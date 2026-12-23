// OpenStation scene shader: shaded meshes (flat normals from screen-space
// derivatives), mesh vertex points, and lines — parts' edges and the
// colored world-space lines — drawn as screen-space bands as wide as their
// pen says, with smooth edges and an optional outline (halo).
//
// The color target may be a non-sRGB surface that the OS presents as sRGB
// (egui's preference); globals.misc.w = 1.0 tells the fragment stage to
// gamma-encode its linear result itself.

struct Globals {
    view_proj: mat4x4<f32>,
    // xyz = eye position (mm), w unused.
    eye: vec4<f32>,
    // xyz = unit key-light direction (world, toward the light), w unused.
    light: vec4<f32>,
    // x = point radius in pixels, y/z = viewport size in pixels,
    // w = 1.0 when the shader must gamma-encode its output.
    misc: vec4<f32>,
    // The outline around lines: linear rgb, a = its strength.
    halo: vec4<f32>,
    // Per pen: x = half width (px), y = outline width (px), z = how strong
    // the part hidden behind solids is drawn (0 = not), w unused.
    pens: array<vec4<f32>, 16>,
};

struct Object {
    model: mat4x4<f32>,
    // Straight-alpha base color, linear.
    color: vec4<f32>,
    // Edges: x = half width (px), y = outline width (px), z, w unused.
    params: vec4<f32>,
    // Edges' color, linear, a = strength.
    edge: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var<uniform> object: Object;

fn encode(color: vec3<f32>) -> vec3<f32> {
    if globals.misc.w > 0.5 {
        // Cheap sRGB approximation; exact 2.4-segment curve is not worth it
        // for a viewport.
        return pow(clamp(color, vec3(0.0), vec3(1.0)), vec3(1.0 / 2.2));
    }
    return color;
}

// ---- Shaded mesh -----------------------------------------------------------

struct MeshOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
};

@vertex
fn vs_mesh(@location(0) pos: vec3<f32>) -> MeshOut {
    var out: MeshOut;
    let world = object.model * vec4(pos, 1.0);
    out.world = world.xyz;
    out.clip = globals.view_proj * world;
    return out;
}

@fragment
fn fs_mesh(in: MeshOut) -> @location(0) vec4<f32> {
    // Flat face normal from derivatives: no normal attribute needed, and
    // tessellated CAD gets its faceted look back.
    var n = normalize(cross(dpdx(in.world), dpdy(in.world)));
    let view = normalize(globals.eye.xyz - in.world);
    // Orient the normal toward the viewer so winding does not matter.
    if dot(n, view) < 0.0 {
        n = -n;
    }
    let key = max(dot(n, globals.light.xyz), 0.0);
    let fill = max(dot(n, view), 0.0) * 0.25;
    let ambient = 0.22;
    let lit = object.color.rgb * min(ambient + 0.65 * key + fill, 1.0);
    return vec4(encode(lit), object.color.a);
}

// ---- Mesh vertices as screen-space point sprites ---------------------------

struct PointOut {
    @builtin(position) clip: vec4<f32>,
};

@vertex
fn vs_point(
    @builtin(vertex_index) corner: u32,
    @location(0) inst_pos: vec3<f32>,
) -> PointOut {
    // Two triangles over quad corners (0,1,2, 2,1,3) generated from the
    // vertex index; the instance supplies the mesh vertex. A `var` is
    // required: WGSL forbids dynamic indexing into a `let` array.
    var quad = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u);
    let quad_id = quad[corner];
    let offset = vec2<f32>(
        select(-1.0, 1.0, (quad_id & 1u) == 1u),
        select(-1.0, 1.0, (quad_id & 2u) == 2u),
    );
    var out: PointOut;
    var clip = globals.view_proj * object.model * vec4(inst_pos, 1.0);
    let px_to_ndc = 2.0 * globals.misc.x / max(globals.misc.yz, vec2(1.0));
    clip = vec4(clip.xy + offset * px_to_ndc * clip.w, clip.zw);
    out.clip = clip;
    return out;
}

@fragment
fn fs_point() -> @location(0) vec4<f32> {
    return vec4(encode(object.color.rgb), 1.0);
}

// ---- Lines as screen-space bands -------------------------------------------

struct LineOut {
    @builtin(position) clip: vec4<f32>,
    // Linear rgb, a = strength.
    @location(0) color: vec4<f32>,
    // Signed distance from the line's middle, pixels.
    @location(1) across: f32,
    // x = half width, y = outline width, z = hidden strength (px / 0..1).
    @location(2) @interpolate(flat) pen: vec4<f32>,
};

// A point behind the near plane (clip z < 0) moved along the segment onto
// it, so a line running past the eye is cut, not flipped.
fn to_near(p: vec4<f32>, q: vec4<f32>) -> vec4<f32> {
    if p.z < 0.0 && q.z > p.z {
        let t = p.z / (p.z - q.z);
        return mix(p, q, t);
    }
    return p;
}

// One corner of the band for segment a–b (clip space): `corner` 0..5 walks
// two triangles; the band reaches `extent` pixels to each side and past
// each end. The corner in clip space, and its signed distance from the
// line's middle (pixels).
struct Corner {
    clip: vec4<f32>,
    across: f32,
};

fn band(ca_in: vec4<f32>, cb_in: vec4<f32>, corner: u32, extent: f32, bias: f32) -> Corner {
    let ca = to_near(ca_in, cb_in);
    let cb = to_near(cb_in, ca_in);
    // x: 0 at a, 1 at b; y: which side.
    var quad = array<vec2<f32>, 6>(
        vec2(0.0, -1.0),
        vec2(1.0, -1.0),
        vec2(0.0, 1.0),
        vec2(0.0, 1.0),
        vec2(1.0, -1.0),
        vec2(1.0, 1.0),
    );
    let q = quad[corner];
    let vp = max(globals.misc.yz, vec2(1.0));
    let wa = max(ca.w, 1e-6);
    let wb = max(cb.w, 1e-6);
    let sa = ca.xy / wa * vp * 0.5;
    let sb = cb.xy / wb * vp * 0.5;
    var dir = sb - sa;
    let len = length(dir);
    if len > 1e-5 {
        dir = dir / len;
    } else {
        dir = vec2(1.0, 0.0);
    }
    let nrm = vec2(-dir.y, dir.x);
    let at_b = q.x > 0.5;
    let base = select(ca, cb, at_b);
    let w = select(wa, wb, at_b);
    let cap = select(-1.0, 1.0, at_b);
    let offset = nrm * q.y * extent + dir * cap * extent;
    var out: Corner;
    out.clip = vec4(base.xy + offset * 2.0 / vp * w, base.z - bias * w, w);
    out.across = q.y * extent;
    return out;
}

@vertex
fn vs_line(
    @builtin(vertex_index) corner: u32,
    @location(0) a: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) pen: u32,
    @location(3) b: vec3<f32>,
) -> LineOut {
    let p = globals.pens[min(pen, 15u)];
    let half = max(p.x, 0.5);
    let extent = half + p.y + 1.0;
    let c = band(
        globals.view_proj * vec4(a, 1.0),
        globals.view_proj * vec4(b, 1.0),
        corner,
        extent,
        4e-4,
    );
    var out: LineOut;
    out.clip = c.clip;
    out.across = c.across;
    // Vertex colors are authored in sRGB; linearize so lighting-free output
    // round-trips through `encode`. Pens under a pixel wide fade instead.
    out.color = vec4(pow(color.rgb, vec3(2.2)), color.a * min(p.x * 2.0, 1.0));
    out.pen = vec4(half, p.y, p.z, 0.0);
    return out;
}

@vertex
fn vs_edge(
    @builtin(vertex_index) corner: u32,
    @location(0) a: vec3<f32>,
    @location(1) b: vec3<f32>,
) -> LineOut {
    let m = globals.view_proj * object.model;
    let half = max(object.params.x, 0.5);
    let extent = half + object.params.y + 1.0;
    // Pulled slightly toward the viewer so edges win against their own
    // faces.
    let c = band(m * vec4(a, 1.0), m * vec4(b, 1.0), corner, extent, 2e-4);
    var out: LineOut;
    out.clip = c.clip;
    out.across = c.across;
    out.color = vec4(object.edge.rgb, object.edge.a * min(object.params.x * 2.0, 1.0));
    out.pen = vec4(half, object.params.y, 0.0, 0.0);
    return out;
}

// The band's color at a fragment: the line, its outline, smooth edges.
fn band_color(in: LineOut) -> vec4<f32> {
    let d = abs(in.across);
    let half = in.pen.x;
    let halo = in.pen.y;
    let core = clamp(half + 0.5 - d, 0.0, 1.0);
    let outer = clamp(half + halo + 0.5 - d, 0.0, 1.0);
    var t = 1.0;
    if halo > 0.0 {
        t = core / max(outer, 1e-4);
    }
    let rgb = mix(globals.halo.rgb, in.color.rgb, t);
    let alpha = in.color.a * (core + (outer - core) * globals.halo.a);
    return vec4(rgb, alpha);
}

@fragment
fn fs_line(in: LineOut) -> @location(0) vec4<f32> {
    let c = band_color(in);
    if c.a <= 0.004 {
        discard;
    }
    return vec4(encode(c.rgb), c.a);
}

// The part of a line behind solids (drawn with the depth test reversed),
// as strong as its pen says.
@fragment
fn fs_line_hidden(in: LineOut) -> @location(0) vec4<f32> {
    let c = band_color(in);
    let a = c.a * in.pen.z;
    if a <= 0.004 {
        discard;
    }
    return vec4(encode(c.rgb), a);
}
