// Combat and ground-fire sprite sheets, screen damage and bullet tracers.
@group(0) @binding(1) var scene_depth: texture_depth_2d;
@group(0) @binding(2) var fx_sampler: sampler;
@group(0) @binding(3) var muzzle_ring: texture_2d<f32>;
@group(0) @binding(4) var muzzle_bloom_steam: texture_2d<f32>;
@group(0) @binding(5) var distortion_sampler: sampler;
@group(0) @binding(6) var blood_gradients: texture_2d<f32>;

// Per-sheet sprite texture bound in group 1 for `fs_sprite`.
@group(1) @binding(0) var sprite_tex: texture_2d<f32>;
@group(1) @binding(1) var sheet_layer: texture_2d<f32>;
@group(1) @binding(2) var sheet_aux: texture_2d<f32>;
// The two independent layouts supply the screen glow or unfiltered smoke moments.
@group(2) @binding(0) var aux_tex: texture_2d<f32>;

struct SpriteVertex {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    // x = soft_depth_range (0 disables soft fade, negative selects POV bloom coverage) or rope width (9)
    // y = mode (0 = VPK sprite, 1 = radial fallback, 2/3 = blood, 4/5 = tracer, 6 = ring, 7 = steam bloom, 8 = HE lens, 9 = tracer rope, 10 = tapered muzzle trail)
    // z = lit_factor, layer blend (6/7), distortion (9) or relative ribbon half-width (10)
    // w = isolated bloom overbright for flashes or source alpha zero for blood
    @location(3) params: vec4<f32>,
    @location(4) card_uv: vec2<f32>,
    @location(5) next_uv: vec4f,
    @location(6) frame_blend: vec2f,
    @location(7) motion_uv: vec4f,
    @location(8) motion_scale: vec2f,
};

struct SpriteOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) params: vec4<f32>,
    @location(4) view_depth: f32,
    @location(5) card_uv: vec2<f32>,
    @location(6) next_uv: vec4f,
    @location(7) @interpolate(flat) frame_blend: vec2f,
    @location(8) motion_uv: vec4f,
    @location(9) @interpolate(flat) motion_scale: vec2f,
};

// Map gradient (distance + height) fog: the gradient branch of `map_full.wgsl::eval_map_fog`
// verbatim, fed from the active map's `LightingUniforms.grad_fog*` (CS2 `buildFogUniforms` packing:
// x/y = -start/span, 1/span; z = max_opacity; w = exponent; height band = end/span, -1/span, exp;
// fog_height.w = world scale, fog_color.w = world origin altitude). Returns (in-scatter, transmittance).
// Cubemap fog is not applied here (needs the map's fog cube binding).
fn fog_height_amount(h_band: vec3<f32>, altitude: f32) -> f32 {
    if (h_band.z <= 0.0) { return 1.0; }
    let base = max(h_band.x + h_band.y * altitude, 0.0);
    return clamp(pow(base, max(h_band.z, 1e-6)), 0.0, 1.0);
}

fn eval_map_gradient_fog(world_pos: vec3<f32>, eye_pos: vec3<f32>) -> vec4<f32> {
    let ray = world_pos - eye_pos;
    let world_scale = frame.fog_height.w;
    let dist = length(ray) * world_scale;
    let altitude = world_pos.y * world_scale + frame.fog_color.w;
    var gradient: f32 = 0.0;
    if (frame.fog_grad.z > 0.0) {
        let t = clamp(frame.fog_grad.x + frame.fog_grad.y * dist, 0.0, 1.0);
        gradient = pow(t, max(frame.fog_grad.w, 1e-6))
            * fog_height_amount(frame.fog_height.xyz, altitude)
            * frame.fog_grad.z;
    }
    return vec4<f32>(frame.fog_color.rgb * gradient, 1.0 - gradient);
}

fn linearize_depth(raw_d: f32, z_near: f32, z_far: f32) -> f32 {
    let denom = max(z_far - raw_d * (z_far - z_near), 1e-4);
    return (z_near * z_far) / denom;
}

