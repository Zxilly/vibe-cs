//! FSR upscaler configuration (`FsrMode`, `UpscalerMethod`) and render-resolution / MSAA policy.

use serde::{Deserialize, Serialize};

use super::types::RenderQuality;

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
            let w = ((output_w as f32 * scale).round() as u32).clamp(2, 2560);
            let h = ((output_h as f32 * scale).round() as u32).clamp(2, 1440);
            return (w, h);
        }
        let ratio = self.fsr_mode.ratio();
        let w = ((output_w as f32 / ratio).round() as u32).clamp(16, 2560);
        let h = ((output_h as f32 / ratio).round() as u32).clamp(16, 1440);
        (w, h)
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
}

#[cfg(test)]
mod tests {
    use super::{FsrMode, UpscalerMethod};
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
}
