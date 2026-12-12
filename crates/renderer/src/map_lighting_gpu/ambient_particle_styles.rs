use std::collections::HashMap;

use serde::Deserialize;

// 鈹€鈹€ Ambient Map Particle Emitters (`GpuAmbientParticles`, 1:1 with 968dc392:mapAmbientEffects.ts) 鈹€鈹€

pub(super) const VPCF_MARKER: &str = "#vpcf1=";
pub(super) const AMBIENT_MASK_EDGE: u32 = 64;
pub(super) const AMBIENT_MASK_HEX_LEN: usize = 4096;
pub(super) const AMBIENT_MAX_MASK_LAYERS: usize = 255;
pub(super) const AMBIENT_MASK_NIBBLE_TO_BYTE: u8 = 17;
pub(super) const AMBIENT_MAX_CONTROL_POINTS: usize = 64;
pub(super) const AMBIENT_RAIN_VOLUME_INITIAL: f32 = 64.0;
pub(super) const AMBIENT_RAIN_VOLUME_LIFE: [f32; 2] = [0.25, 0.5];
pub(super) const AMBIENT_DRAG_MULTIPLIER: f32 = 8.0;
pub(super) const AMBIENT_MIN_LIFE: f32 = 0.06;
pub(super) const AMBIENT_MIN_RADIUS: f32 = 0.035;
pub(super) const AMBIENT_RAIN_DENSITY_GAIN_CAP: f32 = 3.0;
pub(super) const AMBIENT_SAND_DENSITY_GAIN_CAP: f32 = 1.7;
pub(super) const AMBIENT_RAIN_ALPHA_THRESHOLD: f32 = 0.02;
pub(super) const AMBIENT_MIN_ACTIVE_FRACTION: f32 = 0.005;
pub(super) const AMBIENT_NOISE_SEED_STRIDE: f32 = 4096.0;
pub(super) const AMBIENT_ENVELOPE_BASE_PADDING: f32 = 20.0;
pub(super) const AMBIENT_ENVELOPE_RADIUS_SCALE: f32 = 1.65;
pub(super) const AMBIENT_ENVELOPE_WIND_SCALE: f32 = 0.4;
pub(super) const AMBIENT_SEED_JITTER: f32 = 0.85;

/// Ambient particle style IDs matching `particleModes` in `968dc392:mapAmbientEffects.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AmbientParticleStyle {
    Rain = 0,
    Ripple = 1,
    Foam = 2,
    Spray = 3,
    Steam = 4,
    Smoke = 5,
    Dust = 6,
    Sand = 7,
    Leaf = 8,
    Spark = 9,
    Insect = 10,
}

impl AmbientParticleStyle {
    #[inline]
    pub(super) const fn mode_f32(self) -> f32 {
        (self as u32) as f32
    }