// Screen particles live in clip space after the viewmodel, with no world depth fade.
struct ScreenVertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    // Collection glow, particle opacity, glow radius scale, splatter overbright.
    @location(1) effect: vec4f,
    @location(2) atlas: vec4f,
}

@vertex
fn vs_screen(in: SpriteVertex) -> ScreenVertex {
    return ScreenVertex(vec4f(in.pos, 1.), in.uv, in.color, in.params);
}

// 1D color lookups from the localfrontenemy and lp_spray sprite renderers.
fn screen_blood_tint(a: f32, front: bool) -> vec3f {
    var rgb = mix(vec3f(238., 71., 15.), vec3f(193., 49., 0.),
                  select(1., saturate((a - 0.002584) / (0.072351 - 0.002584)), front));
    let mid = select(0.180879, 0.21447, front);
    let dark = select(0.478036, 0.382429, front);
    rgb = mix(rgb, vec3f(183., 21., 0.), saturate((a - 0.072351) / (mid - 0.072351)));
    rgb = mix(rgb, vec3f(103., 11., 8.), saturate((a - mid) / (dark - mid)));
    rgb = mix(rgb, vec3f(93., 10., 10.), saturate((a - dark) / (0.563307 - dark)));
    rgb = mix(rgb, vec3f(54., 13., 6.), saturate((a - 0.563307) / (0.74677 - 0.563307)));
    rgb = mix(rgb, select(vec3f(35., 1., 1.), vec3f(11., 0., 0.), front),
              saturate((a - 0.74677) / (1. - 0.74677)));
    return pow(rgb / 255., vec3f(2.2));
}

fn screen_glow_tint(value: f32, simple: bool) -> vec3f {
    var rgb = vec3f(52., 0., 0.) * saturate((value - 0.005168) / (0.157623 - 0.005168));
    rgb = mix(rgb, vec3f(97., 0., 14.), saturate((value - 0.157623) / (0.457364 - 0.157623)));
    let peak = select(vec3f(211., 10., 40.), vec3f(139., 0., 0.), simple);
    rgb = mix(rgb, peak, saturate((value - 0.457364) / (1. - 0.457364)));
    return pow(rgb / 255., vec3f(2.2));
}

@fragment
fn fs_screen(in: ScreenVertex) -> @location(0) vec4f {
    let p = in.uv * 2. - 1.;
    let uv = p * in.effect.z * 0.5 + 0.5;
    let sheet = textureSample(sprite_tex, fx_sampler, mix(in.atlas.xy, in.atlas.zw, clamp(uv, vec2f(0.), vec2f(1.))));
    let flecks = in.effect.y * sheet.a * (1. - smoothstep(0.88, 1., max(abs(p.x), abs(p.y)) * in.effect.z));
    // The 1.2 final scale enlarges the light_glow_01 image about its centre.
    let glow = textureSample(aux_tex, fx_sampler, p / (2. * 1.2) + 0.5);
    // The glow lookup replaces RGB. Recover its byte-space intensity from
    // the sRGB atlas while retaining the light flare's separate alpha.
    let glow_level = pow(dot(glow.rgb, vec3f(0.2126, 0.7152, 0.0722)), 1. / 2.2);
    let light = screen_glow_tint(glow_level, in.effect.w == 0.) * glow.a * in.effect.x;
    let front = in.effect.w > 2.;
    let tint = select(vec3f(249., 55., 55.), vec3f(228., 33., 33.), front);
    // PARTICLE_ALPHA_REFERENCE_ALPHA_OPAQUE fades the thinnest edges first.
    let coverage = smoothstep(0.75, 1., sheet.a + in.effect.y);
    // The final splatter texture mixes its alpha back into RGBA at 0.5.
    let blood = screen_blood_tint(sheet.a, front) * pow(tint / 255., vec3f(2.2))
                * flecks * in.effect.w * coverage * mix(1., sheet.a, 0.5);
    // Both renderers have a full add-self term. Preserve the scene below them.
    return vec4f(light + blood, 0.);
}

