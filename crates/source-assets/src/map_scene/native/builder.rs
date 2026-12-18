use std::collections::HashMap;

use super::super::cluster;
use super::assemble::Memberships;
use super::convert::{
    convert_sky_effect_address, convert_sky_effect_blend, convert_sky_effect_fade,
    convert_sky_effect_feather, coverage_cutoffs, resolve_batch_tints,
};
use super::material_effects_types::{
    NativeBatch, NativeBatchSection, NativeFoliageVolume, NativeMaterial, NativeSelfIllum,
    NativeTransmissive, NativeWetHeight, NativeWetness,
};
use super::material_types::{Encoding, NativeMip, NativeTexture, NativeWaterFoamCaustics};
use super::scene_types::{
    LightmapImage, NativeSkyEffectLayer, NativeSkyEffectMask, NativeSkyEffectParams,
    NativeSkyEffects, Textures,
};
use crate::{
    AlphaMode, BatchLight, MapRenderBatch,
    map_render::{
        DrawMembership,
        sky::effects::{SkyEffectLayer, SkyEffectMask, SkyEffectsBundle},
    },
    material::{SelfIllumParams, TransmissiveParams, WaterFoamCausticsParams, Wetness},
};
// ── Scene builder ───────────────────────────────────────────────────────────────────────

pub(super) struct SceneBuilder {
    source: Textures,
    pub(super) textures: Vec<NativeTexture>,
    pub(super) foliage_volumes: Vec<NativeFoliageVolume>,
    color_indices: HashMap<String, usize>,
    mask_indices: HashMap<String, usize>,
    volume_indices: HashMap<String, usize>,
    alpha_cutoffs: HashMap<(usize, u32), Vec<f32>>,
    pub(super) materials: Vec<NativeMaterial>,
    pub(super) memberships: Memberships,
}

impl SceneBuilder {
    pub(super) fn new(source: Textures) -> Self {
        Self {
            source,
            textures: Vec::new(),
            foliage_volumes: Vec::new(),
            color_indices: HashMap::new(),
            mask_indices: HashMap::new(),
            volume_indices: HashMap::new(),
            alpha_cutoffs: HashMap::new(),
            materials: Vec::new(),
            memberships: Memberships::default(),
        }
    }

    pub(super) fn take_color(&mut self, name: &str) -> Option<usize> {
        if let Some(&idx) = self.color_indices.get(name) {
            return Some(idx);
        }
        let chain = self.source.colors.remove(name)?;
        let idx = self.textures.len();
        self.textures.push(NativeTexture {
            linear: chain.linear,
            encoding: Encoding::of_vtex(chain.encoding),
            mips: chain
                .mips
                .into_iter()
                .map(|m| NativeMip {
                    width: m.width,
                    height: m.height,
                    data: m.data,
                })
                .collect(),
        });
        self.color_indices.insert(name.to_owned(), idx);
        Some(idx)
    }

    pub(super) fn take_mask(&mut self, name: &str) -> Option<usize> {
        if let Some(&idx) = self.mask_indices.get(name) {
            return Some(idx);
        }
        let mips = self.source.masks.remove(name)?;
        let idx = self.textures.len();
        self.textures.push(NativeTexture {
            linear: false,
            encoding: Encoding::R8,
            mips: mips
                .into_iter()
                .map(|m| NativeMip {
                    width: m.width,
                    height: m.height,
                    data: m.data,
                })
                .collect(),
        });
        self.mask_indices.insert(name.to_owned(), idx);
        Some(idx)
    }

    pub(super) fn take_color_or_mask(&mut self, name: &str) -> Option<usize> {
        self.take_color(name).or_else(|| self.take_mask(name))
    }

    pub(super) fn take_foliage_volume(&mut self, name: &str) -> Option<usize> {
        if let Some(&idx) = self.volume_indices.get(name) {
            return Some(idx);
        }
        let (dimensions, data) = self.source.volumes.remove(name)?;
        let idx = self.foliage_volumes.len();
        self.foliage_volumes
            .push(NativeFoliageVolume { dimensions, data });
        self.volume_indices.insert(name.to_owned(), idx);
        Some(idx)
    }

    pub(super) fn push_lightmap_image(&mut self, img: LightmapImage) -> usize {
        let idx = self.textures.len();
        self.textures.push(NativeTexture {
            linear: false,
            encoding: img.encoding,
            mips: vec![NativeMip {
                width: img.level.width,
                height: img.level.height,
                data: img.level.data,
            }],
        });
        idx
    }

