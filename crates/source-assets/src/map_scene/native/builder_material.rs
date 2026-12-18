use super::super::shading::{Blend, OcclusionChannel};
use super::builder::SceneBuilder;
use super::convert::{
    channel_to_u8, convert_animation, convert_border, convert_facing, convert_foliage_wind,
    convert_layer_border, convert_layer_occlusion, convert_softness, convert_water_skybox_fade,
};
use super::material_effects_types::{
    NativeDetail, NativeFoliage, NativeFoliageSurface, NativeGlass, NativeMaterial, NativeParallax,
    NativeParallaxLayer,
};
use super::material_types::{
    NativeBlend, NativeBlendMask, NativeColorOverlay, NativeFancyWater, NativeFlowWater,
    NativeHeightLayer, NativeSurfaceLayer, NativeTwoTexture, NativeWater, NativeWaterShader,
    NativeWaterSsr,
};
use crate::{MapRenderBatch, material::WaterShader};

impl SceneBuilder {
    #[allow(
        clippy::too_many_lines,
        reason = "single cohesive conversion from parsed Source 2 material into NativeMaterial"
    )]
    pub(super) fn build_material(&mut self, batch: &MapRenderBatch) -> usize {
        let surface = &batch.surface;
        let response = &batch.response;

        let base_tex = surface
            .color_texture
            .as_deref()
            .and_then(|n| self.take_color(n));
        let tint_mask = surface.tint_mask.as_deref().and_then(|n| self.take_mask(n));

        let mut surface_layers = Vec::with_capacity(surface.surface_layers.len());
        for layer in &surface.surface_layers {
            let normal_roughness = layer
                .normal_roughness
                .as_deref()
                .and_then(|n| self.take_color(n));
            let occlusion = layer.occlusion.as_deref().and_then(|n| {
                if layer.occlusion_channel == OcclusionChannel::R {
                    self.take_color_or_mask(n)
                } else {
                    self.take_color(n)
                }
            });
            surface_layers.push(NativeSurfaceLayer {
                normal_roughness,
                normal_uv: layer.normal_uv,
                normal_uv_set: layer.normal_uv_set,
                occlusion,
                occlusion_channel: layer.occlusion_channel.into(),
                occlusion_uv: layer.occlusion_uv,
                occlusion_uv_set: layer.occlusion_uv_set,
            });
        }
        if !surface_layers
            .iter()
            .any(|layer| layer.normal_roughness.is_some() || layer.occlusion.is_some())
        {
            surface_layers.clear();
        }

        let normal_slot = |index: usize| {
            surface_layers.get(index).and_then(|layer| {
                Some((
                    layer.normal_roughness?,
                    layer.normal_uv,
                    layer.normal_uv_set,
                ))
            })
        };
        let ao_slot = |index: usize| {
            surface_layers.get(index).and_then(|layer| {
                Some((
                    layer.occlusion?,
                    layer.occlusion_uv,
                    layer.occlusion_uv_set,
                    layer.occlusion_channel.as_u8(),
                ))
            })
        };

        let normal0 = normal_slot(0);
        let normal1_full = normal_slot(1);
        let normal1 = normal1_full.map(|(idx, _, _)| idx);
        let normal1_uv = normal1_full.map(|(_, uv, set)| (uv, set));
        let normal2 = normal_slot(2);
        let ao0 = ao_slot(0);
        let ao1 = ao_slot(1);
        let ao2 = ao_slot(2);

        let mut blend_mask = None;
        let mut blend_color_overlay = None;
        let mut environment_ao = Vec::new();
        let blend = surface.blend.as_deref().and_then(|b| match b {
            Blend::Height {
                new_blending,
                color_tint,
                model_tint_amount,
                layers,
                overlay,
            } => {
                let mut out_layers = Vec::with_capacity(layers.len());
                for layer in layers {
                    let tex = self.take_color(&layer.texture)?;
                    let height = self.take_color_or_mask(&layer.height)?;
                    let occlusion = layer.params.occlusion.as_ref().map(convert_layer_occlusion);
                    if let Some(occ) = occlusion {
                        environment_ao.push(occ);
                    }
                    out_layers.push(NativeHeightLayer {
                        texture: tex,
                        height,
                        uv_set: layer.params.uv_set,
                        uv: layer.params.uv,
                        height_scale: layer.params.height_scale,
                        height_zero: layer.params.height_zero,
                        softness: layer.params.softness,
                        mask_with_height: layer.params.mask_with_height,
                        distance_softness: layer.params.distance_softness,
                        correct: layer.params.correct,
                        tinted: layer.params.tinted,
                        tint_mask: layer.params.tint_mask,
                        model_tint: layer.params.model_tint,
                        vertex_color_mode: layer.params.vertex_color_mode,
                        underlying: layer.params.underlying,
                        color_overlay: layer.params.color_overlay,
                        color_replace: layer.params.color_replace,
                        facing: layer.params.facing.map(convert_facing),
                        border_roughness: layer
                            .params
                            .border_roughness
                            .as_ref()
                            .map(convert_layer_border),
                        occlusion,
                    });
                }
                if let Some(ov) = overlay
                    && let Some(tex) = self.take_color(&ov.texture)
                {
                    blend_color_overlay = Some(NativeColorOverlay {
                        texture: tex,
                        uv_set: ov.params.uv_set,
                        uv: ov.params.uv,
                        layer_strength: ov.params.layer_strength,
                        mask_strength: ov.params.mask_strength,
                        darkness: ov.params.darkness,
                        brightness: ov.params.brightness,
                    });
                }
                Some(NativeBlend::Height {
                    new_blending: *new_blending,
                    color_tint: *color_tint,
                    model_tint_amount: *model_tint_amount,
                    layers: out_layers,
                })
            }
            Blend::Mask {
                layer2,
                layer1_uv,
                layer2_uv,
                tint1,
                tint2,
                mask,
            } => {
                let l2 = self.take_color(layer2)?;
                let (mask_texture, mask_channel) = match mask {
                    Some(m) => {
                        let tex = self.take_color_or_mask(&m.texture);
                        let ch = channel_to_u8(m.params.channel);
                        if let Some(mask_idx) = tex {
                            blend_mask = Some(NativeBlendMask {
                                texture: mask_idx,
                                channel: ch,
                                uv: m.params.uv,
                                softness: convert_softness(m.params.softness),
                                border: m.params.border.map(convert_border),
                            });
                        }
                        (tex, ch)
                    }
                    None => (None, 0),
                };
                Some(NativeBlend::Mask {
                    layer2: l2,
                    layer1_uv: *layer1_uv,
                    layer2_uv: *layer2_uv,
                    tint1: *tint1,
                    tint2: *tint2,
                    mask_texture,
                    mask_channel,
                })
            }
            Blend::Decal { texture, multiply } => Some(NativeBlend::Decal {
                texture: self.take_color(texture)?,
                multiply: *multiply,
            }),
        });

        let two_texture = surface.two_texture.as_ref().and_then(|tt| {
            Some(NativeTwoTexture {
                texture: self.take_color(&tt.texture)?,
                primary_uv: tt.primary_uv,
                secondary_uv: tt.secondary_uv,
                offset_rate: tt.offset_rate,
            })
        });

        let water = surface.water.as_deref().and_then(|w| {
            let waves = self.take_color(&w.waves)?;
            let shader = match &w.shader {
                WaterShader::Fancy(fancy) => NativeWaterShader::Fancy(NativeFancyWater {
                    waves_height_offset: fancy.waves_height_offset,
                    waves_normal_jitter: fancy.waves_normal_jitter,
                    reflection_distance_effect: fancy.reflection_distance_effect,
                    edge_shape_effect: fancy.edge_shape_effect,
                    edge_hardness: fancy.edge_hardness,
                    debris_wobble: fancy.debris_wobble,
                    debris_oilyness: fancy.debris_oilyness,
                    cube_intensity: fancy.cube_intensity,
                    environment_brightness: fancy.environment_brightness,
                    cube_roughness: fancy.cube_roughness,
                    triplanar_caustics: fancy.triplanar_caustics,
                    specular_normal_multiple: fancy.specular_normal_multiple,
                    specular_bloom_threshold: fancy.specular_bloom_threshold,
                    specular_bloom_strength: fancy.specular_bloom_strength,
                    ssr: fancy.ssr.and_then(|ssr| {
                        Some(NativeWaterSsr {
                            blue_noise: self.take_color(crate::material::WATER_BLUE_NOISE)?,
                            steps: ssr.steps,
                            step_size: ssr.step_size,
                            jitter: ssr.jitter,
                            thickness: ssr.thickness,
                            brightness: ssr.brightness,
                            boost_threshold: ssr.boost_threshold,
                            boost: ssr.boost,
                        })
                    }),
                }),
                WaterShader::Flow(flow) => NativeWaterShader::Flow(NativeFlowWater {
                    flow_map: self.take_color(&flow.flow_map)?,
                    noise_map: self.take_color(&flow.noise_map)?,
                    world_position_scale: flow.params.world_position_scale,
                    world_uv_scale: flow.params.world_uv_scale,
                    normal_uv_scale: flow.params.normal_uv_scale,
                    noise_uv_scale: flow.params.noise_uv_scale,
                    time_scale: flow.params.time_scale,
                    phase_interval: flow.params.phase_interval,
                    scroll_distance: flow.params.scroll_distance,
                    lerp_exponent: flow.params.lerp_exponent,
                    noise_strength: flow.params.noise_strength,
                    bump_strength: flow.params.bump_strength,
                    refraction_amount: flow.params.refraction_amount,
                    clip_adjustment: flow.params.clip_adjustment,
                    depth_start: flow.params.depth_start,
                    depth_end: flow.params.depth_end,
                    refraction_tint: flow.params.refraction_tint,
                    reflection_direction: flow.params.reflection_direction,
                    reflection_color: flow.params.reflection_color,
                    reflection_power: flow.params.reflection_power,
                }),
            };
            let debris = w.debris.as_deref().and_then(|d| self.take_color(d));
            let foam_caustics = response
                .effects
                .water_foam_caustics
                .as_ref()
                .map(|fc| self.convert_water_foam_caustics(fc));
            let p = &w.params;
            Some(NativeWater {
                waves,
                shader,
                debris,
                foam_caustics,
                refraction_limit: response.water_refraction_limit,
                depth: p.depth,
                plane_offset: p.plane_offset,
                glossiness: p.glossiness,
                max_depth: p.max_depth,
                fog_color: p.fog_color,
                fog_strength: p.fog_strength,
                decay_color: p.decay_color,
                decay_strength: p.decay_strength,
                fog_shadow_strength: p.fog_shadow_strength,
                darkening: p.darkening,
                wave_scale: p.wave_scale,
                direction: p.direction,
                speed: p.speed,
                iterations: p.iterations,
                frequency_weights: p.frequency_weights,
                phase_offset: p.phase_offset,
                sharpness: p.sharpness,
                normal_strength: p.normal_strength,
                roughness: p.roughness,
                debris_range: p.debris_range,
                debris_scale: p.debris_scale,
                debris_sharpness: p.debris_sharpness,
                debris_reflectance: p.debris_reflectance,
                debris_tint: p.debris_tint,
                reflectance: p.reflectance,
                fresnel_exponent: p.fresnel_exponent,
                specular_power: p.specular_power,
                skybox_fade: p.skybox_fade.map(convert_water_skybox_fade),
            })
        });

        let glass = response.glass.as_ref().map(|g| NativeGlass {
            tint: g.tint.as_deref().and_then(|n| self.take_color(n)),
            opacity_range: g.opacity_range,
            refract_min_roughness: g.refract_min_roughness,
            model_tint_amount: g.model_tint_amount,
            opaque_cubemap_refraction: g.opaque_cubemap_refraction,
            fog_enabled: g.fog_enabled,
        });

        let parallax = response.parallax.as_ref().and_then(|p| {
            let mask = self.take_color_or_mask(&p.mask)?;
            let l0 = NativeParallaxLayer {
                color: self.take_color(&p.layers[0].color)?,
                offset: p.layers[0].offset,
                refraction: p.layers[0].refraction,
                blur: p.layers[0].blur,
                emissive: p.layers[0].emissive,
            };
            let l1 = NativeParallaxLayer {
                color: self.take_color(&p.layers[1].color)?,
                offset: p.layers[1].offset,
                refraction: p.layers[1].refraction,
                blur: p.layers[1].blur,
                emissive: p.layers[1].emissive,
            };
            Some(NativeParallax {
                mask,
                layers: [l0, l1],
                emissive_fresnel: p.emissive_fresnel,
            })
        });

        let details = response
            .detail
            .iter()
            .filter_map(|d| {
                let color = d.color.as_deref().and_then(|n| self.take_color(n));
                let normal = d.normal.as_deref().and_then(|n| self.take_color(n));
                if color.is_none() && normal.is_none() {
                    return None;
                }
                let mask = d.mask.as_deref().and_then(|n| self.take_color_or_mask(n));
                Some(NativeDetail {
                    layer: d.layer,
                    color,
                    normal,
                    mask,
                    mode: d.mode.into(),
                    uv: d.uv,
                    uv_set: d.uv_set,
                    mask_uv_set: d.mask_uv_set,
                    strength: d.strength,
                    blend_factor: d.blend_factor,
                    blend_to_full: d.blend_to_full,
                    gamma22: d.gamma22,
                    tint: d.tint,
                })
            })
            .collect();

        let self_illum = response
            .effects
            .self_illum
            .as_ref()
            .map(|si| self.convert_self_illum(si));
        let transmissive = response
            .effects
            .transmissive
            .as_ref()
            .map(|tr| self.convert_transmissive(tr));

        let (alpha_cutoff, alpha_cutoffs) = self.resolve_cutoffs(base_tex, surface.alpha);

        let foliage = response.effects.foliage.as_ref().map(|f| {
            let noise_volume = f
                .noise_map
                .as_deref()
                .and_then(|n| self.take_foliage_volume(n));
            NativeFoliage {
                surface: f.surface.as_ref().map(|s| NativeFoliageSurface {
                    normal_roughness: s.normal_roughness,
                    vertex_lighting: s.vertex_lighting,
                }),
                noise_volume,
                wind: f.wind.as_ref().map(convert_foliage_wind),
                alpha_cutoffs: alpha_cutoffs.clone(),
                alpha_edge_strength: surface.alpha_edge_strength,
                transmissive,
            }
        });

        let wetness = surface
            .wetness
            .as_deref()
            .and_then(|w| self.convert_wetness(w));

        let metalness_texture = if response.metalness_texture {
            base_tex
        } else {
            None
        };

        let material = NativeMaterial {
            shader: surface.shader.clone(),
            texture: base_tex,
            tint: surface.tint,
            model_tint_amount: surface.model_tint_amount,
            tint_mask,
            normal0,
            normal1,
            normal1_uv,
            normal2,
            ao0,
            ao1,
            ao2,
            surface_layers,
            environment_ao,
            alpha: surface.alpha.into(),
            alpha_cutoff,
            alpha_cutoffs,
            alpha_edge_strength: surface.alpha_edge_strength,
            opacity: surface.opacity,
            two_sided: surface.two_sided,
            dont_flip_backface_normals: surface.dont_flip_backface_normals,
            no_shadow_cast: surface.no_shadow_cast,
            uv_scale: surface.uv_scale,
            uv_offset: surface.uv_offset,
            unlit: surface.unlit,
            is_water: water.is_some(),
            metalness: response.metalness,
            metalness_texture,
            reflectance: response.reflectance.unwrap_or(0.04),
            specular: response.specular,
            ambient_occlusion_scale: response.ambient_occlusion_scale,
            blend,
            blend_mask,
            blend_color_overlay,
            two_texture,
            scroll: surface.scroll,
            animation: surface.animation.map(convert_animation),
            water,
            glass,
            parallax,
            details,
            self_illum,
            foliage,
            transmissive,
            wetness,
        };

        if let Some(idx) = self.materials.iter().position(|known| *known == material) {
            idx
        } else {
            let idx = self.materials.len();
            self.materials.push(material);
            idx
        }
    }
}
