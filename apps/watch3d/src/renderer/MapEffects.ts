import { DataTexture, LinearFilter, MathUtils, RGBAFormat, Texture, Vector3, Vector4 } from 'three/webgpu';
import { texture, uniform, uniformArray } from 'three/tsl';
import { CLOUD_LIFT } from '../cstv/smokeInteractions.ts';
import type { MapLighting, SandboxFrame, Vec3Tuple } from '../types/sandbox';

export interface Water {
  waveScale: [number, number]; direction: number; speed: number;
  phaseOffset: number; normalStrength: number; sharpness: number; iterations: number;
  frequencyWeights: Vec3Tuple; reflectance: number; fresnelExponent: number;
  maxDepth: number; fogColor: Vec3Tuple; fogStrength: number;
  decayColor: Vec3Tuple; decayStrength: number; specularPower: number; roughness: [number, number];
}

const FALLBACK_DIR = (() => {
  const tex = new DataTexture(new Uint8Array([128, 128, 255, 255]), 1, 1, RGBAFormat);
  tex.minFilter = tex.magFilter = LinearFilter;
  tex.flipY = false;
  tex.needsUpdate = true;
  return tex;
})();

export const MAX_SMOKE_SHADOWS = 8;

export class MapEffects {
  sky: DataTexture | null = null;
  hasWater = false;
  readonly uWaterTime = uniform(0);
  readonly uWaterScale = uniform(0.005);
  readonly uWaterCam = uniform(new Vector4(0.04, 180, 0, 0));
  readonly uSun = uniform(new Vector3(0, 0, 1));
  readonly uSunColor = uniform(new Vector3(1, 1, 1));
  readonly uSkyColor = uniform(new Vector3(0.5, 0.6, 0.7));
  readonly uSmokeCount = uniform(0);
  readonly uDirectionTex = texture(FALLBACK_DIR);
  private readonly clouds = Array.from({ length: MAX_SMOKE_SHADOWS }, () => new Vector4());
  private readonly metadata = Array.from({ length: MAX_SMOKE_SHADOWS }, () => new Vector4());
  readonly uSmokeCloud = uniformArray(this.clouds, 'vec4' as const);
  readonly uSmokeMeta = uniformArray(this.metadata, 'vec4' as const);

  setDirectionMap(tex: Texture | null) {
    this.uDirectionTex.value = tex ?? FALLBACK_DIR;
  }

  setLighting(light: MapLighting) {
    this.uSun.value.fromArray(light.sunDirection).normalize();
    this.uSunColor.value.fromArray(light.sunColor).multiplyScalar(light.sunIntensity);
    this.uSkyColor.value.fromArray(light.skyColor);
  }

  pushFrame(frame: SandboxFrame | null) {
    this.uSmokeCount.value = frame ? Math.min(frame.smokes.length, MAX_SMOKE_SHADOWS) : 0;
    if (!frame) return;
    for (let i = 0; i < this.uSmokeCount.value; i++) {
      const { position: p, radius, opacity, blasts } = frame.smokes[i];
      this.clouds[i].set(p.x, p.y, p.z + radius * CLOUD_LIFT, radius);
      // Approximate smoke_shadow_project.wgsl at the cloud centre. Bullets
      // affect view rays only. Keep this work out of the map fragment shader.
      let keep = 1;
      if (blasts) {
        for (const { offset, flash, recovery } of blasts) {
          const d = Math.hypot(offset.x, offset.y, offset.z);
          keep = Math.min(keep, MathUtils.smoothstep(d + flash, 200, 240) + recovery);
        }
      }
      this.metadata[i].x = opacity * (0.02 + 0.98 * keep);
    }
  }
}