    pub(super) fn resolve_cutoffs(
        &mut self,
        texture: Option<usize>,
        alpha: AlphaMode,
    ) -> (f32, Vec<f32>) {
        match alpha {
            AlphaMode::Cutout { reference } => {
                let cutoffs = texture.map_or_else(Vec::new, |idx| {
                    self.alpha_cutoffs
                        .entry((idx, reference.to_bits()))
                        .or_insert_with(|| coverage_cutoffs(&self.textures[idx], reference))
                        .clone()
                });
                (reference, cutoffs)
            }
            _ => (0.5, Vec::new()),
        }
    }

    pub(super) fn convert_self_illum(&mut self, si: &SelfIllumParams<String>) -> NativeSelfIllum {
        NativeSelfIllum {
            mask_texture: si
                .mask_texture
                .as_deref()
                .and_then(|n| self.take_color_or_mask(n)),
            tint: si.tint,
            brightness: si.brightness,
            scale: si.scale,
            albedo_factor: si.albedo_factor,
            scroll_speed: si.scroll_speed,
            use_secondary_uv: si.use_secondary_uv,
        }
    }

    pub(super) fn convert_transmissive(
        &mut self,
        tr: &TransmissiveParams<String>,
    ) -> NativeTransmissive {
        NativeTransmissive {
            texture: tr.texture.as_deref().and_then(|n| self.take_color(n)),
            use_albedo: tr.use_albedo,
            disable_shadows: tr.disable_shadows,
        }
    }

    pub(super) fn convert_water_foam_caustics(
        &mut self,
        fc: &WaterFoamCausticsParams<String>,
    ) -> NativeWaterFoamCaustics {
        NativeWaterFoamCaustics {
            foam_texture: fc.foam_texture.as_deref().and_then(|n| self.take_color(n)),
            debris_normal_texture: fc
                .debris_normal_texture
                .as_deref()
                .and_then(|n| self.take_color(n)),
            caustics_enabled: fc.caustics_enabled,
            caustics_strength: fc.caustics_strength,
            foam_scale: fc.foam_scale,
            foam_depth: fc.foam_depth,
            foam_range: fc.foam_range,
            foam_wobble: fc.foam_wobble,
            foam_color: fc.foam_color,
            debris_normal_strength: fc.debris_normal_strength,
            caustic_uv_scale: fc.caustic_uv_scale,
            caustic_distortion: fc.caustic_distortion,
            caustic_sharpness: fc.caustic_sharpness,
            caustic_depth_falloff: fc.caustic_depth_falloff,
            caustic_shadow_cutoff: fc.caustic_shadow_cutoff,
            caustics_tint: fc.caustics_tint,
        }
    }

    pub(super) fn convert_wetness(&mut self, w: &Wetness<String>) -> Option<NativeWetness> {
        let waves = self.take_color(&w.waves)?;
        let height = match &w.height {
            Some(h) => Some(NativeWetHeight {
                texture: self.take_color(&h.texture)?,
                uv: h.uv,
                uv_set: h.uv_set,
                scale: h.scale,
                zero: h.zero,
            }),
            None => None,
        };
        let p = &w.params;
        Some(NativeWetness {
            waves,
            height,
            darkening: p.darkening,
            sediment_tint: p.sediment_tint,
            sediment_opacity: p.sediment_opacity,
            sediment_height: p.sediment_height,
            puddle_height: p.puddle_height,
            puddle_strength: p.puddle_strength,
            puddle_softness: p.puddle_softness,
            puddle_roughness: p.puddle_roughness,
            edge_strength: p.edge_strength,
            edge_spread: p.edge_spread,
            edge_softness: p.edge_softness,
            sheen_strength: p.sheen_strength,
            horizontal_tolerance: p.horizontal_tolerance,
            underlying_height_influence: p.underlying_height_influence,
            rain_strength: p.rain_strength,
            ripple_strength: p.ripple_strength,
            vertical_puddles: p.vertical_puddles,
            adjust_height: p.adjust_height,
        })
    }

