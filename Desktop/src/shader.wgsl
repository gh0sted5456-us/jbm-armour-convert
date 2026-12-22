struct MeshUniforms {
    mvp: mat4x4<f32>,
    cam_pos: vec4<f32>,          // xyz = eye, w = exposure
    base_color: vec4<f32>,
    dye_color_str: vec4<f32>,    // xyz = sRGB dye, w = dye strength 0..1
    highlight_col_str: vec4<f32>,// xyz = sRGB mesh highlight color, w = highlight strength 0..1
    pbr_flags: vec4<f32>,        // x = metallic, y = roughness, z = use_tex, w = clip_tint
    key_dir_int: vec4<f32>,      // xyz = unit dir, w = intensity
    key_col: vec4<f32>,          // rgb = color, w = rim_boost
    fill_dir_int: vec4<f32>,     // xyz = unit dir, w = intensity
    fill_col: vec4<f32>,         // rgb = color, w = cam_fill
    rim_dir_int: vec4<f32>,      // xyz = unit dir, w = intensity
    rim_col: vec4<f32>,          // rgb = color, w = outline_thickness
    hemi_sky: vec4<f32>,         // rgb = upper hemisphere ambient, w = show_stretch_map
    hemi_gnd: vec4<f32>,         // rgb = lower hemisphere ambient
};

@group(0) @binding(0) var<uniform> u: MeshUniforms;
@group(0) @binding(1) var u_tex: texture_2d<f32>;
@group(0) @binding(2) var u_samp: sampler;

struct MeshIn {
    @location(0) pos: vec3<f32>,
    @location(1) norm: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) selected: f32,
    @location(4) stretch: f32,
};

struct MeshOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) wpos: vec3<f32>,
    @location(1) wnorm: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) selected: f32,
    @location(4) stretch: f32,
};

@vertex
fn vs_mesh(v: MeshIn) -> MeshOut {
    var o: MeshOut;
    o.clip = u.mvp * vec4<f32>(v.pos, 1.0);
    o.wpos = v.pos;
    o.wnorm = v.norm;
    o.uv = v.uv;
    o.selected = v.selected;
    o.stretch = v.stretch;
    return o;
}

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn spec_lobe(N: vec3<f32>, L: vec3<f32>, V: vec3<f32>, shininess: f32) -> f32 {
    let H = normalize(L + V);
    return pow(max(dot(N, H), 0.0), shininess);
}