// The HE anamorphic flare is an unoccluded camera effect only when its
// source is visible. Evaluate the small proxy around CP0 once per corner,
// independently of the much larger streak that is drawn over the scene.
fn he_lens_visibility(centre: vec2f, z: f32) -> f32 {
    if (z <= 0.) { return 0.; }
    let rows = transpose(frame.view_proj);
    let proxy = vec2f(length(rows[0].xyz), length(rows[1].xyz)) * (32. / z);
    let dims = vec2f(textureDimensions(scene_depth));
    let near = max(frame.sun_dir.w, 0.5);
    let far = max(frame.sun_color.w, near + 10.);
    var exposed = 0.;
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            if (x * x + y * y > 5) { continue; }
            let ndc = centre + vec2f(f32(x), f32(y)) * 0.4 * proxy;
            if (any(abs(ndc) >= vec2f(1.))) { continue; }
            let uv = ndc * vec2f(0.5, -0.5) + 0.5;
            let d = textureLoad(scene_depth, vec2i(uv * dims), 0);
            if (frame.flags.x < 0.5 || linearize_depth(d, near, far) >= z - 50.) {
                exposed += 1.;
            }
        }
    }
    // m_flInputMax is 0.1 of the 21-sample proxy.
    return saturate(exposed / 2.1);
}

@vertex
fn vs_sprite(in: SpriteVertex) -> SpriteOut {
    var out: SpriteOut;
    let clip = frame.view_proj * vec4<f32>(in.pos, 1.0);
    out.clip_pos = clip;
    out.world_pos = in.pos;
    out.uv = in.uv;
    out.card_uv = in.card_uv;
    out.next_uv = in.next_uv;
    out.frame_blend = in.frame_blend;
    out.motion_uv = in.motion_uv;
    out.motion_scale = in.motion_scale;
    out.color = in.color;
    out.params = in.params;
    out.view_depth = clip.w;
    if (in.params.y == 9.) {
        // Spritecard weights both layers' U by the unclamped node radius.
        out.uv.x *= in.params.x;
        out.card_uv.x *= in.params.x;
    }
    if (in.params.y == 10.) {
        // Like spritecard_trail_frames, interpolate U times the width
        // across a tapered ribbon. Do this for both atlas frames.
        out.uv.x *= in.params.z;
        out.next_uv.x *= in.params.z;
    }
    if (in.params.y == 8.) {
        let visibility = he_lens_visibility(in.card_uv, clip.w);
        let origin = in.card_uv * clip.w;
        let xy = mix(origin, clip.xy, mix(0.25, 1., visibility));
        out.clip_pos = vec4f(xy, 0., clip.w);
        out.color.a *= visibility;
    }
    return out;
}

@fragment
fn fs_sprite(in: SpriteOut) -> @location(0) vec4<f32> {
    return shade_sprite(in, in.clip_pos.xy);
}

// The world-depth smoke resolve cannot see translucent ribbons. Compare each
// tracer fragment to the smoke interval, as for forward glass, so the portion
// between the cloud and the eye remains visible even over opaque smoke.
@fragment
fn fs_smoke_tracer(in: SpriteOut) -> @location(0) vec4<f32> {
    let color = shade_sprite(in, in.clip_pos.xy);
    let pixel = in.clip_pos.xy * 0.5 - 0.5;
    let base = vec2i(floor(pixel));
    let limit = vec2i(textureDimensions(aux_tex)) - 1;
    let f = fract(pixel);
    var opacity = 0.;
    for (var i = 0; i < 4; i++) {
        let offset = vec2i(i & 1, i >> 1);
        let m = textureLoad(aux_tex, clamp(base + offset, vec2i(0), limit), 0);
        let fraction = saturate((in.view_depth - m.z) / max(m.y - m.z, 0.001));
        let w = select(1. - f, f, offset == vec2i(1));
        // Optical depth accumulates along the part of the ray in smoke.
        let transmittance = pow(max(1. - m.w, 1e-4), fraction);
        opacity += w.x * w.y * select(1. - transmittance, m.w, fraction >= 1.);
    }
    let visibility = saturate(1. - opacity);
    // BLEND_ADD uses ONE for the source, so smoke acts on RGB directly.
    if (in.params.y == 5.) {
        return color * visibility;
    }
    return vec4f(color.rgb, color.a * visibility);
}

