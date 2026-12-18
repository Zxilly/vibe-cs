use vibe_cs_source_assets::{
    NativeAlphaMode, NativeBlend, NativeDetailMode, NativeFoliageWind, NativeMaterial,
    NativeSoftness, NativeWaterShader,
};

use crate::{camera::source_dir_to_world, map_gpu::DrawBucket};

use super::{
    ExtendedDrawBucket, color_matrix_rows, material_upload::MaterialUploadState, set_correct_rows,
};

pub(super) fn apply_blend_modes(
    mat: &NativeMaterial,
    state: &mut MaterialUploadState,
    get_tex: &mut dyn FnMut(usize, bool) -> Option<wgpu::TextureView>,
) {
    // Blend modes (Height / Mask / Decal)
    if let Some(blend) = &mat.blend {
        match blend {
            NativeBlend::Height {
                new_blending,
                color_tint,
                model_tint_amount,
                layers,
            } => {
                if *new_blending {
                    state.flags0 |= 16384;
                }
                state.u.uv_xform = [1.0, 1.0, 0.0, 0.0];
                state.u.color_tint[0] = color_tint[0];
                state.u.color_tint[1] = color_tint[1];
                state.u.color_tint[2] = color_tint[2];
                state.u.pbr_params[2] = *model_tint_amount;
                state.blend_kind = layers.len().clamp(1, 3) as u32;
                super::material_borders::pack_layer_borders(layers, &mut state.u);

                if let Some(l0) = layers.first() {
                    state.u.l0_u = [l0.uv[0], l0.uv[1], l0.uv[2], f32::from(l0.uv_set)];
                    state.u.l0_v = [l0.uv[3], l0.uv[4], l0.uv[5], 0.0];
                    state.u.hband0 = [
                        l0.height_scale,
                        l0.height_zero,
                        l0.softness,
                        l0.mask_with_height,
                    ];
                    state.u.hmeta0 = [
                        l0.tint_mask[0],
                        l0.tint_mask[1],
                        l0.underlying,
                        l0.color_overlay,
                    ];
                    state.u.hextra0 = [
                        l0.color_replace,
                        f32::from(l0.vertex_color_mode),
                        f32::from(l0.model_tint),
                        0.0,
                    ];
                    let cm0 = color_matrix_rows(&l0.tinted);
                    state.u.tinted_m0_r0 = cm0[0];
                    state.u.tinted_m0_r1 = cm0[1];
                    state.u.tinted_m0_r2 = cm0[2];
                    set_correct_rows(&mut state.u, 0, l0.correct.as_ref());
                    state.u.color_tint[3] = l0.distance_softness.unwrap_or(1.0);
                    if let Some(v) = get_tex(l0.height, false) {
                        state.tex_height0 = v;
                    }
                }
                if let Some(l1) = layers.get(1) {
                    state.u.l1_u = [l1.uv[0], l1.uv[1], l1.uv[2], f32::from(l1.uv_set)];
                    state.u.l1_v = [l1.uv[3], l1.uv[4], l1.uv[5], 0.0];
                    state.u.hband1 = [
                        l1.height_scale,
                        l1.height_zero,
                        l1.softness,
                        l1.mask_with_height,
                    ];
                    state.u.hmeta1 = [
                        l1.tint_mask[0],
                        l1.tint_mask[1],
                        l1.underlying,
                        l1.color_overlay,
                    ];
                    let br = l1.border_roughness.and_then(|b| b.roughness);
                    if br.is_some() {
                        state.flags1 |= 2_097_152;
                    }
                    state.u.hextra1 = [
                        l1.color_replace,
                        f32::from(l1.vertex_color_mode),
                        f32::from(l1.model_tint),
                        br.unwrap_or(0.5),
                    ];
                    let cm1 = color_matrix_rows(&l1.tinted);
                    state.u.tinted_m1_r0 = cm1[0];
                    state.u.tinted_m1_r1 = cm1[1];
                    state.u.tinted_m1_r2 = cm1[2];
                    set_correct_rows(&mut state.u, 1, l1.correct.as_ref());
                    if let Some(f) = l1.facing {
                        let d = source_dir_to_world(f.direction);
                        state.u.facing1 = [d.x, d.y, d.z, f.spread];
                        state.u.facing_border[0] = f.softness;
                    }
                    if let Some(v) = get_tex(l1.texture, true) {
                        state.tex_layer1 = v;
                    }
                    if let Some(v) = get_tex(l1.height, false) {
                        state.tex_height1 = v;
                    }
                }
                if let Some(l2) = layers.get(2) {
                    state.u.l2_u = [l2.uv[0], l2.uv[1], l2.uv[2], f32::from(l2.uv_set)];
                    state.u.l2_v = [l2.uv[3], l2.uv[4], l2.uv[5], 0.0];
                    state.u.hband2 = [
                        l2.height_scale,
                        l2.height_zero,
                        l2.softness,
                        l2.mask_with_height,
                    ];
                    state.u.hmeta2 = [
                        l2.tint_mask[0],
                        l2.tint_mask[1],
                        l2.underlying,
                        l2.color_overlay,
                    ];
                    state.u.hextra2 = [
                        l2.color_replace,
                        f32::from(l2.vertex_color_mode),
                        f32::from(l2.model_tint),
                        0.0,
                    ];
                    let cm2 = color_matrix_rows(&l2.tinted);
                    state.u.tinted_m2_r0 = cm2[0];
                    state.u.tinted_m2_r1 = cm2[1];
                    state.u.tinted_m2_r2 = cm2[2];
                    set_correct_rows(&mut state.u, 2, l2.correct.as_ref());
                    if let Some(f) = l2.facing {
                        let d = source_dir_to_world(f.direction);
                        state.u.facing2 = [d.x, d.y, d.z, f.spread];
                        state.u.facing_border[1] = f.softness;
                    }
                    if let Some(v) = get_tex(l2.texture, true) {
                        state.tex_layer2 = v;
                    }
                    if let Some(v) = get_tex(l2.height, false) {
                        state.tex_height2 = v;
                    }
                }
                if let Some(ov) = mat.blend_color_overlay
                    && let Some(v) = get_tex(ov.texture, true)
                {
                    state.flags0 |= 1_073_741_824;
                    state.tex_overlay = v;
                    state.u.mask_u = [ov.uv[0], ov.uv[1], ov.uv[2], f32::from(ov.uv_set)];
                    state.u.mask_v = [ov.uv[3], ov.uv[4], ov.uv[5], 0.0];
                    state.u.mask_border = [
                        ov.mask_strength[0],
                        ov.mask_strength[1],
                        ov.mask_strength[2],
                        ov.darkness,
                    ];
                    state.u.mask_border_tint = [
                        ov.layer_strength[0],
                        ov.layer_strength[1],
                        ov.layer_strength[2],
                        ov.brightness,
                    ];
                }
            }
            NativeBlend::Mask {
                layer2,
                layer1_uv,
                layer2_uv,
                tint1,
                tint2,
                mask_texture,
                mask_channel,
            } => {
                state.blend_kind = 4;
                state.u.uv_xform = [1.0, 1.0, 0.0, 0.0];
                state.u.l0_u = [layer1_uv[0], layer1_uv[1], layer1_uv[2], 1.0];
                state.u.l0_v = [layer1_uv[3], layer1_uv[4], layer1_uv[5], 0.0];
                state.u.l1_u = [layer2_uv[0], layer2_uv[1], layer2_uv[2], 1.0];
                state.u.l1_v = [layer2_uv[3], layer2_uv[4], layer2_uv[5], 0.0];
                state.u.tint1 = [tint1[0], tint1[1], tint1[2], 0.0];
                state.u.tint2 = [tint2[0], tint2[1], tint2[2], 0.1];
                if let Some(v) = get_tex(*layer2, true) {
                    state.tex_layer1 = v;
                }
                if let Some(bm) = mat.blend_mask {
                    state.flags0 |= 2_147_483_648;
                    state.u.pbr_params[3] = f32::from(bm.channel);
                    state.u.mask_u = [bm.uv[0], bm.uv[1], bm.uv[2], 1.0];
                    state.u.mask_v = [bm.uv[3], bm.uv[4], bm.uv[5], 0.0];
                    match bm.softness {
                        NativeSoftness::Constant { value } => {
                            state.u.tint1[3] = 0.0;
                            state.u.tint2[3] = value;
                        }
                        NativeSoftness::MaskRed => {
                            state.u.tint1[3] = 1.0;
                        }
                        NativeSoftness::PaintAlpha => {
                            state.u.tint1[3] = 2.0;
                        }
                    }
                    if let Some(b) = bm.border {
                        state.flags1 |= 1_048_576;
                        state.u.mask_border = [b.offset, b.softness, b.strength, 0.0];
                        state.u.mask_border_tint = [b.tint[0], b.tint[1], b.tint[2], 0.0];
                    }
                    if let Some(v) = get_tex(bm.texture, false) {
                        state.tex_height0 = v;
                    }
                } else if let Some(mt) = mask_texture {
                    state.flags0 |= 2_147_483_648;
                    state.u.pbr_params[3] = f32::from(*mask_channel);
                    state.u.mask_u = [1.0, 0.0, 0.0, 1.0];
                    state.u.mask_v = [0.0, 1.0, 0.0, 0.0];
                    if let Some(v) = get_tex(*mt, false) {
                        state.tex_height0 = v;
                    }
                }
            }
            NativeBlend::Decal { texture, multiply } => {
                state.blend_kind = 5;
                if *multiply {
                    state.flags0 |= 32768;
                }
                if let Some(v) = get_tex(*texture, true) {
                    state.tex_layer1 = v;
                }
            }
        }
    }

    // Two-texture blend
    if let Some(tt) = mat.two_texture {
        state.flags0 |= 134_217_728;
        state.u.l0_u = [tt.primary_uv[0], tt.primary_uv[1], tt.primary_uv[2], 1.0];
        state.u.l0_v = [tt.primary_uv[3], tt.primary_uv[4], tt.primary_uv[5], 0.0];
        state.u.l1_u = [
            tt.secondary_uv[0],
            tt.secondary_uv[1],
            tt.secondary_uv[2],
            1.0,
        ];
        state.u.l1_v = [
            tt.secondary_uv[3],
            tt.secondary_uv[4],
            tt.secondary_uv[5],
            0.0,
        ];
        if let Some(rate) = tt.offset_rate {
            state.u.scroll_anim[0] = rate[0];
            state.u.scroll_anim[1] = rate[1];
        }
        if let Some(v) = get_tex(tt.texture, true) {
            state.tex_layer1 = v;
        }
    }
}

