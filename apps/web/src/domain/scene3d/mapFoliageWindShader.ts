// csgo_foliage_vulkan_60_vs 8-0 (sway/flutter) and 10-0 (two noise layers).
// COLOR drives the motion masks and pixel response. The authored volume is
// linear, wraps in all three axes and is sampled in Source world coordinates.
import type { Vector3, Vector4 } from 'three';
import { clamp, dot, float, length, mix, pow, vec3 } from 'three/tsl';
import type { Node, Texture3DNode, UniformNode } from 'three/webgpu';

export const FOLIAGE_WIND_MODE = {
  sway: 'sway',
  noise: 'noise',
} as const;
export type FoliageWindMode = (typeof FOLIAGE_WIND_MODE)[keyof typeof FOLIAGE_WIND_MODE];

const FOLIAGE_WIND_CONFIG = {
  sway: {
    heightOffset: [100.0, 0.0, 50.0] as const,
    uvScale: [0.00075, 0.00075, 0.00005] as const,
    timeScroll: [-0.3, 0.0, -0.03] as const,
    maskUvScale: [0.4, 0.4, 0.125] as const,
    maskBoost: 1.5,
    amplitudeScale: 150.0,
  },
  flutter: {
    heightOffset: [10.0, 5.0, 5.0] as const,
    uvScale: [0.0025, 0.0025, 0.0005] as const,
    timeScroll: [-0.35, 0.0, 0.1] as const,
    amplitudeScale: 25.0,
  },
  sagFactor: 0.314,
  noise: {
    worldUvScale: 0.001,
    envWindMinFactor: 0.33,
  },
} as const;

export interface FoliageWindSharedUniforms {
  readonly foliageWindNoise: Texture3DNode;
  readonly mapMaterialTime: UniformNode<'float', number>;
  readonly foliageWindDirection: UniformNode<'vec3', Vector3>;
  readonly foliageWindStrength: UniformNode<'float', number>;
}

export type FoliageWindUniforms =
  | (FoliageWindSharedUniforms & {
    readonly mode: typeof FOLIAGE_WIND_MODE.sway;
    readonly foliageSway: UniformNode<'vec4', Vector4>;
    readonly foliageFlutter: UniformNode<'vec4', Vector4>;
  })
  | (FoliageWindSharedUniforms & {
    readonly mode: typeof FOLIAGE_WIND_MODE.noise;
    readonly useEnvWind: boolean;
    readonly foliageNoiseScale0: UniformNode<'vec3', Vector3>;
    readonly foliageNoiseScale1: UniformNode<'vec3', Vector3>;
    readonly foliageNoiseSpeed0: UniformNode<'vec3', Vector3>;
    readonly foliageNoiseSpeed1: UniformNode<'vec3', Vector3>;
    readonly foliageNoiseShape: UniformNode<'vec4', Vector4>;
  });

function signedWindNoise(volume: Texture3DNode, p: Node<'vec3'>): Node<'vec3'> {
  return volume.sample(p).level(float(0)).rgb.mul(2.0).sub(1.0);
}

/**
 * Evaluates CS2 foliage vertex displacement in Source world coordinates (Z up).
 * Caller converts the returned Source offset `(x, y, z)` to Three world `(x, z, -y)`.
 */
export function tslFoliageWindOffset(
  sourcePosNode: Node<'vec3'>,
  paintNode: Node<'vec4'>,
  wind: FoliageWindUniforms,
): Node<'vec3'> {
  const { foliageWindNoise, mapMaterialTime, foliageWindDirection, foliageWindStrength } = wind;

  if (wind.mode === FOLIAGE_WIND_MODE.sway) {
    const { foliageSway, foliageFlutter } = wind;
    const { sway: swayCfg, flutter: flutterCfg, sagFactor } = FOLIAGE_WIND_CONFIG;
    const height = paintNode.y.mul(2.0).sub(1.0);
    const swayUv = sourcePosNode.add(vec3(...swayCfg.heightOffset).mul(height))
      .mul(vec3(...swayCfg.uvScale))
      .mul(foliageSway.z)
      .add(vec3(...swayCfg.timeScroll).mul(foliageSway.y).mul(mapMaterialTime));
    const rawMask = foliageWindNoise.sample(swayUv.mul(vec3(...swayCfg.maskUvScale))).level(float(0)).z;
    const mask = clamp(rawMask.mul(rawMask).mul(swayCfg.maskBoost), 0.0, 1.0);
    const noise = signedWindNoise(foliageWindNoise, swayUv).xy;
    const swayDirection = vec3(noise, noise.y.mul(0.5)).mul(0.5);
    const sway = swayDirection.mul(mask).add(foliageWindDirection)
      .mul(pow(paintNode.x, foliageSway.w))
      .mul(foliageWindStrength)
      .mul(foliageSway.x.mul(swayCfg.amplitudeScale))
      .mul(mask);
    const flutterUv = sourcePosNode.add(vec3(...flutterCfg.heightOffset).mul(height))
      .mul(vec3(...flutterCfg.uvScale))
      .mul(foliageFlutter.z)
      .add(vec3(...flutterCfg.timeScroll).mul(foliageFlutter.y).mul(mapMaterialTime));
    const flutter = signedWindNoise(foliageWindNoise, flutterUv)
      .mul(foliageWindDirection.add(swayDirection))
      .mul(foliageWindStrength)
      .mul(foliageFlutter.x.mul(flutterCfg.amplitudeScale))
      .mul(pow(paintNode.z, foliageFlutter.w));
    const sag = length(sway.xy).add(length(flutter.xy)).mul(sagFactor);
    return sway.add(flutter).sub(vec3(0.0, 0.0, sag));
  }

  const noiseCfg = FOLIAGE_WIND_CONFIG.noise;
  const noiseOffset = (
    scale: Node<'vec3'>,
    speed: Node<'vec3'>,
    strength: Node<'float'>,
    mask: Node<'float'>,
  ): Node<'vec3'> => {
    const sample = signedWindNoise(
      foliageWindNoise,
      sourcePosNode.mul(scale).mul(noiseCfg.worldUvScale).add(speed.mul(mapMaterialTime)),
    );
    const scaled = wind.useEnvWind
      ? sample.mul(mix(float(noiseCfg.envWindMinFactor), float(1.0), dot(sample, foliageWindDirection))).mul(foliageWindStrength)
      : sample;
    return scaled.mul(strength).mul(mask);
  };

  const first = noiseOffset(
    wind.foliageNoiseScale0,
    wind.foliageNoiseSpeed0,
    wind.foliageNoiseShape.x,
    pow(paintNode.x, wind.foliageNoiseShape.y),
  );
  const second = noiseOffset(
    wind.foliageNoiseScale1,
    wind.foliageNoiseSpeed1,
    wind.foliageNoiseShape.z,
    pow(paintNode.z, wind.foliageNoiseShape.w),
  );
  return first.add(second);
}
