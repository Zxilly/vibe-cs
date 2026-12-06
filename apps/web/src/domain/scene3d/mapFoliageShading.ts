import { Vector3, Vector4, type Texture } from 'three';
import {
  If, clamp, dFdx, dFdy, dot, exp2, float, int, inverseSqrt, length, max, min, mix, normalize,
  pow, texture, uniform, vec2, vec3, vec4,
} from 'three/tsl';
import type { Node, TextureNode, UniformNode } from 'three/webgpu';

import type { MapBatch, MapMaterial } from '../../data/mapSceneBinary';
import {
  tslSampleDirectionalActorProbe, type DirectionalActorProbeUniforms,
} from './mapActorProbes';

const FOLIAGE_SHADING_CONFIG = {
  defaultNormalRoughness: [1, 1, 1] as const,
  defaultVertexLighting: [0, 1, 0, 1] as const,
  geometricRoughnessExponent: 0.333,
  minPaintValue: 0.001,
  envBrdfFitSlope: [-1.0, -0.0275, -0.572, 0.022] as const,
  envBrdfFitBias: [1.0, 0.0425, 1.04, -0.04] as const,
  envBrdfExpFactor: -9.28,
  envBrdfScale: [-1.04, 1.04] as const,
  maxReflectionVisibility: 1.75,
  directionEpsilon: 0.001,
  bounceTintWeight: 0.5,
} as const;

type Foliage = NonNullable<NonNullable<NonNullable<MapMaterial['response']>['effects']>['foliage']>;
type FoliageSurface = NonNullable<Foliage['surface']> & { readonly vertexLighting?: readonly number[] };

export interface FoliageTransmissiveBindings {
  readonly useAlbedo: boolean;
  readonly mapTexture: Texture | null;
  readonly map: TextureNode | null;
  readonly disableShadows: boolean;
}

export interface FoliageShadingBindings {
  readonly isFoliage: boolean;
  readonly normalRoughness: UniformNode<'vec3', Vector3> | null;
  readonly normalRoughnessValues: readonly [number, number, number] | null;
  readonly vertexLighting: UniformNode<'vec4', Vector4> | null;
  readonly vertexLightingValues: readonly number[] | null;
  readonly transmissive: FoliageTransmissiveBindings | null;
}

export function bindFoliageShading(
  material: MapMaterial,
  batch: MapBatch,
  loadTexture: (index: number, srgb: boolean) => Texture,
): FoliageShadingBindings {
  const effects = material.response?.effects;
  const foliage = effects?.foliage;
  let isFoliage = false;
  let normalRoughness: UniformNode<'vec3', Vector3> | null = null;
  let normalRoughnessValues: readonly [number, number, number] | null = null;
  let vertexLighting: UniformNode<'vec4', Vector4> | null = null;
  let vertexLightingValues: readonly number[] | null = null;

  if (foliage != null) {
    isFoliage = true;
    const nr = foliage.surface?.normalRoughness ?? FOLIAGE_SHADING_CONFIG.defaultNormalRoughness;
    normalRoughnessValues = [nr[0], nr[1], nr[2]];
    normalRoughness = uniform(new Vector3(nr[0], nr[1], nr[2]));
    const surface: FoliageSurface | undefined = foliage.surface ?? undefined;
    const authored = surface?.vertexLighting;
    if (authored !== undefined && (authored[0] !== 0 || authored[2] !== 0)) {
      const defaults = FOLIAGE_SHADING_CONFIG.defaultVertexLighting;
      vertexLightingValues = authored;
      vertexLighting = uniform(new Vector4(
        authored[0] ?? defaults[0],
        authored[1] ?? defaults[1],
        authored[2] ?? defaults[2],
        authored[3] ?? defaults[3],
      ));
    }
  }

  let transmissive: FoliageTransmissiveBindings | null = null;
  const rawTransmissive = effects?.transmissive;
  if (rawTransmissive != null && (batch.light !== null || batch.lightmapUvs !== null)) {
    if (rawTransmissive.useAlbedo) {
      transmissive = {
        useAlbedo: true,
        mapTexture: null,
        map: null,
        disableShadows: rawTransmissive.disableShadows === true,
      };
    } else if (rawTransmissive.texture !== null) {
      const tex = loadTexture(rawTransmissive.texture, true);
      transmissive = {
        useAlbedo: false,
        mapTexture: tex,
        map: texture(tex),
        disableShadows: rawTransmissive.disableShadows === true,
      };
    }
  }

  return {
    isFoliage,
    normalRoughness,
    normalRoughnessValues,
    vertexLighting,
    vertexLightingValues,
    transmissive,
  };
}