    pub(super) fn convert_batch(
        &mut self,
        batch: MapRenderBatch,
        lm_scale: [f32; 2],
        world: bool,
        draws: &[DrawMembership],
    ) -> NativeBatch {
        let mat_idx = self.build_material(&batch);
        let tints = resolve_batch_tints(&batch);
        let overlay = batch.overlay || batch.surface.overlay;
        let partition = world
            && !overlay
            && batch.surface.water.is_none()
            && matches!(
                batch.surface.alpha,
                AlphaMode::Opaque | AlphaMode::Cutout { .. }
            );

        let visibility_runs = self.memberships.runs(draws, &batch.triangles);

        let (lightmap_uvs, vlight, has_lightmap, has_vertex_light) = match batch.light {
            BatchLight::Lightmap { coordinates, light } => {
                let uvs = coordinates
                    .into_iter()
                    .map(|[u, v]| {
                        [
                            (f32::from(u) / 65_535.0) * lm_scale[0],
                            (f32::from(v) / 65_535.0) * lm_scale[1],
                        ]
                    })
                    .collect();
                let has_vl = !light.is_empty();
                (uvs, light, true, has_vl)
            }
            BatchLight::Vertex(light) => (Vec::new(), light, false, true),
            BatchLight::None => (Vec::new(), Vec::new(), false, false),
        };

        let mut indices = Vec::with_capacity(batch.triangles.len() * 3);
        for [a, b, c] in batch.triangles {
            indices.push(a);
            indices.push(b);
            indices.push(c);
        }

        let sections = if partition {
            cluster::sections(&batch.positions, &indices)
                .into_iter()
                .map(|s| NativeBatchSection {
                    index_count: s.index_count,
                    min: s.min,
                    max: s.max,
                })
                .collect()
        } else {
            Vec::new()
        };

        NativeBatch {
            material: mat_idx,
            overlay,
            order: batch.overlay_order,
            distance_fade: batch.distance_fade,
            positions: batch.positions,
            normals: batch.normals,
            tangents: batch.tangents,
            uvs: batch.uvs,
            uvs2: batch.uvs2,
            lightmap_uvs,
            tints,
            vlight,
            paint: batch.paint,
            colors: batch.colors,
            indices,
            sections,
            visibility_runs,
            has_lightmap,
            has_vertex_light,
        }
    }

    pub(super) fn convert_sky_effects(&mut self, bundle: SkyEffectsBundle) -> NativeSkyEffects {
        let layers = bundle
            .layers
            .into_iter()
            .map(|layer| self.convert_sky_effect_layer(layer))
            .collect();
        NativeSkyEffects { layers }
    }

    fn convert_sky_effect_layer(&mut self, layer: SkyEffectLayer) -> NativeSkyEffectLayer {
        let p = layer.params;
        let color_texture = self.take_color_or_mask(&p.color_texture);
        let masks = p.masks.each_ref().map(|m| self.convert_sky_effect_mask(m));
        let tint_mask = p
            .tint_mask
            .as_deref()
            .and_then(|n| self.take_color_or_mask(n));
        let mut indices = Vec::with_capacity(layer.triangles.len() * 3);
        for [a, b, c] in layer.triangles {
            indices.push(a);
            indices.push(b);
            indices.push(c);
        }
        NativeSkyEffectLayer {
            material: layer.material,
            positions: layer.positions,
            normals: layer.normals,
            uvs: layer.uvs,
            tints: layer.tints,
            indices,
            render_order: layer.render_order,
            params: NativeSkyEffectParams {
                color_texture,
                masks,
                tint_mask,
                address: p.address.map(convert_sky_effect_address),
                color_scroll: p.color_scroll,
                color_boost: p.color_boost,
                color_tint: p.color_tint,
                opacity_scale: p.opacity_scale,
                fresnel: convert_sky_effect_fade(&p.fresnel),
                fresnel_exponent: p.fresnel_exponent,
                fade: convert_sky_effect_fade(&p.fade),
                fade_distance: p.fade_distance,
                fog_enabled: p.fog_enabled,
                blend: convert_sky_effect_blend(p.blend),
                two_sided: p.two_sided,
                flip_backface_normals: p.flip_backface_normals,
                depth_test: p.depth_test,
                depth_feather: p.depth_feather.as_ref().map(convert_sky_effect_feather),
            },
        }
    }

    fn convert_sky_effect_mask(&mut self, mask: &SkyEffectMask) -> NativeSkyEffectMask {
        NativeSkyEffectMask {
            texture: mask
                .texture
                .as_deref()
                .and_then(|n| self.take_color_or_mask(n)),
            pan_speed: mask.pan_speed,
            scale: mask.scale,
        }
    }
}
