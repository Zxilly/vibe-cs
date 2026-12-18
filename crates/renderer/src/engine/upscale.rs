//! FSR upscaler configuration (`FsrMode`, `UpscalerMethod`) and render-resolution / MSAA policy.

use serde::{Deserialize, Serialize};

use super::types::RenderQuality;

/// Maximum single-axis viewport dimension in physical pixels (supports 4K and 32:9 ultrawide).
pub(super) const MAX_VIEWPORT_EXTENT: u32 = 4096;
/// Maximum total viewport pixel budget (exact 4K 16:9: `3840 * 2160`).
pub(super) const MAX_VIEWPORT_PIXELS: u64 = 3840 * 2160;

/// Uniformly clamps `(width, height)` into `[min_dim, MAX_VIEWPORT_EXTENT]` and the 4K pixel
/// budget [`MAX_VIEWPORT_PIXELS`] while preserving the viewport's exact aspect ratio.
#[must_use]
pub(super) fn clamp_viewport_dims(width: u32, height: u32, min_dim: u32) -> (u32, u32) {
    let min_d = min_dim.clamp(1, MAX_VIEWPORT_EXTENT);
    let base_w = width.max(min_d);
    let base_h = height.max(min_d);
    let w = f64::from(base_w);
    let h = f64::from(base_h);
    let extent_scale = f64::from(MAX_VIEWPORT_EXTENT) / w.max(h);
    let pixel_scale = (MAX_VIEWPORT_PIXELS as f64 / (w * h)).sqrt();
    let scale = 1.0_f64.min(extent_scale).min(pixel_scale);
    if scale >= 1.0 {
        return (base_w, base_h);
    }
    let scaled_w = ((w * scale).round() as u32).clamp(min_d, MAX_VIEWPORT_EXTENT);
    let scaled_h = ((h * scale).round() as u32).clamp(min_d, MAX_VIEWPORT_EXTENT);
    (scaled_w, scaled_h)
}

/// AMD FSR quality preset (display / render ratio).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FsrMode {
    #[default]
    Off,
    UltraQuality,
    Quality,
    Balanced,
    Performance,
    /// Native-resolution anti-aliasing (`1.0x`): NVIDIA DLAA / AMD FSR Native AA.
    #[serde(rename = "native-aa")]
    NativeAA,
}

impl FsrMode {
    /// Display / render upscale ratio (`1.0` when off).
    #[must_use]
    pub const fn ratio(self) -> f32 {
        match self {
            Self::Off | Self::NativeAA => 1.0,
            Self::UltraQuality => 1.3,
            Self::Quality => 1.5,
            Self::Balanced => 1.7,
            Self::Performance => 2.0,
        }
    }
}

/// Upscaler algorithm used when [`FsrMode`] is not `Off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpscalerMethod {
    /// FSR 3 temporal super resolution (jitter + motion vectors + history accumulation).
    #[default]
    Temporal,
    /// FSR 1 spatial EASU + RCAS.
    Spatial,
    /// NVIDIA DLSS 4 Super Resolution (NGX). Falls back to FSR 3.1, then FSR 1, when unavailable.
    Dlss,
}

impl RenderQuality {
    /// True when NVIDIA DLSS 4 Super Resolution will execute for the current settings.
    #[must_use]
    pub fn dlss_active(&self) -> bool {
        self.fsr_mode != FsrMode::Off
            && self.upscaler_method == UpscalerMethod::Dlss
            && crate::upscaler_vk::dlss_available()
    }

    /// True when a temporal upscaler (DLSS 4 or FSR 3.1) drives the upscale: enables jitter,
    /// negative mip bias, MSAA 1x and the motion / reactive pre-pass.
    #[must_use]
    pub fn temporal_upscaler_active(&self) -> bool {
        self.fsr_mode != FsrMode::Off
            && match self.upscaler_method {
                UpscalerMethod::Dlss => {
                    crate::upscaler_vk::dlss_available() || crate::upscaler_vk::fsr3_available()
                }
                UpscalerMethod::Temporal => crate::upscaler_vk::fsr3_available(),
                UpscalerMethod::Spatial => false,
            }
    }

