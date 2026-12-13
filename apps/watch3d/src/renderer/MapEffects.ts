import { DataTexture, FloatType, RGBAFormat, Texture, Vector3, Vector4 } from 'three/webgpu';
import { texture, uniform } from 'three/tsl';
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
  tex.flipY = false;
  tex.needsUpdate = true;
  return tex;
})();

function smokeBuffer(count: number) {
  const tex = new DataTexture(new Float32Array(count * 8), 2, count, RGBAFormat, FloatType);
  tex.needsUpdate = true;
  return tex;
}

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
  readonly uHasDirection = uniform(0);
  readonly uDirectionTex = texture(FALLBACK_DIR);
  smokeData: DataTexture = smokeBuffer(1);
  readonly uSmokeTex = texture(this.smokeData);

  setDirectionMap(tex: Texture | null) {
    if (tex) {
      this.uDirectionTex.value = tex;
      this.uHasDirection.value = 1;
    } else {
      this.uDirectionTex.value = FALLBACK_DIR;
      this.uHasDirection.value = 0;
    }
  }

  setLighting(light: MapLighting) {
    this.uSun.value.fromArray(light.sunDirection).normalize();
    this.uSunColor.value.fromArray(light.sunColor).multiplyScalar(light.sunIntensity);
    this.uSkyColor.value.fromArray(light.skyColor);
  }

  pushFrame(frame: SandboxFrame | null) {
    const smokes = frame?.smokes ?? [];
    this.uSmokeCount.value = Math.min(smokes.length, 16);
    if (!smokes.length) return;
    if (this.smokeData.image.height < smokes.length) {
      this.smokeData.dispose();
      this.smokeData = smokeBuffer(Math.max(smokes.length, 4));
      this.uSmokeTex.value = this.smokeData;
    }
    const data = this.smokeData.image.data as Float32Array;
    for (let i = 0; i < smokes.length; i++) {
      const { position: p, radius, opacity } = smokes[i];
      data.set([p.x, p.y, p.z + radius * 0.36, radius, opacity, 0, 0, 0], i * 8);
    }
    this.smokeData.needsUpdate = true;
  }

  dispose() {
    this.smokeData.dispose();
  }
}