pub(super) fn apply_surface_and_water_features(
    mat: &NativeMaterial,
    state: &mut MaterialUploadState,
    get_tex: &mut dyn FnMut(usize, bool) -> Option<wgpu::TextureView>,
    get_vol: &mut dyn FnMut(usize) -> Option<wgpu::TextureView>,
) {
    // Detail texture (first active detail layer)
    if let Some(det) = mat.details.first() {
        state.flags0 |= 4_194_304;
        state.detail_mode = match det.mode {
            NativeDetailMode::Mod2x => 0,
            NativeDetailMode::Overlay => 1,
            NativeDetailMode::Normal => 2,
            NativeDetailMode::OverlayNormal => 3,
            NativeDetailMode::Environment => 4,
            NativeDetailMode::Lightmapped => 5,
        };
        if det.gamma22 {
            state.flags1 |= 2048;
        }
        if let Some(ci) = det.color
            && let Some(v) = get_tex(ci, false)
        {
            state.tex_detail_color = v;
            state.flags1 |= 4096;
        }
        if let Some(ni) = det.normal
            && let Some(v) = get_tex(ni, false)
        {
            state.tex_detail_normal = v;
            state.flags1 |= 8192;
        }
        if state.flags0 & 524_288 == 0
            && let Some(mi) = det.mask
            && let Some(v) = get_tex(mi, false)
        {
            state.tex_aux = v;
            state.flags1 |= 16384;
        }
        state.u.detail_u = [det.uv[0], det.uv[1], det.uv[2], f32::from(det.uv_set)];
        // `w` = `mask_uv_set` (968dc392 mapSurfaceResponse.ts:1087 `maskUvSet`).
        state.u.detail_v = [det.uv[3], det.uv[4], det.uv[5], f32::from(det.mask_uv_set)];
        state.u.detail_params = [
            det.strength,
            det.blend_factor,
            det.blend_to_full,
            f32::from(det.layer),
        ];
        state.u.detail_tint = [det.tint[0], det.tint[1], det.tint[2], 0.0];
    }

    // Self-illumination
    if let Some(si) = mat.self_illum {
        state.flags0 |= 8_388_608;
        if si.use_secondary_uv {
            state.flags1 |= 32768;
        }
        // Official csgo_complex `g_tSelfIllumMask ... SrgbRead(true)` (w9a_csgo_complex_vrf.vfx:426):
        // the mask is sRGB-decoded on sample. Dedicated binding 19 (`tex_self_illum`).
        if let Some(mi) = si.mask_texture
            && let Some(v) = get_tex(mi, true)
        {
            state.tex_self_illum = v;
        }
        state.u.self_illum_tint = [si.tint[0], si.tint[1], si.tint[2], si.brightness];
        state.u.self_illum_params = [
            si.albedo_factor,
            si.scale,
            si.scroll_speed[0],
            si.scroll_speed[1],
        ];
    }

    // Glass
    if let Some(gl) = mat.glass {
        if let Some(ti) = gl.tint
            && let Some(v) = get_tex(ti, true)
        {
            state.tex_layer1 = v;
        }
        state.u.glass_params = [
            gl.opacity_range[0],
            gl.opacity_range[1],
            gl.refract_min_roughness,
            1.0,
        ];
        state.u.glass_options = [
            gl.model_tint_amount,
            f32::from(gl.opaque_cubemap_refraction),
            f32::from(gl.fog_enabled),
            0.0,
        ];
    }

    // Interior Parallax Windows
    if let Some(px) = mat.parallax {
        state.flags0 |= 2_097_152;
        // 968dc392 tslMapParallax samples the mask from its own texture; `state.tex_base` stays the
        // outside (frame/wall) albedo. Binding the mask there shaded windows with the raw
        // mask channels as albedo (neon red for R-only masks). `state.tex_height2` is free here.
        if let Some(v) = get_tex(px.mask, false) {
            state.tex_height2 = v;
        }
        if let Some(v) = get_tex(px.layers[0].color, true) {
            state.tex_layer1 = v;
        }
        if let Some(v) = get_tex(px.layers[1].color, true) {
            state.tex_layer2 = v;
        }
        state.u.glass_params[3] = px.emissive_fresnel;
        state.u.parallax_l0 = [
            px.layers[0].offset,
            px.layers[0].refraction,
            px.layers[0].blur[0],
            px.layers[0].blur[1],
        ];
        state.u.parallax_l0_em = [
            px.layers[0].emissive[0],
            px.layers[0].emissive[1],
            px.layers[0].emissive[2],
            0.0,
        ];
        state.u.parallax_l1 = [
            px.layers[1].offset,
            px.layers[1].refraction,
            px.layers[1].blur[0],
            px.layers[1].blur[1],
        ];
        state.u.parallax_l1_em = [
            px.layers[1].emissive[0],
            px.layers[1].emissive[1],
            px.layers[1].emissive[2],
            0.0,
        ];
    }

    // Foliage & Transmissive
    if let Some(fol) = &mat.foliage {
        state.flags0 |= 33_554_432;
        if let Some(surf) = fol.surface {
            state.u.foliage_surface = [
                surf.normal_roughness[0],
                surf.normal_roughness[1],
                surf.normal_roughness[2],
                0.0,
            ];
            if let Some(vl) = surf.vertex_lighting {
                state.u.foliage_vlight = vl;
            }
        } else {
            state.u.foliage_surface = [1.0, 1.0, 1.0, 0.0];
        }
        if let Some(vi) = fol.noise_volume
            && let Some(v) = get_vol(vi)
        {
            state.tex_foliage_vol = v;
        }
        if let Some(wind) = fol.wind {
            match wind {
                NativeFoliageWind::Sway { sway, flutter } => {
                    state.flags1 |= 1;
                    state.u.foliage_wind0 = sway;
                    state.u.foliage_wind1 = flutter;
                }
                NativeFoliageWind::Noise {
                    layers,
                    use_env_wind,
                } => {
                    state.flags1 |= 2;
                    if use_env_wind {
                        state.flags1 |= 4;
                    }
                    state.u.foliage_wind0 = [
                        layers[0].scale[0],
                        layers[0].scale[1],
                        layers[0].scale[2],
                        layers[0].strength,
                    ];
                    state.u.foliage_wind1 = [
                        layers[0].speed[0],
                        layers[0].speed[1],
                        layers[0].speed[2],
                        layers[0].falloff,
                    ];
                    state.u.foliage_wind2 = [
                        layers[1].scale[0],
                        layers[1].scale[1],
                        layers[1].scale[2],
                        layers[1].strength,
                    ];
                    state.u.foliage_wind3 = [
                        layers[1].speed[0],
                        layers[1].speed[1],
                        layers[1].speed[2],
                        layers[1].falloff,
                    ];
                }
            }
        }
    }
    let trans = mat
        .transmissive
        .or_else(|| mat.foliage.as_ref().and_then(|f| f.transmissive));
    if let Some(tr) = trans {
        state.flags0 |= 67_108_864;
        if tr.use_albedo {
            state.flags1 |= 8;
        }
        if tr.disable_shadows {
            state.flags1 |= 16;
        }
        if let Some(ti) = tr.texture
            && let Some(v) = get_tex(ti, true)
        {
            state.tex_layer2 = v;
        }
    }

    // Wetness / Puddles
    if let Some(wet) = mat.wetness {
        state.flags0 |= 16_777_216;
        if wet.vertical_puddles {
            state.flags1 |= 65_536;
        }
        if let Some(wh) = wet.height
            && let Some(v) = get_tex(wh.texture, false)
        {
            state.tex_height0 = v;
            state.flags1 |= 131_072;
            state.u.wet_height_u = [wh.uv[0], wh.uv[1], wh.uv[2], f32::from(wh.uv_set)];
            state.u.wet_height_v = [
                wh.uv[3],
                wh.uv[4],
                wh.uv[5],
                if wet.adjust_height { 1.0 } else { 0.0 },
            ];
        }
        if let Some(v) = get_tex(wet.waves, false) {
            state.tex_wet_waves = v;
            // `g_tWetnessWaves` ripple normals are bound on dedicated binding 20 (flags1 bit 25).
            state.flags1 |= 33_554_432;
        }
        state.u.wet_darkening = [
            wet.darkening[0],
            wet.darkening[1],
            wet.darkening[2],
            wet.sediment_height,
        ];
        state.u.wet_sediment = [
            wet.sediment_tint[0],
            wet.sediment_tint[1],
            wet.sediment_tint[2],
            wet.sediment_opacity,
        ];
        state.u.wet_puddle = [
            wet.puddle_strength,
            wet.puddle_softness,
            wet.puddle_roughness,
            wet.sheen_strength,
        ];
        state.u.wet_rain = [
            wet.rain_strength,
            wet.ripple_strength,
            wet.edge_spread,
            wet.edge_strength,
        ];
        // `S_USE_NEW_BLENDING=1` blend wetness (`w10a_env_blend_vrf.vfx:567,1073,1085,1090`).
        state.u.wet_blend = [
            wet.puddle_height,
            wet.edge_softness,
            wet.horizontal_tolerance,
            wet.underlying_height_influence,
        ];
    }

    // Water (`csgo_water_fancy` / `csgo_water` flow)
    if let Some(wat) = &mat.water {
        if let Some(v) = get_tex(wat.waves, false) {
            state.tex_height0 = v;
        }
        if let Some(di) = wat.debris
            && let Some(v) = get_tex(di, true)
        {
            state.tex_base = v;
            state.flags1 |= 32;
            let (oil, wobble) = match wat.shader {
                NativeWaterShader::Fancy(f) => (f.debris_oilyness, f.debris_wobble),
                NativeWaterShader::Flow(_) => (0.0, 0.0),
            };
            let normal_strength = wat
                .foam_caustics
                .map_or(0.0, |fc| fc.debris_normal_strength);
            let [min, max] = wat.debris_range;
            state.u.water_debris = [wat.debris_scale, min, max, wat.debris_sharpness];
            let tint = wat.debris_tint;
            state.u.water_debris_tint = [tint[0], tint[1], tint[2], wat.debris_reflectance];
            state.u.water_debris_ext = [oil, wobble, normal_strength, 0.0];
        }
        state.u.water_column = [
            wat.depth,
            wat.max_depth,
            wat.fog_strength,
            wat.decay_strength,
        ];
        state.u.water_fog = [
            wat.fog_color[0],
            wat.fog_color[1],
            wat.fog_color[2],
            wat.fog_shadow_strength,
        ];
        state.u.water_decay = [
            wat.decay_color[0],
            wat.decay_color[1],
            wat.decay_color[2],
            wat.darkening,
        ];
        // csgo_water_fancy passes the VMAT direction directly to sin/cos.
        state.u.water_waves0 = [
            wat.wave_scale[0],
            wat.wave_scale[1],
            wat.direction,
            wat.speed,
        ];
        state.u.water_waves1 = [
            f32::from(wat.iterations),
            wat.sharpness,
            wat.normal_strength,
            wat.phase_offset,
        ];
        state.u.water_glint = [
            wat.reflectance,
            wat.fresnel_exponent,
            wat.specular_power,
            wat.refraction_limit.unwrap_or(1.0),
        ];
        state.u.water_rough = [wat.roughness[0], wat.roughness[1], 1.0, 1.0];

        match wat.shader {
            NativeWaterShader::Fancy(f) => {
                state.u.water_rough[2] = f.cube_intensity;
                state.u.water_rough[3] = f.environment_brightness;
                state.u.water_flow0 = [
                    wat.frequency_weights[0],
                    wat.frequency_weights[1],
                    wat.frequency_weights[2],
                    0.0,
                ];
                if f.triplanar_caustics {
                    state.flags1 |= 1024;
                }
                if let Some(ssr) = f.ssr
                    && let Some(blue_noise) = get_tex(ssr.blue_noise, false)
                {
                    state.tex_layer2 = blue_noise;
                    state.flags1 |= 256;
                    state.u.water_ssr = [
                        f32::from(ssr.steps),
                        ssr.step_size,
                        ssr.thickness,
                        ssr.brightness,
                    ];
                    state.u.water_ssr_ext = [
                        ssr.jitter,
                        ssr.boost_threshold,
                        ssr.boost,
                        f.reflection_distance_effect,
                    ];
                    state.u.water_flow0[3] = wat.plane_offset;
                }
            }
            NativeWaterShader::Flow(fl) => {
                state.flags0 |= 128;
                if let Some(v) = get_tex(fl.flow_map, false) {
                    state.tex_layer1 = v;
                }
                if let Some(v) = get_tex(fl.noise_map, false) {
                    state.tex_layer2 = v;
                }
                state.u.water_flow0 = [
                    fl.world_position_scale,
                    fl.world_uv_scale,
                    fl.normal_uv_scale,
                    fl.noise_uv_scale,
                ];
                state.u.water_flow1 = [
                    fl.time_scale,
                    fl.phase_interval,
                    fl.scroll_distance,
                    fl.lerp_exponent,
                ];
                state.u.water_flow2 = [
                    fl.noise_strength,
                    fl.bump_strength,
                    fl.refraction_amount,
                    fl.reflection_power,
                ];
                // Pack flow-water depth range, refraction tint, and directional reflection into
                // the fancy-only water slots so `shade_water` matches `968dc392:mapWaterShader.ts` 1:1.
                state.u.water_decay = [
                    fl.refraction_tint[0],
                    fl.refraction_tint[1],
                    fl.refraction_tint[2],
                    fl.clip_adjustment,
                ];
                state.u.water_waves0 = [fl.depth_start, fl.depth_end, fl.clip_adjustment, 0.0];
                let refl_dir_w = source_dir_to_world(fl.reflection_direction);
                state.u.water_waves1 = [refl_dir_w.x, refl_dir_w.y, refl_dir_w.z, 0.0];
                state.u.water_ssr = [
                    fl.reflection_color[0],
                    fl.reflection_color[1],
                    fl.reflection_color[2],
                    fl.reflection_power,
                ];
            }
        }
        if let Some(fc) = wat.foam_caustics {
            if let Some(fi) = fc.foam_texture
                && let Some(v) = get_tex(fi, false)
            {
                state.tex_height1 = v;
                state.flags1 |= 64;
                state.u.water_foam = [
                    fc.foam_color[0],
                    fc.foam_color[1],
                    fc.foam_color[2],
                    fc.foam_depth,
                ];
                state.u.water_foam_ext = [
                    fc.foam_scale,
                    fc.foam_range[0],
                    fc.foam_range[1],
                    fc.foam_wobble,
                ];
            }
            if let Some(dni) = fc.debris_normal_texture
                && let Some(v) = get_tex(dni, false)
            {
                state.tex_height2 = v;
                state.flags1 |= 4_194_304;
            }
            if fc.caustics_enabled && fc.caustics_strength > 0.0 {
                state.flags1 |= 128;
                state.u.water_caustic = [
                    fc.caustic_uv_scale,
                    fc.caustics_strength,
                    fc.caustic_sharpness,
                    fc.caustic_depth_falloff,
                ];
                super::material_borders::pack_caustics_ext(
                    fc.caustic_distortion,
                    fc.caustic_shadow_cutoff,
                    fc.caustics_tint,
                    &mut state.u,
                );
            }
        }
        if let Some(sf) = wat.skybox_fade {
            state.flags1 |= 512;
            let inv_x = 1.0 / (sf.max[0] - sf.min[0]).max(1e-3);
            let inv_y = 1.0 / (sf.max[1] - sf.min[1]).max(1e-3);
            state.u.water_fade = [sf.min[0], sf.min[1], inv_x, inv_y];
            // Store skybox fade range in `water_debris_ext.w` so `water_rough.w` (`env_brightness`) is never overwritten.
            state.u.water_debris_ext[3] = sf.range.max(1e-4);
        }
    }
}