/** Lightmapped foliage reads isotropic irradiance. Probe-lit foliage shares directional probes. */
export function bindFoliageProbes(probes: DirectionalActorProbeUniforms): DirectionalActorProbeUniforms {
  return probes;
}

/**
 * Computes CS2 foliage dual-lane roughness with geometric specular anti-aliasing
 * (`csgo_foliage 28-40`). The direct lobe reads `.x` and the environment fit reads `mean(.xy)`.
 */
export function tslFoliageRoughness(
  roughnessVec2: Node<'vec2'>,
  geometricNormal: Node<'vec3'>,
  foliageNormalRoughness: Node<'vec3'>,
): Node<'vec2'> {
  const x = dFdx(geometricNormal);
  const y = dFdy(geometricNormal);
  const geometricRoughness = pow(clamp(max(dot(x, x), dot(y, y)), 0.0, 1.0), float(FOLIAGE_SHADING_CONFIG.geometricRoughnessExponent));
  const authored = roughnessVec2.sub(vec2(0.5)).mul(foliageNormalRoughness.y).add(vec2(0.5)).mul(foliageNormalRoughness.z);
  return max(vec2(geometricRoughness), clamp(authored, 0.0, 1.0));
}

/** Evaluates authored foliage vertex AO (`.x`) and height-boost multiplier (`.y`). */
export function tslFoliageVertexResponse(
  heightAlphaNode: Node<'vec2'> | null,
  foliageVertexLighting: Node<'vec4'> | null,
): Node<'vec2'> {
  if (heightAlphaNode === null || foliageVertexLighting === null) {
    return vec2(1.0, 1.0);
  }
  const paint = clamp(heightAlphaNode, vec2(FOLIAGE_SHADING_CONFIG.minPaintValue), vec2(1.0));
  const ao = mix(float(1.0), pow(paint.y, foliageVertexLighting.y), foliageVertexLighting.x);
  const height = float(1.0).add(foliageVertexLighting.z.mul(pow(paint.x, foliageVertexLighting.w)));
  return vec2(ao, height);
}

export interface FoliageTransmissionParams {
  readonly transmissive: FoliageTransmissiveBindings;
  readonly albedo: Node<'vec3'>;
  readonly mapUv: Node<'vec2'>;
  readonly tint: Node<'vec4'>;
  readonly normal: Node<'vec3'>;
  readonly worldPos: Node<'vec3'>;
  readonly bakedSun: Node<'float'>;
  readonly localLight: Node<'vec3'>;
  readonly sunDirection: Node<'vec3'>;
  readonly sunColor: Node<'vec3'>;
  readonly sunVisibilityFn: (baked: Node<'float'>, noL: Node<'float'>, normal: Node<'vec3'>) => Node<'float'>;
  readonly pixelProbes: DirectionalActorProbeUniforms | null;
}