fn bloom_sprite(in: SpriteOut) -> vec4<f32> {
    let full = textureDimensions(scene_depth, 0);
    let quarter = max(full / 4u, vec2<u32>(1u));
    let pixel = in.clip_pos.xy * vec2<f32>(full) / vec2<f32>(quarter);
    var color = shade_sprite(in, pixel);
    if (u32(in.params.y + 0.5) == 7u) {
        // The SMG alternate disables this layer in its visible renderer.
        var steam = textureSampleLevel(muzzle_bloom_steam, fx_sampler, in.card_uv, 0.);
        if (in.frame_blend.y > 0.) {
            let next = textureSampleLevel(muzzle_bloom_steam, fx_sampler, in.next_uv.zw, 0.);
            steam = mix(steam, next, in.frame_blend.y);
        }
        color *= mix(vec4f(1.), steam, in.params.z);
    }
    if (u32(in.params.y + 0.5) == 9u) {
        // Rope particles pack their quantized bloom tint separately from
        // the main pass. The two channel ratios differ even on a gray tint.
        color *= vec4f(in.params.w, in.frame_blend, 1.);
        return color;
    }
    var visibility = 1.;
    if (in.params.x < 0.) {
        // POV sprites are behind the whole viewmodel. Its projection has
        // separate near/far planes, so use coverage instead of comparing Z.
        // Sample the four quadrants of this bloom pixel before the blur.
        let last = vec2i(full) - 1;
        for (var i = 0; i < 4; i++) {
            let offset = vec2i(i & 1, i >> 1) * 2 - 1;
            let p = clamp(vec2i(pixel) + offset, vec2i(0), last);
            visibility -= select(0., 0.25, textureLoad(scene_depth, p, 0) < 0.9999);
        }
    }
    return vec4<f32>(color.rgb * in.params.w, color.a * visibility);
}

@fragment
fn fs_world_bloom(in: SpriteOut) -> @location(0) vec4<f32> {
    return bloom_sprite(in);
}

@fragment
fn fs_lighten_bloom(in: SpriteOut) -> @location(0) vec4<f32> {
    // The MAX blend operation ignores blend factors. Apply the original
    // trail's texture opacity and lifetime fade before the comparison.
    let color = bloom_sprite(in);
    return vec4f(color.rgb * color.a, color.a);
}

fn sprite_srgb(c: vec3f) -> vec3f {
    return select(c * 12.92, 1.055 * pow(c, vec3f(1. / 2.4)) - 0.055, c > vec3f(0.0031308));
}

// SPRITECARD_TEXTURE_1D_COLOR_LOOKUP reads the sRGB luminance of
// premultiplied RGB, including in the single-channel alpha ramps.
fn sprite_lookup(t: vec4f) -> f32 {
    return dot(sprite_srgb(max(t.rgb * t.a, vec3f(0.))), vec3f(0.2125, 0.7154, 0.0721));
}

// Rows 0/1 are spray and core. The three damage bands occupy rows 2..4.
// Sample at each row center, with the same wrap along U as spritecard.
fn blood_tint(x: f32, mode: u32) -> vec3f {
    let row = mode - select(2u, 10u, mode >= 12u);
    let v = (f32(row) + 0.5) / f32(textureDimensions(blood_gradients).y);
    return textureSampleLevel(blood_gradients, distortion_sampler, vec2f(x, v), 0.).rgb;
}