/// Flag bit in `flags1` enabling per-pixel actor-probe lighting (968dc392 `hasPixelProbes`).
pub(super) const FLAG1_PIXEL_PROBES: u32 = 8_388_608;

/// Ports 968dc392 `mapSceneMaterials.ts` `hasPixelProbes`: foliage, transmissive and flipped
/// two-sided materials without a lightmap (but with baked vertex light) sample the 6-direction actor probes per pixel.
pub(super) fn has_pixel_probes(
    mat: &vibe_cs_source_assets::NativeMaterial,
    has_lightmap: bool,
    has_vertex_light: bool,
) -> bool {
    pixel_probe_gate(PixelProbeInputs {
        foliage: mat.foliage.is_some(),
        transmissive: mat.transmissive.is_some(),
        two_sided: mat.two_sided,
        dont_flip_backface_normals: mat.dont_flip_backface_normals,
        has_lightmap,
        vertex_light: has_vertex_light,
        blend: mat.blend.is_some(),
        water: mat.is_water || mat.water.is_some(),
        glass: mat.glass.is_some(),
    })
}

/// Material traits feeding the `hasPixelProbes` gate.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct PixelProbeInputs {
    pub foliage: bool,
    pub transmissive: bool,
    pub two_sided: bool,
    pub dont_flip_backface_normals: bool,
    pub has_lightmap: bool,
    /// Reference `batch.light !== null`: the baked per-vertex light term must exist.
    pub vertex_light: bool,
    pub blend: bool,
    pub water: bool,
    pub glass: bool,
}