    /// True when the official AMD FSR 3.1 temporal pass runs (either selected directly or as the
    /// fallback when `UpscalerMethod::Dlss` is requested on non-DLSS hardware).
    #[must_use]
    pub fn fsr3_temporal_active(&self) -> bool {
        self.temporal_upscaler_active()
            && !self.dlss_active()
            && crate::upscaler_vk::fsr3_available()
    }

    /// Effective display / render ratio for the current settings.
    #[must_use]
    pub fn upscale_ratio(&self) -> f32 {
        if self.fsr_mode == FsrMode::Off {
            1.0 / self.resolution_scale.clamp(0.5, 1.5)
        } else {
            self.fsr_mode.ratio()
        }
    }

    /// Render resolution for a given output size. FSR modes override `resolution_scale`.
    #[must_use]
    pub fn render_dims(&self, output_w: u32, output_h: u32) -> (u32, u32) {
        if self.fsr_mode == FsrMode::Off {
            let scale = self.resolution_scale.clamp(0.5, 1.5);
            let w = (output_w as f32 * scale).round().max(0.0) as u32;
            let h = (output_h as f32 * scale).round().max(0.0) as u32;
            return clamp_viewport_dims(w, h, 2);
        }
        let ratio = self.fsr_mode.ratio();
        let w = (output_w as f32 / ratio).round().max(0.0) as u32;
        let h = (output_h as f32 / ratio).round().max(0.0) as u32;
        clamp_viewport_dims(w, h, 16)
    }

    /// Negative texture LOD bias for temporal upscalers (FSR 3 / DLSS):
    /// `-log2(output_w / render_w) - 1.0`, clamped to `[-4.0, 0.0]`; `0.0` when temporal upscaling is off.
    #[must_use]
    pub fn temporal_mip_bias(&self, output_w: u32, render_w: u32) -> f32 {
        if !self.temporal_upscaler_active() || output_w == 0 || render_w == 0 {
            return 0.0;
        }
        let ratio = output_w as f32 / render_w as f32;
        (-ratio.log2() - 1.0).clamp(-4.0, 0.0)
    }

    /// MSAA sample count after FSR policy: temporal accumulation wants crisp 1x depth/color.
    #[must_use]
    pub fn effective_msaa_samples(&self) -> u32 {
        if self.temporal_upscaler_active() {
            1
        } else {
            self.msaa_samples
        }
    }

    /// CMAA2 runs after the tonemap only when enabled, at 1x MSAA and with no temporal upscaler
    /// (official CS2 `ApplyCMAA2` on the non-DLSS/FSR path).
    #[must_use]
    pub fn cmaa2_active(&self) -> bool {
        self.cmaa2_enabled && self.effective_msaa_samples() <= 1 && !self.temporal_upscaler_active()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FsrMode, MAX_VIEWPORT_EXTENT, MAX_VIEWPORT_PIXELS, UpscalerMethod, clamp_viewport_dims,
    };
    use crate::engine::types::RenderQuality;

    #[test]
    fn temporal_mip_bias_is_zero_when_native_and_negative_when_temporal() {
        let mut q = RenderQuality {
            fsr_mode: FsrMode::Off,
            ..RenderQuality::default()
        };
        assert_eq!(
            q.temporal_mip_bias(1920, 1920),
            0.0,
            "native rendering must not bias textures"
        );
        assert_eq!(
            q.temporal_mip_bias(1920, 960),
            0.0,
            "fsr off keeps zero bias even with resolution_scale"
        );

        q.upscaler_method = UpscalerMethod::Spatial;
        q.fsr_mode = FsrMode::Performance;
        assert_eq!(
            q.temporal_mip_bias(1920, 960),
            0.0,
            "spatial FSR1 is not temporal"
        );

        q.upscaler_method = UpscalerMethod::Temporal;
        for (mode, render_w) in [
            (FsrMode::UltraQuality, 1477_u32),
            (FsrMode::Quality, 1280),
            (FsrMode::Balanced, 1129),
            (FsrMode::Performance, 960),
        ] {
            q.fsr_mode = mode;
            let expected = (-(1920.0_f32 / render_w as f32).log2() - 1.0).clamp(-4.0, 0.0);
            let got = q.temporal_mip_bias(1920, render_w);
            assert!(
                (got - expected).abs() < 1e-6,
                "{mode:?}: {got} vs {expected}"
            );
            assert!((-4.0..-1.0).contains(&got), "{mode:?}: {got}");
        }
        q.fsr_mode = FsrMode::Performance;
        assert!((q.temporal_mip_bias(1920, 960) + 2.0).abs() < 1e-6);
        assert_eq!(q.temporal_mip_bias(3840, 16), -4.0, "clamped to -4");
    }