    #[inline]
    pub(super) const fn profile(self) -> AmbientParticleProfile {
        match self {
            Self::Rain => AmbientParticleProfile {
                limit: 64,
                count: 7,
                extent: [10.0, 4.0, 3.0],
                velocity: [0.0, 0.0, -130.0],
                gravity: [0.0, 0.0, -220.0],
                radius: [0.17, 0.34],
                life: [0.35, 0.6],
                color: [0.72, 0.84, 0.96],
                opacity: 0.25,
                distance: 570.0,
                growth: [1.0, 1.0],
                trail: Some([0.055, 38.0]),
            },
            Self::Ripple => AmbientParticleProfile {
                limit: 12,
                count: 5,
                extent: [12.0, 10.0, 0.0],
                velocity: [0.0, 0.0, 0.0],
                gravity: [0.0, 0.0, 0.0],
                radius: [2.0, 4.0],
                life: [0.4, 0.7],
                color: [0.76, 0.85, 0.92],
                opacity: 0.24,
                distance: 460.0,
                growth: [0.15, 2.6],
                trail: None,
            },
            Self::Foam => AmbientParticleProfile {
                limit: 20,
                count: 14,
                extent: [15.0, 11.0, 0.0],
                velocity: [13.0, 5.0, 0.0],
                gravity: [0.0, 0.0, 0.0],
                radius: [7.0, 11.0],
                life: [0.6, 1.0],
                color: [0.82, 0.89, 0.94],
                opacity: 0.32,
                distance: 850.0,
                growth: [0.65, 1.7],
                trail: None,
            },
            Self::Spray => AmbientParticleProfile {
                limit: 24,
                count: 20,
                extent: [11.0, 12.0, 6.0],
                velocity: [22.0, 7.0, 26.0],
                gravity: [0.0, 0.0, -88.0],
                radius: [1.4, 3.5],
                life: [0.45, 0.85],
                color: [0.81, 0.90, 0.93],
                opacity: 0.49,
                distance: 850.0,
                growth: [1.0, 0.7],
                trail: None,
            },
            Self::Steam => AmbientParticleProfile {
                limit: 16,
                count: 8,
                extent: [5.0, 5.0, 4.0],
                velocity: [0.0, 0.0, 15.0],
                gravity: [0.0, 0.0, 7.0],
                radius: [7.0, 14.0],
                life: [1.7, 2.8],
                color: [0.72, 0.75, 0.77],
                opacity: 0.19,
                distance: 950.0,
                growth: [0.55, 1.8],
                trail: None,
            },
            Self::Smoke => AmbientParticleProfile {
                limit: 14,
                count: 8,
                extent: [7.0, 7.0, 6.0],
                velocity: [4.0, 2.0, 19.0],
                gravity: [0.0, 0.0, 4.0],
                radius: [9.0, 17.0],
                life: [2.8, 4.2],
                color: [0.52, 0.49, 0.46],
                opacity: 0.22,
                distance: 1150.0,
                growth: [0.55, 2.2],
                trail: None,
            },
            Self::Dust => AmbientParticleProfile {
                limit: 32,
                count: 14,
                extent: [42.0, 42.0, 15.0],
                velocity: [4.0, 3.0, -0.5],
                gravity: [0.0, 0.0, 0.0],
                radius: [0.35, 0.75],
                life: [2.8, 5.4],
                color: [0.86, 0.78, 0.61],
                opacity: 0.36,
                distance: 600.0,
                growth: [0.8, 1.0],
                trail: None,
            },
            Self::Sand => AmbientParticleProfile {
                limit: 5,
                count: 5,
                extent: [64.0, 64.0, 16.0],
                velocity: [8.0, 2.0, 0.4],
                gravity: [0.0, 0.0, 0.0],
                radius: [12.0, 30.0],
                life: [3.8, 5.4],
                color: [0.66, 0.54, 0.36],
                opacity: 0.15,
                distance: 1000.0,
                growth: [0.8, 1.6],
                trail: None,
            },
            Self::Leaf => AmbientParticleProfile {
                limit: 16,
                count: 7,
                extent: [19.0, 19.0, 12.0],
                velocity: [7.0, 3.0, -7.0],
                gravity: [0.0, 0.0, -3.0],
                radius: [1.0, 2.3],
                life: [2.0, 3.8],
                color: [0.86, 0.74, 0.49],
                opacity: 0.6,
                distance: 730.0,
                growth: [1.0, 1.0],
                trail: None,
            },
            Self::Spark => AmbientParticleProfile {
                limit: 16,
                count: 7,
                extent: [3.0, 3.0, 3.0],
                velocity: [18.0, 12.0, 36.0],
                gravity: [0.0, 0.0, -80.0],
                radius: [0.28, 1.15],
                life: [0.24, 0.66],
                color: [1.0, 0.64, 0.28],
                opacity: 0.74,
                distance: 810.0,
                growth: [1.0, 0.65],
                trail: Some([0.022, 14.0]),
            },
            Self::Insect => AmbientParticleProfile {
                limit: 8,
                count: 5,
                extent: [18.0, 18.0, 14.0],
                velocity: [2.0, 3.0, 0.0],
                gravity: [0.0, 0.0, 0.0],
                radius: [0.45, 0.95],
                life: [2.4, 4.5],
                color: [0.75, 0.69, 0.46],
                opacity: 0.68,
                distance: 490.0,
                growth: [1.0, 1.0],
                trail: None,
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct AmbientParticleProfile {
    pub(super) limit: usize,
    pub(super) count: usize,
    pub(super) extent: [f32; 3],
    pub(super) velocity: [f32; 3],
    pub(super) gravity: [f32; 3],
    pub(super) radius: [f32; 2],
    pub(super) life: [f32; 2],
    pub(super) color: [f32; 3],
    pub(super) opacity: f32,
    pub(super) distance: f32,
    pub(super) growth: [f32; 2],
    pub(super) trail: Option<[f32; 2]>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "shape", rename_all = "lowercase")]
pub(super) enum VpcfSpawn {
    Box { bounds: [[f32; 3]; 2] },
    Sphere { radius: [f32; 2], bias: [f32; 3], hemisphere: [f32; 3] },
    Ring { radius: [f32; 2] },
    Snapshot,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct VpcfSnapshotPoint {
    pub(super) position: [f32; 3],
    pub(super) color: [f32; 3],
    pub(super) radius: f32,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct VpcfControlPoint {
    pub(super) value: [f32; 3],
    #[serde(default)]
    pub(super) angles: Option<[f32; 3]>,
    #[serde(default)]
    pub(super) parent: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct VpcfControlScalar {
    pub(super) point: usize,
    pub(super) component: usize,
    #[serde(default)]
    pub(super) remap: Option<[[f32; 2]; 2]>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct VpcfNoise {
    pub(super) output: [f32; 2],
    pub(super) scale: f32,
    pub(super) offset: f32,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct VpcfVisibility {
    pub(super) distance: [f32; 2],
    pub(super) alpha: [f32; 2],
    pub(super) radius: [f32; 2],
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VpcfTrail {
    pub(super) duration: Option<[f32; 2]>,
    pub(super) length_scale: f32,
    pub(super) max_length: f32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VpcfLayer {
    pub(super) style: AmbientParticleStyle,
    #[serde(default)]
    pub(super) texture: Option<String>,
    #[serde(default)]
    pub(super) sheet: Option<VpcfSheet>,
    #[serde(default)]
    pub(super) spawn: Option<VpcfSpawn>,
    #[serde(default)]
    pub(super) offset: Option<[[f32; 3]; 2]>,
    #[serde(default)]
    pub(super) local_offset: bool,
    #[serde(default)]
    pub(super) radius: Option<[f32; 2]>,
    #[serde(default)]
    pub(super) radius_scale: Option<[f32; 2]>,
    #[serde(default)]
    pub(super) color: Option<[[f32; 4]; 2]>,
    #[serde(default)]
    pub(super) alpha: Option<[f32; 2]>,
    #[serde(default)]
    pub(super) life: Option<[f32; 2]>,
    #[serde(default)]
    pub(super) rate: Option<f32>,
    #[serde(default)]
    pub(super) noise: Option<VpcfNoise>,
    #[serde(default)]
    pub(super) initial: Option<f32>,
    #[serde(default)]
    pub(super) max_particles: Option<f32>,
    #[serde(default)]
    pub(super) velocity: Option<[[f32; 3]; 2]>,
    #[serde(default)]
    pub(super) gravity: Option<[f32; 3]>,
    #[serde(default)]
    pub(super) drag: Option<f32>,
    #[serde(default)]
    pub(super) draw_distance: Option<f32>,
    #[serde(default)]
    pub(super) visibility: Option<VpcfVisibility>,
    #[serde(default)]
    pub(super) trail: Option<VpcfTrail>,
    #[serde(default)]
    pub(super) spawn_control_point: Option<usize>,
    #[serde(default)]
    pub(super) visibility_control_point: Option<usize>,
    #[serde(default)]
    pub(super) radius_control: Option<VpcfControlScalar>,
    #[serde(default)]
    pub(super) alpha_control: Option<VpcfControlScalar>,
    #[serde(default)]
    pub(super) color_control: Option<usize>,
    #[serde(default)]
    pub(super) color_scale: Option<[f32; 3]>,
    #[serde(default)]
    pub(super) additive: bool,
    #[serde(default)]
    pub(super) secondary: bool,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VpcfSheet {
    pub(super) animation_rate: f32,
    pub(super) center_y: f32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VpcfGlow {
    pub(super) radius: [f32; 2],
    pub(super) alpha: f32,
    pub(super) color: [f32; 3],
    pub(super) renderers: Vec<VpcfGlowRenderer>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VpcfGlowRenderer {
    pub(super) texture: String,
    pub(super) effects_bloom: bool,
    pub(super) radius_scale: f32,
    pub(super) alpha_scale: f32,
    pub(super) self_illum: f32,
    pub(super) overbright: f32,
    pub(super) feathering_max_distance: f32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VpcfPlayback {
    pub(super) layers: Vec<VpcfLayer>,
    #[serde(default)]
    pub(super) glow: Option<VpcfGlow>,
    #[serde(default)]
    pub(super) snapshot: Option<Vec<VpcfSnapshotPoint>>,
    #[serde(default)]
    pub(super) masks: Option<HashMap<String, String>>,
    #[serde(default)]
    pub(super) control_points: Option<HashMap<usize, VpcfControlPoint>>,
}