pub(super) fn pixel_probe_gate(i: PixelProbeInputs) -> bool {
    (i.foliage || i.transmissive || (i.two_sided && !i.dont_flip_backface_normals))
        && !i.has_lightmap
        && i.vertex_light
        && !i.blend
        && !i.water
        && !i.glass
}

pub(super) fn resolve_draw_bucket(mat: &NativeMaterial) -> ExtendedDrawBucket {
    if mat.water.is_some() || mat.is_water {
        ExtendedDrawBucket::Water
    } else if mat
        .glass
        .is_some_and(|glass| !glass.opaque_cubemap_refraction)
    {
        ExtendedDrawBucket::Glass
    } else {
        match mat.alpha {
            NativeAlphaMode::Opaque => ExtendedDrawBucket::Standard(if mat.two_sided {
                DrawBucket::OpaqueDouble
            } else {
                DrawBucket::OpaqueFront
            }),
            NativeAlphaMode::Cutout => {
                if mat.foliage.is_some() || !mat.alpha_cutoffs.is_empty() {
                    if mat.two_sided {
                        ExtendedDrawBucket::CutoutA2CDouble
                    } else {
                        ExtendedDrawBucket::CutoutA2CFront
                    }
                } else if mat.two_sided {
                    ExtendedDrawBucket::Standard(DrawBucket::CutoutDouble)
                } else {
                    ExtendedDrawBucket::Standard(DrawBucket::CutoutFront)
                }
            }
            NativeAlphaMode::Blend => ExtendedDrawBucket::Standard(DrawBucket::Blend),
            NativeAlphaMode::Additive => ExtendedDrawBucket::Standard(DrawBucket::Additive),
            NativeAlphaMode::Multiply => ExtendedDrawBucket::Standard(DrawBucket::Multiply),
            NativeAlphaMode::Mod2x => ExtendedDrawBucket::Standard(DrawBucket::Mod2x),
        }
    }
}
