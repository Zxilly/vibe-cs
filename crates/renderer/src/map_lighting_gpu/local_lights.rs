use vibe_cs_source_assets::{
    NativeAtmosphere, NativeBackdrop, NativeLocalLight, NativeLocalLightKind, NativeWetWeather,
};

use crate::camera::{source_dir_to_world, source_to_world};

use super::{GpuLocalLight, LightingUniforms, ibl::IblMeta, lighting::CachedLocalLight};

pub(super) fn upload_local_lights_and_cookies(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    lights: &[NativeLocalLight],
) -> (Vec<CachedLocalLight>, wgpu::TextureView) {
    const COOKIE_EDGE: u32 = 32;
    let mut cookie_layers: Vec<Vec<u8>> = Vec::new();
    let mut cached = Vec::with_capacity(lights.len());

    for lt in lights {
        let cookie_layer = if matches!(
            lt.kind,
            NativeLocalLightKind::Barn | NativeLocalLightKind::Rect
        ) && let Some(cookie) = &lt.cookie_texture
            && cookie.width > 0
            && cookie.height > 0
            && cookie.rgba8.len() >= (cookie.width * cookie.height * 4) as usize
        {
            cookie_layers.push(resample_rgba8_to_square(
                &cookie.rgba8,
                cookie.width,
                cookie.height,
                COOKIE_EDGE,
            ));
            cookie_layers.len() as i32
        } else {
            0
        };

        let shape = lt.shape_size;
        let barn = lt.kind == NativeLocalLightKind::Barn;
        let near = if barn && shape.inverse_near > 0.0 {
            1.0 / shape.inverse_near
        } else {
            0.0
        };
        let range = lt.range.max(1e-3);
        let shear_x = shape.shear[0] / range;
        let shear_y = shape.shear[1] / range;
        let near_dist = near * (1.0 + shear_x * shear_x + shear_y * shear_y).sqrt();
        let color_scale = if lt.kind == NativeLocalLightKind::Spot || (barn && near == 0.0) {
            1.0
        } else {
            (100.0 + near_dist).powi(2)
        };

        let (angle_bias, angle_scale) = if !barn && shape.outer_angle < 180.0 {
            let outer = shape.outer_angle.to_radians().cos();
            let inner = shape
                .inner_angle
                .min((shape.outer_angle - 0.001).max(0.0))
                .to_radians()
                .cos();
            let min_delta = if lt.kind == NativeLocalLightKind::Spot {
                0.01
            } else {
                1e-7
            };
            let scale = 1.0 / (inner - outer).max(min_delta);
            (-outer * scale, scale)
        } else {
            (1.0, 0.0)
        };

        let depth_scale = range * shape.inverse_near;
        let near_skirt = if barn && shape.skirt_near > 0.0 {
            (1.0 + shape.skirt_near * depth_scale) / ((1.0 + depth_scale) * shape.skirt_near)
        } else {
            0.0
        };
        let far_skirt = if shape.skirt > 0.0 {
            (1.0 + if barn {
                (1.0 - shape.skirt) * depth_scale
            } else {
                0.0
            }) / shape.skirt
        } else {
            0.0
        };
        let gates = i32::from(lt.render_diffuse)
            | (i32::from(lt.render_specular) << 1)
            | (cookie_layer << 2);

        let pos_w = source_to_world(lt.position);
        let dir_w = source_dir_to_world(lt.direction);
        let right_w = source_dir_to_world(lt.right);
        let up_w = source_dir_to_world(lt.up);

        let kind_f = match lt.kind {
            NativeLocalLightKind::Barn => 0.0,
            NativeLocalLightKind::Omni => 1.0,
            NativeLocalLightKind::Rect => 2.0,
            NativeLocalLightKind::Spot => 3.0,
        };

        let (illum_p0, illum_p1, illum_p2, has_illum, center_world, radius) =
            if let Some(planes) = lt.illumination {
                let mut center = [0.0f32; 3];
                let mut r2 = 0.0f32;
                for [x, y, z, w] in planes {
                    let ext2 = 1.0 / (x * x + y * y + z * z).max(1e-10);
                    center[0] -= x * w * ext2;
                    center[1] -= y * w * ext2;
                    center[2] -= z * w * ext2;
                    r2 += ext2;
                }
                let p0 = [planes[0][0], planes[0][2], -planes[0][1], planes[0][3]];
                let p1 = [planes[1][0], planes[1][2], -planes[1][1], planes[1][3]];
                let p2 = [planes[2][0], planes[2][2], -planes[2][1], planes[2][3]];
                (p0, p1, p2, 1.0, source_to_world(center), r2.sqrt())
            } else {
                let scale = 1.0 + range * shape.inverse_near;
                let r = if barn {
                    let rx = shape.width * 0.5 * scale + shape.shear[0].abs();
                    let ry = shape.height * 0.5 * scale + shape.shear[1].abs();
                    (range * range + rx * rx + ry * ry).sqrt()
                } else {
                    range
                };
                ([0.0; 4], [0.0; 4], [0.0; 4], 0.0, pos_w, r)
            };

        let packed = GpuLocalLight {
            pos_range: [pos_w.x, pos_w.y, pos_w.z, range],
            color_shadow: [
                lt.color[0] * color_scale,
                lt.color[1] * color_scale,
                lt.color[2] * color_scale,
                lt.baked_shadow_index.map_or(-1.0, f32::from),
            ],
            dir_kind: [dir_w.x, dir_w.y, dir_w.z, kind_f],
            right_half_w: [right_w.x, right_w.y, right_w.z, shape.width * 0.5],
            up_half_h: [up_w.x, up_w.y, up_w.z, shape.height * 0.5],
            proj_seg: [near, shear_x, shear_y, shape.angle_segment_half_length],
            soft_skirts: [
                1.0 - shape.soft_x,
                1.0 - shape.soft_y,
                far_skirt,
                near_skirt,
            ],
            cone_rough: [angle_bias, angle_scale, shape.roundness, lt.min_roughness],
            illum_p0,
            illum_p1,
            illum_p2,
            falloff_gates: [lt.falloff[0], lt.falloff[1], lt.falloff[2], gates as f32],
            weight_pad: [1.0, has_illum, 0.0, 0.0],
        };

        cached.push(CachedLocalLight {
            packed,
            center_world,
            radius,
            position_world: pos_w,
            range,
            distance_fade: lt.distance_fade,
            priority: lt.priority.unwrap_or(0),
        });
    }

    let layer_count = cookie_layers.len().max(1) as u32;
    let cookie_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map-local-light-cookies"),
        size: wgpu::Extent3d {
            width: COOKIE_EDGE,
            height: COOKIE_EDGE,
            depth_or_array_layers: layer_count,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    });

    if cookie_layers.is_empty() {
        let white = vec![255u8; (COOKIE_EDGE * COOKIE_EDGE * 4) as usize];
        queue.write_texture(
            cookie_tex.as_image_copy(),
            &white,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(COOKIE_EDGE * 4),
                rows_per_image: Some(COOKIE_EDGE),
            },
            wgpu::Extent3d {
                width: COOKIE_EDGE,
                height: COOKIE_EDGE,
                depth_or_array_layers: 1,
            },
        );
    } else {
        for (layer, bytes) in cookie_layers.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &cookie_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: layer as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(COOKIE_EDGE * 4),
                    rows_per_image: Some(COOKIE_EDGE),
                },
                wgpu::Extent3d {
                    width: COOKIE_EDGE,
                    height: COOKIE_EDGE,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    let cookies_view = cookie_tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    (cached, cookies_view)
}