/** Evaluates backlit sun, local light, and probe transmission through foliage leaves. */
export function tslFoliageTransmission(params: FoliageTransmissionParams): Node<'vec3'> {
  const {
    transmissive, albedo, mapUv, tint, normal, worldPos, bakedSun, localLight,
    sunDirection, sunColor, sunVisibilityFn, pixelProbes,
  } = params;
  const transmissiveColor = transmissive.useAlbedo
    ? albedo
    : transmissive.map!.sample(mapUv).rgb.mul(tint.rgb);
  const backlit = max(float(0.0), dot(normal.negate(), sunDirection));
  const sunVis = transmissive.disableShadows ? bakedSun : sunVisibilityFn(bakedSun, backlit, normal);
  const light = sunColor.mul(backlit.mul(sunVis)).add(localLight).toVar();
  if (pixelProbes !== null) {
    If(pixelProbes.actorProbeBoxCount.greaterThan(int(0)), () => {
      light.addAssign(tslSampleDirectionalActorProbe(worldPos, normal.negate(), pixelProbes).rgb);
    });
  }
  return light.mul(transmissiveColor);
}

/** Direct GGX specular highlight for `csgo_foliage`. */
export function tslFoliageSunSpecular(
  normal: Node<'vec3'>,
  view: Node<'vec3'>,
  roughness: Node<'float'>,
  f0: Node<'vec3'>,
  sunDirection: Node<'vec3'>,
): Node<'vec3'> {
  const halfRaw = sunDirection.add(view);
  const halfVector = halfRaw.mul(inverseSqrt(max(dot(halfRaw, halfRaw), float(1e-8))));
  const noH = clamp(dot(normal, halfVector), -1.0, 1.0);
  const loH = max(dot(sunDirection, halfVector), float(0.0));
  const alpha = roughness.mul(roughness);
  const alpha2 = alpha.mul(alpha);
  const distribution = float(1.0).add(noH.mul(noH).mul(alpha2.sub(1.0)));
  const denom = max(
    distribution.mul(distribution).mul(loH).mul(loH).mul(roughness.mul(4.0).add(2.0)),
    float(1e-8),
  );
  return f0.mul(alpha2.div(denom));
}

/**
 * Analytic split-sum environment reflection for `csgo_foliage`, modulated by
 * visible direct and baked irradiance with bounce tint.
 */
export function tslFoliageReflection(
  normal: Node<'vec3'>,
  view: Node<'vec3'>,
  worldPos: Node<'vec3'>,
  roughness: Node<'float'>,
  f0: Node<'vec3'>,
  direct: Node<'vec3'>,
  baked: Node<'vec3'>,
  sampleLocalReflection: (worldPos: Node<'vec3'>, ray: Node<'vec3'>, roughness: Node<'float'>) => Node<'vec3'>,
  specularDirection: (normal: Node<'vec3'>, view: Node<'vec3'>, roughness: Node<'float'>) => Node<'vec3'>,
): Node<'vec3'> {
  const fit = vec4(...FOLIAGE_SHADING_CONFIG.envBrdfFitSlope)
    .mul(roughness)
    .add(vec4(...FOLIAGE_SHADING_CONFIG.envBrdfFitBias));
  const a004 = min(fit.x.mul(fit.x), exp2(max(float(0.0), dot(normal, view)).mul(FOLIAGE_SHADING_CONFIG.envBrdfExpFactor)))
    .mul(fit.x)
    .add(fit.y);
  const ab = vec2(...FOLIAGE_SHADING_CONFIG.envBrdfScale).mul(a004).add(fit.zw);
  const reflectance = f0.mul(ab.x).add(ab.y);
  const total = direct.add(baked);
  const visibility = normalize(total.add(FOLIAGE_SHADING_CONFIG.directionEpsilon))
    .mul(min(length(total), float(FOLIAGE_SHADING_CONFIG.maxReflectionVisibility)));
  const bounceTint = vec3(1.0).add(
    normalize(baked.add(FOLIAGE_SHADING_CONFIG.directionEpsilon)).mul(FOLIAGE_SHADING_CONFIG.bounceTintWeight),
  );
  const ray = specularDirection(normal, view, roughness);
  return reflectance.mul(sampleLocalReflection(worldPos, ray, roughness)).mul(visibility).mul(bounceTint);
}