@fragment
fn fs_mesh(i: MeshOut, @builtin(front_facing) ff: bool) -> @location(0) vec4<f32> {
    var N = normalize(i.wnorm);
    if (!ff) { N = -N; }
    let V = normalize(u.cam_pos.xyz - i.wpos);
    let ndotv = max(dot(N, V), 0.0);

    var albedo = u.base_color;
    if (u.pbr_flags.z > 0.5) {
        let tex = textureSample(u_tex, u_samp, i.uv);
        if (tex.a < 0.12) { discard; }
        albedo = vec4<f32>(tex.rgb * u.base_color.rgb, tex.a);
    }

    // Live JBM Armor Studio dye blend (luminance-preserving tint in linear space)
    let dye_str = clamp(u.dye_color_str.w, 0.0, 1.0);
    if (dye_str > 0.005) {
        let dye_lin = pow(max(u.dye_color_str.rgb, vec3<f32>(0.0)), vec3<f32>(2.2));
        let lum = dot(albedo.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let dyed = dye_lin * (0.14 + 1.50 * lum);
        albedo = vec4<f32>(mix(albedo.rgb, dyed, dye_str), albedo.a);
    }

    // Per-Mesh Highlight Color (inspect overlaps, seams, and fit clearly on the character body!)
    let hl_str = clamp(u.highlight_col_str.w, 0.0, 1.0);
    if (hl_str > 0.005) {
        let hl_lin = pow(max(u.highlight_col_str.rgb, vec3<f32>(0.0)), vec3<f32>(2.2));
        let lum = dot(albedo.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        // Preserve subtle texture micro-detail even at high highlight opacity
        let hl_shaded = hl_lin * (0.48 + 0.72 * clamp(lum * 2.4, 0.0, 1.0));
        albedo = vec4<f32>(mix(albedo.rgb, hl_shaded, hl_str), albedo.a);
    }

    // Live Stretch / Compression Heatmap Overlay (Blue=Compressed, Mesh Color=Neutral, Yellow->Red=Stretched)
    if (u.hemi_sky.w > 0.5) {
        let st = i.stretch;
        if (st > 0.012) {
            let t = clamp((st - 0.012) / 0.15, 0.0, 1.0);
            let heat = mix(vec3<f32>(0.96, 0.86, 0.05), vec3<f32>(0.98, 0.05, 0.04), t);
            albedo = vec4<f32>(mix(albedo.rgb, heat, 0.42 + 0.54 * t), albedo.a);
        } else if (st < -0.012) {
            let t = clamp((-st - 0.012) / 0.14, 0.0, 1.0);
            let cool = mix(vec3<f32>(0.08, 0.62, 0.98), vec3<f32>(0.06, 0.16, 0.98), t);
            albedo = vec4<f32>(mix(albedo.rgb, cool, 0.42 + 0.52 * t), albedo.a);
        }
    }

    let metallic = clamp(u.pbr_flags.x, 0.0, 1.0);
    let roughness = clamp(u.pbr_flags.y, 0.08, 1.0);
    let shininess = mix(84.0, 10.0, roughness);
    let spec_strength = mix(0.14, 0.65, metallic) * (1.12 - roughness * 0.65);
    let fresnel = pow(1.0 - ndotv, 3.2);
    let spec_tint = mix(vec3<f32>(0.96), max(albedo.rgb * 1.4, vec3<f32>(0.22)), metallic);

    let L1 = normalize(u.key_dir_int.xyz);
    let L2 = normalize(u.fill_dir_int.xyz);
    let L3 = normalize(u.rim_dir_int.xyz);

    let d1 = clamp((dot(N, L1) + 0.18) / 1.18, 0.0, 1.0) * u.key_dir_int.w;
    let d2 = clamp((dot(N, L2) + 0.22) / 1.22, 0.0, 1.0) * u.fill_dir_int.w;
    let d3 = max(dot(N, L3), 0.0) * u.rim_dir_int.w * 0.50;
    let d_cam = clamp((ndotv + 0.12) / 1.12, 0.0, 1.0) * u.fill_col.w;

    let hemi_t = clamp(N.z * 0.5 + 0.5, 0.0, 1.0);
    let ambient = mix(u.hemi_gnd.rgb, u.hemi_sky.rgb, hemi_t);

    let R = reflect(-V, N);
    let env_band = mix(u.hemi_gnd.rgb * 1.1, u.hemi_sky.rgb * 2.2, clamp(R.z * 0.5 + 0.5, 0.0, 1.0));
    let env_spec = env_band * spec_tint * (metallic * 0.42 + fresnel * 0.24) * (1.05 - roughness * 0.60);

    let s1 = spec_lobe(N, L1, V, shininess) * u.key_dir_int.w * u.key_col.rgb;
    let s2 = spec_lobe(N, L2, V, shininess * 0.55) * u.fill_dir_int.w * u.fill_col.rgb * 0.45;
    let s3 = spec_lobe(N, L3, V, shininess * 0.65) * u.rim_dir_int.w * u.rim_col.rgb * 0.75;
    let rim = fresnel * (0.25 + 0.75 * max(dot(N, L3) * 0.5 + 0.5, 0.0)) * u.rim_col.rgb * u.key_col.w * 0.18;

    let diff_light = ambient + u.key_col.rgb * d1 + u.fill_col.rgb * d2 + u.rim_col.rgb * d3 + vec3<f32>(0.96, 0.98, 1.0) * d_cam;
    let lifted_albedo = mix(albedo.rgb, max(albedo.rgb, vec3<f32>(0.025)), 0.35);
    let diff_albedo = lifted_albedo * mix(1.0, 0.84, metallic);

    let hdr = diff_albedo * diff_light + spec_tint * (s1 + s2 + s3) * spec_strength + env_spec + rim;
    var col = aces_tonemap(hdr * u.cam_pos.w);

    if (u.pbr_flags.w > 0.5) {
        col = mix(col, vec3<f32>(0.85, 0.05, 0.07), 0.55);
    }
    if (i.selected > 1.5) {
        col = mix(col, vec3<f32>(0.10, 0.86, 0.54), 0.42);
    } else if (i.selected > 0.5) {
        col = mix(col, vec3<f32>(0.95, 0.55, 0.06), 0.50);
    } else if (i.selected < -0.05) {
        let mw = clamp(-i.selected, 0.0, 1.0);
        col = mix(col, vec3<f32>(0.10, 0.14, 0.36), 0.65 * mw);
    }
    return vec4<f32>(col, 1.0);
}

// --- Inverted-Hull 3D Mesh Selection / Silhouette Outline Shader ---
struct OutlineUniforms {
    mvp: mat4x4<f32>,
    color: vec4<f32>,
    params: vec4<f32>, // x = thickness_cm
};
@group(0) @binding(0) var<uniform> ou: OutlineUniforms;

@vertex
fn vs_outline(v: MeshIn) -> @builtin(position) vec4<f32> {
    let n = normalize(v.norm + vec3<f32>(1e-5, 0.0, 0.0));
    let extruded = v.pos + n * ou.params.x;
    return ou.mvp * vec4<f32>(extruded, 1.0);
}

@fragment
fn fs_outline() -> @location(0) vec4<f32> {
    return ou.color;
}

// --- Line / Grid / Brush Ring Shader ---
struct LineUniforms {
    mvp: mat4x4<f32>,
    color: vec4<f32>,
};
@group(0) @binding(0) var<uniform> lu: LineUniforms;

@vertex
fn vs_line(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    return lu.mvp * vec4<f32>(pos, 1.0);
}

@fragment
fn fs_line() -> @location(0) vec4<f32> {
    return lu.color;
}

// --- Offscreen Blit Shader ---
@group(0) @binding(0) var blit_tex: texture_2d<f32>;
@group(0) @binding(1) var blit_samp: sampler;

struct BlitOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_blit(@builtin(vertex_index) vi: u32) -> BlitOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var uv = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(2.0, 1.0),
        vec2<f32>(0.0, -1.0),
    );
    var o: BlitOut;
    o.pos = vec4<f32>(pos[vi], 0.0, 1.0);
    o.uv = uv[vi];
    return o;
}

@fragment
fn fs_blit(i: BlitOut) -> @location(0) vec4<f32> {
    return textureSample(blit_tex, blit_samp, i.uv);
}
