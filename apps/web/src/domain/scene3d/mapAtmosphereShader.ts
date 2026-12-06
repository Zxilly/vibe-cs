import { CubeTexture, Matrix3, Vector3, Vector4, type Texture } from 'three';
import {
  If, clamp, cubeTexture, float, length, max, mix, normalize, pow, select, uniform, vec4,
} from 'three/tsl';
import type { CubeTextureNode, Node, UniformNode } from 'three/webgpu';

const MAP_FOG_CONFIG = {
  degreesToRadians: Math.PI / 180,
  turnsToRadians: Math.PI * 2,
  minHeightExponent: 1e-6,
  defaultWorldScale: 1,
} as const;

const PLACEHOLDER_CUBE = new CubeTexture();

/** Three world vectors to the Source cube, including the authored sky yaw. */
export function mapFogWorldToCube(yawDegrees: number, materialTurns: number): Matrix3 {
  const angle = yawDegrees * MAP_FOG_CONFIG.degreesToRadians - materialTurns * MAP_FOG_CONFIG.turnsToRadians;
  const c = Math.cos(angle), s = Math.sin(angle);
  return new Matrix3().set(c, 0, -s, -s, 0, -c, 0, 1, 0);
}

export interface MapFogUniforms {
  readonly mapGradientFog: UniformNode<'vec4', Vector4>;
  readonly mapGradientFogHeight: UniformNode<'vec3', Vector3>;
  readonly mapGradientFogColor: UniformNode<'vec3', Vector3>;
  readonly mapCubemapFog: UniformNode<'vec3', Vector3>;
  readonly mapCubemapFogAlpha: UniformNode<'float', number>;
  readonly mapCubemapFogHeight: UniformNode<'vec3', Vector3>;
  readonly mapCubemapFogLod: UniformNode<'float', number>;
  readonly mapFogCube: CubeTextureNode;
  readonly mapFogWorldToCube: UniformNode<'mat3', Matrix3>;
  readonly mapFogCubeIntensity: UniformNode<'vec3', Vector3>;
  readonly mapFogCubeMaxLod: UniformNode<'float', number>;
  readonly mapHorizonFogDistance: UniformNode<'float', number>;
  readonly mapFogWorldOrigin: UniformNode<'vec3', Vector3>;
  readonly mapFogWorldScale: UniformNode<'float', number>;
  readonly mapSkyAtmosphereEye: UniformNode<'vec3', Vector3>;
}

export function createNeutralMapFogUniforms(): MapFogUniforms {
  return {
    mapGradientFog: uniform(new Vector4(0, 0, 0, 0)),
    mapGradientFogHeight: uniform(new Vector3(0, 0, 0)),
    mapGradientFogColor: uniform(new Vector3(0, 0, 0)),
    mapCubemapFog: uniform(new Vector3(0, 0, 0)),
    mapCubemapFogAlpha: uniform(0),
    mapCubemapFogHeight: uniform(new Vector3(0, 0, 0)),
    mapCubemapFogLod: uniform(0),
    mapFogCube: cubeTexture(PLACEHOLDER_CUBE),
    mapFogWorldToCube: uniform(mapFogWorldToCube(0, 0)),
    mapFogCubeIntensity: uniform(new Vector3(0, 0, 0)),
    mapFogCubeMaxLod: uniform(0),
    mapHorizonFogDistance: uniform(0),
    mapFogWorldOrigin: uniform(new Vector3(0, 0, 0)),
    mapFogWorldScale: uniform(MAP_FOG_CONFIG.defaultWorldScale),
    mapSkyAtmosphereEye: uniform(new Vector3(0, 0, 0)),
  };
}

export function bindCubeTextureNode(tex: Texture | null): CubeTextureNode {
  return cubeTexture((tex ?? PLACEHOLDER_CUBE) as CubeTexture);
}

/** Evaluates CS2 height-band attenuation for gradient or cubemap fog. */
export function tslMapFogHeightAmount(heightNode: Node<'vec3'>, altitudeNode: Node<'float'>): Node<'float'> {
  const base = max(heightNode.x.add(heightNode.y.mul(altitudeNode)), float(0.0));
  const shaped = clamp(pow(base, max(heightNode.z, float(MAP_FOG_CONFIG.minHeightExponent))), 0.0, 1.0);
  return select(heightNode.z.greaterThan(0.0), shaped, float(1.0));
}

/**
 * Evaluates RGB in-scattering and A transmittance in Three world space,
 * matching CS2 gradient + cubemap fog (`water 5c-2`, cross output 1601–1629).
 */
export function tslMapFogTransfer(
  worldPosNode: Node<'vec3'>,
  eyeNode: Node<'vec3'>,
  fog: MapFogUniforms,
  cubeNode?: CubeTextureNode,
): Node<'vec4'> {
  const ray = worldPosNode.sub(eyeNode);
  const dist = length(ray).mul(fog.mapFogWorldScale);
  const altitude = worldPosNode.y.mul(fog.mapFogWorldScale).add(fog.mapFogWorldOrigin.y);

  const gradient = float(0.0).toVar();
  If(fog.mapGradientFog.z.greaterThan(0.0), () => {
    const t = clamp(fog.mapGradientFog.x.add(fog.mapGradientFog.y.mul(dist)), 0.0, 1.0);
    gradient.assign(
      pow(t, fog.mapGradientFog.w)
        .mul(tslMapFogHeightAmount(fog.mapGradientFogHeight, altitude))
        .mul(fog.mapGradientFog.z),
    );
  });

  const scatter = fog.mapGradientFogColor.mul(gradient).toVar();
  const transmittance = float(1.0).sub(gradient).toVar();

  const distanceInput = fog.mapCubemapFog.x.add(fog.mapCubemapFog.y.mul(dist));
  const activeCube = cubeNode ?? fog.mapFogCube;
  If(
    fog.mapCubemapFogAlpha.greaterThan(0.0)
      .and(distanceInput.greaterThan(0.0))
      .and(dist.greaterThan(0.0)),
    () => {
      const heightAmount = tslMapFogHeightAmount(fog.mapCubemapFogHeight, altitude);
      If(heightAmount.greaterThan(0.0), () => {
        const rawAmount = clamp(pow(distanceInput, fog.mapCubemapFog.z), 0.0, 1.0).mul(heightAmount);
        const opacity = rawAmount.mul(fog.mapCubemapFogAlpha);
        const lod = fog.mapFogCubeMaxLod.mul(clamp(float(1.0).sub(rawAmount.mul(fog.mapCubemapFogLod)), 0.0, 1.0));
        const direction = normalize(fog.mapFogWorldToCube.mul(ray));
        const cubeSample = activeCube.sample(direction).level(lod).rgb.mul(fog.mapFogCubeIntensity);
        scatter.assign(mix(scatter, cubeSample, opacity));
        transmittance.mulAssign(float(1.0).sub(opacity));
      });
    },
  );

  return vec4(scatter, transmittance);
}

/** Applies atmospheric fog transfer (`radiance * fog.a + fog.rgb`). */
export function tslApplyMapFog(
  radianceNode: Node<'vec3'>,
  worldPosNode: Node<'vec3'>,
  eyeNode: Node<'vec3'>,
  fog: MapFogUniforms,
  cubeNode?: CubeTextureNode,
): Node<'vec3'> {
  const transfer = tslMapFogTransfer(worldPosNode, eyeNode, fog, cubeNode);
  return radianceNode.mul(transfer.a).add(transfer.rgb);
}
