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
}

impl FsrMode {
    /// Display / render upscale ratio (`1.0` when off).
    #[must_use]
    pub const fn ratio(self) -> f32 {
        match self {
            Self::Off => 1.0,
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
}

impl RenderQuality {
    /// True when the FSR 3 temporal accumulator drives the upscale.
    #[must_use]
    pub fn fsr3_temporal_active(&self) -> bool {
        self.fsr_mode != FsrMode::Off && self.upscaler_method == UpscalerMethod::Temporal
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

    /// MSAA sample count after FSR policy: temporal accumulation wants crisp 1x depth/color.
    #[must_use]
    pub fn effective_msaa_samples(&self) -> u32 {
        if self.fsr3_temporal_active() { 1 } else { self.msaa_samples }
    }
}