// Both RenderTrails layers use sRGB views. The loose spark derives alpha
// from its filtered RGB, while sequence four carries its own opacity.
fn tracer_sample(t: vec4f, overlay: bool) -> vec4f {
    let a = select(dot(t.rgb, vec3f(0.299, 0.587, 0.114)), t.a, overlay);
    let x = sprite_lookup(vec4f(t.rgb, a));
    // The one-row sRGB lookup wraps U. V samples the single texel center.
    let ramp = textureSampleLevel(sheet_layer, distortion_sampler, vec2f(x, 0.5), 0.);
    // The gradient uses MULTIPLY and carries forward the previous alpha.
    return vec4f(t.rgb * ramp.rgb, a * a);
}

fn shade_sprite(in: SpriteOut, pixel: vec2<f32>) -> vec4<f32> {
    if (dot(in.world_pos, frame.clip_plane.xyz) + frame.clip_plane.w < 0.0) {
        discard;
    }

    let mode = u32(in.params.y + 0.5);
    var tex_rgba: vec4<f32>;

    if (mode == 1u) {
        // Fallback radial glow when VPK sprite sheets are absent in headless tests.
        let d = length(in.uv - vec2<f32>(0.5)) * 2.0;
        let core = exp(-d * d * 7.5);
        let halo = exp(-d * d * 2.2) * 0.45;
        let intensity = clamp(core + halo, 0.0, 1.0) * (1.0 - smoothstep(0.75, 1.0, d));
        tex_rgba = vec4<f32>(vec3<f32>(1.0), intensity);
    } else if (mode == 9u) {
        let uv = vec2f(in.uv.x / in.params.x, in.uv.y);
        let noise_uv = vec2f(in.card_uv.x / in.params.x, in.card_uv.y);
        // The distortion map tiles and is converted back to sRGB after filtering.
        let noise = textureSample(sheet_layer, distortion_sampler, noise_uv);
        // Without BC support the one-pixel white view has no offset.
        let weight = select(0., noise.a, textureDimensions(sheet_layer).x > 1u);
        let offset = (2. * sprite_srgb(noise.rgb).rg - 1.) * (0.125 * weight * in.params.z);
        tex_rgba = textureSampleLevel(sprite_tex, fx_sampler, uv - offset, 0.);
    } else {
        let width = select(1., in.params.z, mode == 10u);
        var uv = vec2f(in.uv.x / width, in.uv.y);
        var next_uv = vec2f(in.next_uv.x / width, in.next_uv.y);
        // ANIMMOTIONVEC stores a signed 2D displacement in linear BC3 G/A.
        // Warp towards the same instant from each end of the frame interval.
        if (any(in.motion_scale != vec2f(0.))) {
            let first = textureSample(sheet_layer, fx_sampler, in.motion_uv.xy).ga;
            let second = textureSample(sheet_layer, fx_sampler, in.motion_uv.zw).ga;
            uv -= (first * 2. - 1.) * in.motion_scale * in.frame_blend.x;
            next_uv += (second * 2. - 1.) * in.motion_scale * (1. - in.frame_blend.x);
        }
        tex_rgba = textureSample(sprite_tex, fx_sampler, uv);
        // Sprite cards cross-fade the two straight RGBA samples before
        // tint, the second layer and the output blend are applied.
        if (in.frame_blend.x > 0.) {
            let next = textureSample(sprite_tex, fx_sampler, next_uv);
            tex_rgba = mix(tex_rgba, next, in.frame_blend.x);
        }
        if (mode == 2u || mode == 3u || mode == 16u || (mode >= 12u && mode <= 14u)) {
            let alpha = saturate((tex_rgba.a - in.params.w) / (1. - in.params.w));
            let x = sprite_lookup(tex_rgba);
            let tint = blood_tint(x, select(mode, 3u, mode == 16u));
            tex_rgba = vec4<f32>(tint, alpha);
            if (mode == 16u) {
                // blood_impact_low_forw_spray subtracts the breakup tile from
                // both the colour and coverage of its blood_spray_top card.
                let breakup = textureSample(sheet_aux, fx_sampler, in.card_uv);
                tex_rgba = vec4f(
                    max(tex_rgba.rgb - breakup.rgb, vec3f(0.)),
                    max(tex_rgba.a - breakup.a, 0.)
                );
            }
        } else if (mode == 15u) {
            // The second blood-mist renderer uses tile_noise_gaussian with
            // SPRITECARD_TEXTURE_BLEND_MOD2X.
            let gaussian = textureSample(sheet_aux, fx_sampler, in.card_uv);
            tex_rgba *= gaussian * 2.;
        } else if (mode == 4u || mode == 5u) {
            tex_rgba = tracer_sample(tex_rgba, mode == 5u);
        } else if (mode == 6u) {
            // The static second layer spans the uncropped card, independent of the atlas frame.
            let ring = textureSampleLevel(muzzle_ring, fx_sampler, in.card_uv, 0.);
            tex_rgba *= mix(vec4<f32>(1.), ring, in.params.z);
        }
    }

    // Soft depth intersection fade against scene Depth32Float.
    var depth_fade: f32 = 1.0;
    let soft_depth = select(in.params.x, 1., mode == 9u);
    if (frame.flags.x > 0.5 && soft_depth > 0.05) {
        let dims = vec2<i32>(textureDimensions(scene_depth, 0));
        let pix = clamp(vec2<i32>(pixel), vec2<i32>(0), dims - vec2<i32>(1));
        let raw_d = textureLoad(scene_depth, pix, 0);
        if (raw_d < 0.9999) {
            let z_near = max(frame.sun_dir.w, 0.5);
            let z_far = max(frame.sun_color.w, z_near + 10.0);
            let scene_z = linearize_depth(raw_d, z_near, z_far);
            let delta = scene_z - max(in.view_depth, z_near);
            depth_fade = clamp(delta / soft_depth, 0.0, 1.0);
        }
    }

    let lit_factor = select(clamp(in.params.z, 0.0, 1.0), 0., mode == 6u || mode == 7u || mode == 9u || mode == 10u);
    // Lit media (dust/smoke/debris puffs/blood mist): the map's linear HDR hemisphere ambient plus sun
    // with Valve's squared half-Lambert wrap; the billboard normal faces the eye. Emissive sprites
    // (lit_factor = 0: sparks, muzzle flash, fire glow, tracers) stay self-lit.
    let bb_n = normalize(frame.eye_pos.xyz - in.world_pos + vec3<f32>(0.0, 1e-5, 0.0));
    let half_lambert = dot(bb_n, frame.sun_dir.xyz) * 0.5 + 0.5;
    let ambient = mix(frame.ground_color.rgb, frame.sky_color.rgb, bb_n.y * 0.5 + 0.5)
        + frame.sun_color.rgb * (half_lambert * half_lambert);
    // Blood uses the control point's tint or its authored color ramp.
    // The second billboard lighting term otherwise changes with the camera.
    let blood = mode == 2u || mode == 3u || mode == 16u || (mode >= 11u && mode <= 15u);
    let shade = mix(vec3<f32>(1.0), ambient, select(lit_factor, 0., blood));

    let final_rgb = tex_rgba.rgb * in.color.rgb * shade;
    let final_a = tex_rgba.a * in.color.a * depth_fade;
    // BLEND_ADD emits RGB even when the tracer barely attenuates the background.
    // POV muzzle trails can still light the HDR target at 2/255 vertex
    // alpha, even where texture coverage puts final_a below the cutoff.
    let pov_trail = mode == 10u && in.params.x < 0.;
    if (mode != 5u && !pov_trail && final_a <= 0.002) {
        discard;
    }
    // Alpha-blended lit media receive full map fog in-scatter; additive/emissive sprites are only
    // attenuated by fog transmittance so distant flashes fade naturally in dense fog.
    let fog = eval_map_gradient_fog(in.world_pos, frame.eye_pos.xyz);
    return vec4<f32>(final_rgb * fog.a + fog.rgb * lit_factor, final_a);
}