    #[test]
    fn native_aa_and_dlss_method_policy() {
        assert_eq!(FsrMode::NativeAA.ratio(), 1.0);
        let q = RenderQuality {
            fsr_mode: FsrMode::NativeAA,
            upscaler_method: UpscalerMethod::Dlss,
            ..RenderQuality::default()
        };
        assert_eq!(
            q.render_dims(1280, 720),
            (1280, 720),
            "DLAA / native AA renders at output resolution"
        );
        assert_eq!(
            q.temporal_upscaler_active(),
            crate::upscaler_vk::dlss_available() || crate::upscaler_vk::fsr3_available(),
            "Dlss activates when DLSS 4 or FSR 3.1 fallback is available"
        );
        let spatial = RenderQuality {
            upscaler_method: UpscalerMethod::Spatial,
            ..q
        };
        assert!(!spatial.temporal_upscaler_active());
        assert_eq!(
            serde_json::to_string(&FsrMode::NativeAA).ok().as_deref(),
            Some("\"native-aa\"")
        );
        assert_eq!(
            serde_json::to_string(&UpscalerMethod::Dlss).ok().as_deref(),
            Some("\"dlss\"")
        );
    }

    #[test]
    fn clamp_viewport_dims_supports_4k_ultrawide_and_preserves_aspect_ratio() {
        assert_eq!(clamp_viewport_dims(1920, 1080, 2), (1920, 1080));
        assert_eq!(clamp_viewport_dims(3440, 1440, 2), (3440, 1440));
        assert_eq!(clamp_viewport_dims(3840, 2160, 2), (3840, 2160));
        assert_eq!(clamp_viewport_dims(2160, 3840, 2), (2160, 3840));
        assert_eq!(clamp_viewport_dims(0, 1, 2), (2, 2));
        assert_eq!(clamp_viewport_dims(8, 12, 16), (16, 16));

        // 5K (16:9) scales uniformly to exact 4K without aspect distortion.
        assert_eq!(clamp_viewport_dims(5120, 2880, 2), (3840, 2160));
        // 32:9 DQHD scales uniformly to max single-axis extent while preserving 32:9.
        assert_eq!(clamp_viewport_dims(5120, 1440, 2), (4096, 1152));

        let (sw, sh) = clamp_viewport_dims(6016, 3384, 2);
        assert!(sw <= MAX_VIEWPORT_EXTENT && sh <= MAX_VIEWPORT_EXTENT);
        assert!(
            u64::from(sw) * u64::from(sh) <= MAX_VIEWPORT_PIXELS + u64::from(sw) + u64::from(sh)
        );
        let in_aspect = 6016.0_f64 / 3384.0;
        let out_aspect = f64::from(sw) / f64::from(sh);
        assert!(
            (in_aspect - out_aspect).abs() < 0.01,
            "{in_aspect} vs {out_aspect}"
        );
    }

    #[test]
    fn render_dims_scales_to_4k_and_preserves_ultrawide_supersampling() {
        let dlaa = RenderQuality {
            fsr_mode: FsrMode::NativeAA,
            upscaler_method: UpscalerMethod::Dlss,
            ..RenderQuality::default()
        };
        assert_eq!(dlaa.render_dims(3840, 2160), (3840, 2160));

        let quality = RenderQuality {
            fsr_mode: FsrMode::Quality,
            upscaler_method: UpscalerMethod::Dlss,
            ..RenderQuality::default()
        };
        assert_eq!(quality.render_dims(3840, 2160), (2560, 1440));

        let supersampled = RenderQuality {
            fsr_mode: FsrMode::Off,
            resolution_scale: 1.25,
            ..RenderQuality::default()
        };
        let (rw, rh) = supersampled.render_dims(3440, 1440);
        assert_eq!(rw, 4096);
        let orig_aspect = 3440.0_f64 / 1440.0;
        let render_aspect = f64::from(rw) / f64::from(rh);
        assert!(
            (orig_aspect - render_aspect).abs() < 0.01,
            "supersampled ultrawide must keep aspect ratio: {rw}x{rh}"
        );
    }
}