fn resample_rgba8_to_square(src: &[u8], w: u32, h: u32, dst_edge: u32) -> Vec<u8> {
    if w == dst_edge && h == dst_edge {
        return src[..(dst_edge * dst_edge * 4) as usize].to_vec();
    }
    let mut out = vec![255u8; (dst_edge * dst_edge * 4) as usize];
    for y in 0..dst_edge {
        let sy = ((y as f32 + 0.5) * h as f32 / dst_edge as f32)
            .floor()
            .clamp(0.0, (h - 1) as f32) as u32;
        for x in 0..dst_edge {
            let sx = ((x as f32 + 0.5) * w as f32 / dst_edge as f32)
                .floor()
                .clamp(0.0, (w - 1) as f32) as u32;
            let si = ((sy * w + sx) * 4) as usize;
            let di = ((y * dst_edge + x) * 4) as usize;
            out[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_lighting_uniforms(
    ibl: &IblMeta,
    has_brdf_lut: bool,
    local_light_count: usize,
    fog: &NativeAtmosphere,
    fog_backdrop: Option<&NativeBackdrop>,
    has_fog_cube: bool,
    world_scale: f32,
    world_origin_y: f32,
    wet_weather: Option<&NativeWetWeather>,
) -> LightingUniforms {
    let pack_height = |h: Option<[f32; 3]>| -> [f32; 3] {
        let Some([h_start, h_end, h_exp]) = h else {
            return [0.0, 0.0, 0.0];
        };
        let span = h_end - h_start;
        if span.abs() < 1e-5 || h_exp <= 0.0 {
            return [0.0, 0.0, 0.0];
        }
        // Matches CS2 / `968dc392:mapSceneObjects.ts::buildFogUniforms`:
        // `(end - altitude) / (end - start)` -> 1 at/below `h_start`, 0 at/above `h_end`.
        [h_end / span, -1.0 / span, h_exp]
    };

    let (grad_fog, grad_h, grad_col) =
        match fog.gradient.filter(|g| g.enabled && g.max_opacity > 0.0) {
            Some(g) => {
                let span = (g.end - g.start).max(1e-3);
                let h = pack_height(g.height);
                (
                    [
                        -g.start / span,
                        1.0 / span,
                        g.max_opacity,
                        g.exponent.max(1e-4),
                    ],
                    [h[0], h[1], h[2], world_scale],
                    [g.color[0], g.color[1], g.color[2], world_origin_y],
                )
            }
            None => (
                [0.0; 4],
                [0.0, 0.0, 0.0, world_scale],
                [0.0, 0.0, 0.0, world_origin_y],
            ),
        };

    let (cube_fog, cube_h) = match fog.cubemap.filter(|c| c.enabled && c.max_opacity > 0.0) {
        Some(c) => {
            let span = (c.end - c.start).max(1e-3);
            let h = pack_height(c.height);
            (
                [
                    -c.start / span,
                    1.0 / span,
                    c.exponent.max(1e-4),
                    c.max_opacity,
                ],
                [h[0], h[1], h[2], c.lod],
            )
        }
        None => ([0.0; 4], [0.0; 4]),
    };

    let (fog_intensity, fog_max_lod, fog_r0, fog_r1, fog_r2) = if let Some(bd) = fog_backdrop {
        let turns = bd.shader.map_or(0.0, |s| s[0]);
        let angle = bd.yaw.to_radians() - turns * std::f32::consts::TAU;
        let (s, c) = angle.sin_cos();
        (
            bd.intensity,
            (bd.levels.len().saturating_sub(1)) as f32,
            [c, 0.0, -s, 0.0],
            [-s, 0.0, -c, 0.0],
            [0.0, 1.0, 0.0, 0.0],
        )
    } else {
        (
            [1.0; 3],
            0.0,
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, -1.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
        )
    };

    let (wet_vec, wet_dir) = match wet_weather {
        Some(w) => (
            [w.coverage, w.drying, w.rain, w.ripples],
            w.direction.to_radians(),
        ),
        None => ([0.0; 4], 0.0),
    };

    LightingUniforms {
        ibl_origin_cell: [ibl.origin[0], ibl.origin[1], ibl.origin[2], ibl.cell_size],
        ibl_grid_meta: [
            ibl.dims[0] as f32,
            ibl.dims[1] as f32,
            ibl.dims[2] as f32,
            ibl.columns as f32,
        ],
        ibl_flags: [
            if ibl.has_ibl { 1.0 } else { 0.0 },
            ibl.max_mip,
            if has_brdf_lut { 1.0 } else { 0.0 },
            local_light_count as f32,
        ],
        grad_fog,
        grad_fog_height: grad_h,
        grad_fog_color: grad_col,
        cube_fog,
        cube_fog_height: cube_h,
        cube_fog_intensity: [
            fog_intensity[0],
            fog_intensity[1],
            fog_intensity[2],
            fog_max_lod,
        ],
        fog_cube_r0: fog_r0,
        fog_cube_r1: fog_r1,
        fog_cube_r2: fog_r2,
        wet_weather: wet_vec,
        wet_extra: [wet_dir, if has_fog_cube { 1.0 } else { 0.0 }, 0.0, 0.0],
        // Zero view-projection => every fragment takes the evaluate-all path until the first
        // `update_local_lights` builds the cluster grid.
        cluster_view_proj: [[0.0; 4]; 4],
        cluster_params: [
            super::light_clusters::CLUSTER_NEAR,
            super::light_clusters::cluster_depth_scale(),
            0.0,
            0.0,
        ],
    }
}
