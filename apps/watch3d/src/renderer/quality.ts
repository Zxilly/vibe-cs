import type { DirectionalLightShadow } from 'three/webgpu';
import type { RenderQuality } from '../types/sandbox';

// Layers 1 and 2 are reserved for the XR eyes. Desktop team masks use 5 and 6.
export const MAP_SHADOW_LAYER = 3;
export const TRANSLUCENT_LAYER = 4;
export const ACTOR_SHADOW_LAYER = 7;

export const DEFAULT_QUALITY: RenderQuality = 'high';

export const TIERS = {
  low:    { minDpr: 0,    dpr: 1,    pixels: 1920 * 1080, shadow: 1024, anisotropy: 2,  samples: 0 },
  medium: { minDpr: 0,    dpr: 1.25, pixels: 2560 * 1440, shadow: 2048, anisotropy: 4,  samples: 0 },
  high:   { minDpr: 1.25, dpr: 1.75, pixels: 3200 * 1800, shadow: 3072, anisotropy: 8,  samples: 4 },
  ultra:  { minDpr: 1.75, dpr: 2.5,  pixels: 3840 * 2160, shadow: 4096, anisotropy: 16, samples: 4 },
} satisfies Record<RenderQuality, Record<string, number>>;

const MOBILE = {
  low:    { dpr: 1,    pixels: 1280 * 720,  shadow: 1024 },
  medium: { dpr: 1.25, pixels: 1440 * 810,  shadow: 1024 },
  high:   { dpr: 1.5,  pixels: 1600 * 900,  shadow: 1536 },
  ultra:  { dpr: 2,    pixels: 1920 * 1080, shadow: 2048 },
} satisfies Record<RenderQuality, Record<string, number>>;

// Supersampling also improves shading and alpha-tested edges where MSAA cannot.
// Apply the area budget after the DPR floor so large windows stay bounded.
export function renderResolution(
  quality: RenderQuality, width: number, height: number, devicePixelRatio: number, mobile: boolean,
) {
  const tier = mobile ? MOBILE[quality] : TIERS[quality];
  return Math.min(
    Math.max(devicePixelRatio, TIERS[quality].minDpr),
    tier.dpr,
    Math.sqrt(tier.pixels / (width * height)),
    (mobile ? 4096 : 8192) / Math.max(width, height),
  );
}

export function sceneSamples(quality: RenderQuality, hasWater: boolean, mobile: boolean) {
  return hasWater || mobile ? 0 : TIERS[quality].samples;
}

export function configureShadow(shadow: DirectionalLightShadow, quality: RenderQuality, mobile: boolean) {
  const size = (mobile ? MOBILE : TIERS)[quality].shadow;
  const changed = shadow.mapSize.x !== size || shadow.mapSize.y !== size;
  if (changed) {
    // ShadowNode resizes its existing render target on the next shadow pass.
    shadow.mapSize.setScalar(size);
    shadow.needsUpdate = true;
  }
  const { left, right, near, far } = shadow.camera;
  const texel = (right - left) / size;
  shadow.normalBias = texel;
  shadow.bias = -0.5 * texel / (far - near);
  return changed;
}
