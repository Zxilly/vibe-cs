import {
  AdditiveBlending, Color, CubeTexture, Data3DTexture, DataTexture, DepthTexture, DoubleSide, FloatType, FrontSide,
  LessEqualCompare, LinearFilter, Matrix3, Matrix4, NearestFilter, NormalBlending, RGBAFormat, SkinnedMesh,
  UnsignedByteType, UnsignedIntType, Vector2, Vector3, Vector4,
  type Texture,
} from 'three';
import {
  Break, Continue, Fn, If, Loop, abs, bitAnd, cameraPosition, clamp, cos, cross, cubeTexture, dFdx, dFdy, dot,
  exp2, faceDirection, float, floor, fract, int, inverseSqrt, ivec2, length, mat2, mat3, materialOpacity,
  max, min, mix, mod, modelWorldMatrix, normalLocal, normalWorld, normalize, positionGeometry, positionWorld, pow,
  reflect, screenCoordinate, select, shiftRight, sign, sin, smoothstep, sqrt, texture, texture3D, transpose, uniform,
  uniformArray, uv, varying, vec2, vec3, vec4,
} from 'three/tsl';
import {
  MeshBasicNodeMaterial, NodeUpdateType,
  type CubeTextureNode, type Node, type Texture3DNode, type TextureNode, type UniformArrayNode, type UniformNode,
} from 'three/webgpu';

import type { SkinnedMaterial, SkinnedModel } from '../../data/playerAssetBinary';
import { mapActorProbeUniforms } from './mapActorProbes';
import { dynamicPointLightUniforms, MUZZLE_LIGHT_SLOTS } from './combatEffects';
import { MAX_BAKED_LOCAL_LIGHTS, type createBakedLocalLightUniforms } from './mapLocalLights';
import { mapFogUniforms, mapLocalIblUniforms, type MapSceneObjects } from './mapSceneObjects';
import { povIronsightOpacity } from './povOptics';
import { tslMapTonemap } from './tslCommon';

type BakedLocalLightBindings = ReturnType<typeof createBakedLocalLightUniforms>['uniforms'];

const LIGHT_TEXELS = 12;
const COOKIE_EDGE = 32;
const COOKIE_ROWS = Math.ceil(COOKIE_EDGE ** 2 / LIGHT_TEXELS);

const VIEWMODEL_PCF_TAPS = 12;
const VIEWMODEL_VOGEL: readonly (readonly [number, number])[] = Array.from({ length: VIEWMODEL_PCF_TAPS }, (_, index) => {
  const radius = Math.sqrt((index + 0.5) / VIEWMODEL_PCF_TAPS);
  const angle = index * Math.PI * (3 - Math.sqrt(5));
  return [radius * Math.cos(angle), radius * Math.sin(angle)] as const;
});

// Shared 1x1 fallback textures keep WebGPU texture bindings typed when optional
// map resources are not yet loaded. Every read is gated by its enable uniform.
const FALLBACK_2D = new DataTexture(new Uint8Array([0, 0, 0, 0]), 1, 1, RGBAFormat, UnsignedByteType);
FALLBACK_2D.needsUpdate = true;

const FALLBACK_FLOAT_2D = new DataTexture(new Float32Array(4), 1, 1, RGBAFormat, FloatType);
FALLBACK_FLOAT_2D.minFilter = FALLBACK_FLOAT_2D.magFilter = NearestFilter;
FALLBACK_FLOAT_2D.needsUpdate = true;

const FALLBACK_3D = new Data3DTexture(new Uint8Array([128, 128, 128, 255]), 1, 1, 1);
FALLBACK_3D.minFilter = FALLBACK_3D.magFilter = LinearFilter;
FALLBACK_3D.needsUpdate = true;

const FALLBACK_CUBE = new CubeTexture();

const FALLBACK_DEPTH = new DepthTexture(1, 1, UnsignedIntType);
FALLBACK_DEPTH.compareFunction = LessEqualCompare;
FALLBACK_DEPTH.minFilter = FALLBACK_DEPTH.magFilter = LinearFilter;

function readVector3(value: unknown, target: Vector3): void {
  if (value instanceof Vector3) target.copy(value);
  else if (Array.isArray(value) && value.length >= 3) target.set(Number(value[0]), Number(value[1]), Number(value[2]));
}

function readVector2(value: unknown, target: Vector2): void {
  if (value instanceof Vector2) target.copy(value);
  else if (Array.isArray(value) && value.length >= 2) target.set(Number(value[0]), Number(value[1]));
}

function readVector4(value: unknown, target: Vector4): void {
  if (value instanceof Vector4) target.copy(value);
  else if (Array.isArray(value) && value.length >= 4) {
    target.set(Number(value[0]), Number(value[1]), Number(value[2]), Number(value[3]));
  }
}

function readMatrix3(value: unknown, target: Matrix3): void {
  if (value instanceof Matrix3) target.copy(value);
}

interface PlayerLightingNodes {
  readonly mapOutputLinear: UniformNode<boolean>;
  readonly toneCurve: UniformNode<Vector4>;
  readonly toneRange: UniformNode<Vector4>;
  readonly sunDirection: UniformNode<Vector3>;
  readonly sunColor: UniformNode<Vector3>;
  readonly brdfLut: TextureNode;
  readonly hasPlayerBrdf: UniformNode<boolean>;
  // Actor probes
  readonly actorProbes: Texture3DNode;
  readonly probeOrigin: UniformNode<Vector3>;
  readonly probeInvSize: UniformNode<Vector3>;
  readonly probeHalfTexel: UniformNode<Vector3>;
  readonly hasActorProbes: UniformNode<boolean>;
  readonly actorProbeCube: Texture3DNode;
  readonly actorProbeSun: Texture3DNode;
  readonly actorProbeBoxes: TextureNode;
  readonly actorProbeFaceSize: UniformNode<Vector3>;
  readonly actorProbeBoxCount: UniformNode<number>;
  // Sky & Local IBL
  readonly skyCube: CubeTextureNode;
  readonly skyIntensity: UniformNode<Vector3>;
  readonly skyYaw: UniformNode<Vector2>;
  readonly mapSkyMaxLod: UniformNode<number>;
  readonly mapHasSky: UniformNode<boolean>;
  readonly mapHasLocalIbl: UniformNode<boolean>;
  readonly mapIblAtlas: TextureNode;
  readonly mapIblLookup: TextureNode;
  readonly mapIblGrid: UniformNode<Vector3>;
  readonly mapIblOrigin: UniformNode<Vector3>;
  readonly mapIblCell: UniformNode<number>;
  readonly mapIblFirstProbe: UniformNode<number>;
  readonly mapIblColumns: UniformNode<number>;
  // Fog
  readonly mapGradientFog: UniformNode<Vector4>;
  readonly mapGradientFogHeight: UniformNode<Vector3>;
  readonly mapGradientFogColor: UniformNode<Vector3>;
  readonly mapCubemapFog: UniformNode<Vector3>;
  readonly mapCubemapFogAlpha: UniformNode<number>;
  readonly mapCubemapFogHeight: UniformNode<Vector3>;
  readonly mapCubemapFogLod: UniformNode<number>;
  readonly mapFogCube: CubeTextureNode;
  readonly mapFogWorldToCube: UniformNode<Matrix3>;
  readonly mapFogCubeIntensity: UniformNode<Vector3>;
  readonly mapFogCubeMaxLod: UniformNode<number>;
  readonly mapFogWorldOrigin: UniformNode<Vector3>;
  readonly mapFogWorldScale: UniformNode<number>;
  // Dynamic point lights
  readonly dynamicPointCount: UniformNode<number>;
  readonly dynamicPointPosRadius: UniformArrayNode;
  readonly dynamicPointColorIntensity: UniformArrayNode;
  // Baked local lights
  readonly localLightData: TextureNode;
  readonly localLightCount: UniformNode<number>;
  readonly localLightWeight: UniformArrayNode;
}

/** A separate set for each renderer, shared by its agents and weapon materials. */
export function playerLightingUniforms(pointLights = dynamicPointLightUniforms()) {
  const bakedLocalLights: { source: BakedLocalLightBindings | null } = { source: null };
  const probeBindings = mapActorProbeUniforms();
  const atmosphere = { ...mapLocalIblUniforms(), ...mapFogUniforms() };

  const mapOutputLinear = uniform(false);
  const toneCurve = uniform(new Vector4());
  const toneRange = uniform(new Vector4());
  const sunDirection = uniform(new Vector3());
  const sunColor = uniform(new Vector3());
  const hasPlayerBrdf = uniform(false);
  const brdfLutNode = texture(FALLBACK_2D);
  let brdfLutValue: Texture | null = null;

  // Actor probe TSL nodes synced from `probeBindings` each render so existing
  // callers (`setActorLightProbeVolume`, `PlayerFigures.setLighting`) work directly.
  const actorProbesNode = texture3D(FALLBACK_3D);
  const probeOriginNode = uniform(probeBindings.probeOrigin.value);
  const probeInvSizeNode = uniform(probeBindings.probeInvSize.value);
  const probeHalfTexelNode = uniform(probeBindings.probeHalfTexel.value);
  const hasActorProbesNode = uniform(false);
  const actorProbeCubeNode = texture3D(FALLBACK_3D);
  const actorProbeSunNode = texture3D(FALLBACK_3D);
  const actorProbeBoxesNode = texture(FALLBACK_FLOAT_2D);
  const actorProbeFaceSizeNode = uniform(probeBindings.actorProbeFaceSize.value);
  const actorProbeBoxCountNode = uniform(0);

  hasActorProbesNode.onUpdate(() => {
    hasActorProbesNode.value = probeBindings.hasActorProbes.value;
    actorProbesNode.value = probeBindings.actorProbes.value ?? FALLBACK_3D;
    actorProbeCubeNode.value = probeBindings.actorProbeCube.value ?? FALLBACK_3D;
    actorProbeSunNode.value = probeBindings.actorProbeSun.value ?? FALLBACK_3D;
    actorProbeBoxesNode.value = probeBindings.actorProbeBoxes.value ?? FALLBACK_FLOAT_2D;
    actorProbeBoxCountNode.value = probeBindings.actorProbeBoxCount.value;
  }, NodeUpdateType.RENDER);

  // Sky / IBL / Fog TSL nodes updated in `setPlayerAtmosphere`.
  const skyCubeNode = cubeTexture(FALLBACK_CUBE);
  const skyIntensityNode = uniform(new Vector3());
  const skyYawNode = uniform(new Vector2(1, 0));
  const mapSkyMaxLodNode = uniform(0);
  const mapHasSkyNode = uniform(false);
  const mapHasLocalIblNode = uniform(false);
  const mapIblAtlasNode = texture(FALLBACK_2D);
  const mapIblLookupNode = texture(FALLBACK_FLOAT_2D);
  const mapIblGridNode = uniform(new Vector3());
  const mapIblOriginNode = uniform(new Vector3());
  const mapIblCellNode = uniform(1);
  const mapIblFirstProbeNode = uniform(0);
  const mapIblColumnsNode = uniform(1);

  const mapGradientFogNode = uniform(new Vector4());
  const mapGradientFogHeightNode = uniform(new Vector3());
  const mapGradientFogColorNode = uniform(new Vector3());
  const mapCubemapFogNode = uniform(new Vector3());
  const mapCubemapFogAlphaNode = uniform(0);
  const mapCubemapFogHeightNode = uniform(new Vector3());
  const mapCubemapFogLodNode = uniform(0);
  const mapFogCubeNode = cubeTexture(FALLBACK_CUBE);
  const mapFogWorldToCubeNode = uniform(new Matrix3());
  const mapFogCubeIntensityNode = uniform(new Vector3());
  const mapFogCubeMaxLodNode = uniform(0);
  const mapFogWorldOriginNode = uniform(new Vector3());
  const mapFogWorldScaleNode = uniform(1);

  // Dynamic point lights synced from `pointLights` every render.
  const pointPosArray = Array.from({ length: MUZZLE_LIGHT_SLOTS }, () => new Vector4());
  const pointColArray = Array.from({ length: MUZZLE_LIGHT_SLOTS }, () => new Vector4());
  const dynamicPointCountNode = uniform(0);
  const dynamicPointPosRadiusNode = uniformArray(pointPosArray, 'vec4');
  const dynamicPointColorIntensityNode = uniformArray(pointColArray, 'vec4');

  dynamicPointCountNode.onUpdate(() => {
    const countVal = pointLights.uDynamicPointCount.value;
    dynamicPointCountNode.value = countVal;
    const posSrc = pointLights.uDynamicPointPosRadius.value;
    const colSrc = pointLights.uDynamicPointColorIntensity.value;
    for (let i = 0; i < MUZZLE_LIGHT_SLOTS; i += 1) {
      if (posSrc[i] !== undefined) pointPosArray[i]!.copy(posSrc[i]!);
      if (colSrc[i] !== undefined) pointColArray[i]!.copy(colSrc[i]!);
    }
  }, NodeUpdateType.RENDER);

  // Baked local lights synced from `bakedLocalLights.source` every render.
  const localWeightArray = Array.from({ length: MAX_BAKED_LOCAL_LIGHTS }, () => 0);
  const localLightDataNode = texture(FALLBACK_FLOAT_2D);
  const localLightCountNode = uniform(0);
  const localLightWeightNode = uniformArray(localWeightArray, 'float');

  localLightCountNode.onUpdate(() => {
    const source = bakedLocalLights.source;
    if (source === null) {
      localLightCountNode.value = 0;
      localLightDataNode.value = FALLBACK_FLOAT_2D;
      return;
    }
    localLightCountNode.value = source.mapLocalLightCount.value;
    localLightDataNode.value = source.mapLocalLightData.value ?? FALLBACK_FLOAT_2D;
    const weights = source.mapLocalLightWeight.value;
    for (let i = 0; i < MAX_BAKED_LOCAL_LIGHTS; i += 1) {
      localWeightArray[i] = weights[i] ?? 0;
    }
  }, NodeUpdateType.RENDER);

  const nodes: PlayerLightingNodes = {
    mapOutputLinear,
    toneCurve,
    toneRange,
    sunDirection,
    sunColor,
    brdfLut: brdfLutNode,
    hasPlayerBrdf,
    actorProbes: actorProbesNode,
    probeOrigin: probeOriginNode,
    probeInvSize: probeInvSizeNode,
    probeHalfTexel: probeHalfTexelNode,
    hasActorProbes: hasActorProbesNode,
    actorProbeCube: actorProbeCubeNode,
    actorProbeSun: actorProbeSunNode,
    actorProbeBoxes: actorProbeBoxesNode,
    actorProbeFaceSize: actorProbeFaceSizeNode,
    actorProbeBoxCount: actorProbeBoxCountNode,
    skyCube: skyCubeNode,
    skyIntensity: skyIntensityNode,
    skyYaw: skyYawNode,
    mapSkyMaxLod: mapSkyMaxLodNode,
    mapHasSky: mapHasSkyNode,
    mapHasLocalIbl: mapHasLocalIblNode,
    mapIblAtlas: mapIblAtlasNode,
    mapIblLookup: mapIblLookupNode,
    mapIblGrid: mapIblGridNode,
    mapIblOrigin: mapIblOriginNode,
    mapIblCell: mapIblCellNode,
    mapIblFirstProbe: mapIblFirstProbeNode,
    mapIblColumns: mapIblColumnsNode,
    mapGradientFog: mapGradientFogNode,
    mapGradientFogHeight: mapGradientFogHeightNode,
    mapGradientFogColor: mapGradientFogColorNode,
    mapCubemapFog: mapCubemapFogNode,
    mapCubemapFogAlpha: mapCubemapFogAlphaNode,
    mapCubemapFogHeight: mapCubemapFogHeightNode,
    mapCubemapFogLod: mapCubemapFogLodNode,
    mapFogCube: mapFogCubeNode,
    mapFogWorldToCube: mapFogWorldToCubeNode,
    mapFogCubeIntensity: mapFogCubeIntensityNode,
    mapFogCubeMaxLod: mapFogCubeMaxLodNode,
    mapFogWorldOrigin: mapFogWorldOriginNode,
    mapFogWorldScale: mapFogWorldScaleNode,
    dynamicPointCount: dynamicPointCountNode,
    dynamicPointPosRadius: dynamicPointPosRadiusNode,
    dynamicPointColorIntensity: dynamicPointColorIntensityNode,
    localLightData: localLightDataNode,
    localLightCount: localLightCountNode,
    localLightWeight: localLightWeightNode,
  };

  return {
    mapOutputLinear,
    toneCurve,
    toneRange,
    sunDirection,
    sunColor,
    brdfLut: {
      get value(): Texture | null { return brdfLutValue; },
      set value(next: Texture | null) {
        brdfLutValue = next;
        brdfLutNode.value = next ?? FALLBACK_2D;
      },
    },
    hasPlayerBrdf,
    ...probeBindings,
    ...pointLights,
    bakedLocalLights,
    mapLocalLightData: { get value() { return bakedLocalLights.source?.mapLocalLightData.value ?? null; } },
    mapLocalLightCount: { get value() { return bakedLocalLights.source?.mapLocalLightCount.value ?? 0; } },
    atmosphere,
    nodes,
  };
}
export type PlayerLightingUniforms = ReturnType<typeof playerLightingUniforms>;

/** Bind the map's active selection for both world actors and viewmodels. */
export function setPlayerBakedLocalLights(lighting: PlayerLightingUniforms, lights: BakedLocalLightBindings | null): void {
  lighting.bakedLocalLights.source = lights;
  lighting.nodes.localLightCount.value = lights?.mapLocalLightCount.value ?? 0;
  lighting.nodes.localLightData.value = lights?.mapLocalLightData.value ?? FALLBACK_FLOAT_2D;
}

export function setPlayerAtmosphere(lighting: PlayerLightingUniforms, map: MapSceneObjects | null): void {
  lighting.brdfLut.value = map?.environmentBrdf ?? null;
  lighting.hasPlayerBrdf.value = lighting.brdfLut.value !== null;
  const combined = { ...mapLocalIblUniforms(map), ...mapFogUniforms(map) };
  for (const [name, entry] of Object.entries(combined)) {
    const slot = lighting.atmosphere[name];
    if (slot !== undefined) slot.value = entry.value;
  }
  const { nodes, atmosphere } = lighting;
  nodes.skyCube.value = (atmosphere['skyCube']?.value as CubeTexture | null | undefined) ?? FALLBACK_CUBE;
  readVector3(atmosphere['skyIntensity']?.value, nodes.skyIntensity.value);
  readVector2(atmosphere['skyYaw']?.value, nodes.skyYaw.value);
  nodes.mapSkyMaxLod.value = Number(atmosphere['mapSkyMaxLod']?.value ?? 0);
  nodes.mapHasSky.value = Boolean(atmosphere['mapHasSky']?.value);

  nodes.mapHasLocalIbl.value = Boolean(atmosphere['mapHasLocalIbl']?.value);
  nodes.mapIblAtlas.value = (atmosphere['mapIblAtlas']?.value as Texture | null | undefined) ?? FALLBACK_2D;
  nodes.mapIblLookup.value = (atmosphere['mapIblLookup']?.value as Texture | null | undefined) ?? FALLBACK_FLOAT_2D;
  readVector3(atmosphere['mapIblGrid']?.value, nodes.mapIblGrid.value);
  readVector3(atmosphere['mapIblOrigin']?.value, nodes.mapIblOrigin.value);
  nodes.mapIblCell.value = Number(atmosphere['mapIblCell']?.value ?? 1);
  nodes.mapIblFirstProbe.value = Number(atmosphere['mapIblFirstProbe']?.value ?? 0);
  nodes.mapIblColumns.value = Number(atmosphere['mapIblColumns']?.value ?? 1);

  readVector4(atmosphere['mapGradientFog']?.value, nodes.mapGradientFog.value);
  readVector3(atmosphere['mapGradientFogHeight']?.value, nodes.mapGradientFogHeight.value);
  readVector3(atmosphere['mapGradientFogColor']?.value, nodes.mapGradientFogColor.value);
  readVector3(atmosphere['mapCubemapFog']?.value, nodes.mapCubemapFog.value);
  nodes.mapCubemapFogAlpha.value = Number(atmosphere['mapCubemapFogAlpha']?.value ?? 0);
  readVector3(atmosphere['mapCubemapFogHeight']?.value, nodes.mapCubemapFogHeight.value);
  nodes.mapCubemapFogLod.value = Number(atmosphere['mapCubemapFogLod']?.value ?? 0);
  nodes.mapFogCube.value = (atmosphere['mapFogCube']?.value as CubeTexture | null | undefined) ?? FALLBACK_CUBE;
  readMatrix3(atmosphere['mapFogWorldToCube']?.value, nodes.mapFogWorldToCube.value);
  readVector3(atmosphere['mapFogCubeIntensity']?.value, nodes.mapFogCubeIntensity.value);
  nodes.mapFogCubeMaxLod.value = Number(atmosphere['mapFogCubeMaxLod']?.value ?? 0);
  readVector3(atmosphere['mapFogWorldOrigin']?.value, nodes.mapFogWorldOrigin.value);
  nodes.mapFogWorldScale.value = Number(atmosphere['mapFogWorldScale']?.value ?? 1);
}

/** The viewmodel renders in eye space but evaluates lighting in map space. */
export function viewmodelLightingUniforms() {
  const viewmodelToWorld = uniform(new Matrix3());
  const viewmodelWorldAnchor = uniform(new Vector3());
  const viewmodelEye = uniform(new Vector3());
  const viewmodelSunMatrix = uniform(new Matrix4());
  const viewmodelSunBias = uniform(0);
  const hasViewmodelSunShadow = uniform(false);
  // Maps clip-space Z into [0, 1]: (0.5, 0.5) on WebGL, (1, 0) on WebGPU.
  const viewmodelSunDepthRemap = uniform(new Vector2(0.5, 0.5));
  const viewmodelSunShadowNode = texture(FALLBACK_DEPTH);
  let sunShadowValue: DepthTexture | null = null;

  return {
    viewmodelToWorld,
    viewmodelWorldAnchor,
    viewmodelEye,
    viewmodelSunShadow: {
      get value(): DepthTexture | null { return sunShadowValue; },
      set value(next: DepthTexture | null) {
        sunShadowValue = next;
        viewmodelSunShadowNode.value = next ?? FALLBACK_DEPTH;
      },
    },
    viewmodelSunShadowNode,
    viewmodelSunMatrix,
    viewmodelSunBias,
    hasViewmodelSunShadow,
    viewmodelSunDepthRemap,
  };
}
export type ViewmodelLightingUniforms = ReturnType<typeof viewmodelLightingUniforms>;

export interface WeaponDisplayUniformNodes {
  readonly statTrakCount: UniformNode<number>;
  readonly nameTagText: TextureNode;
  readonly hasNameTagText: UniformNode<boolean>;
}

/* ── Reusable TSL shading functions ─────────────────────────────────────── */

const tslMapToSource = Fn(([world]: [Node<'vec3'>]): Node<'vec3'> => vec3(world.x, world.z.negate(), world.y));

const tslMappedSurfaceNormal = Fn(
  ([encoded, surfaceUv, n, dx, dy]: [Node<'vec2'>, Node<'vec2'>, Node<'vec3'>, Node<'vec3'>, Node<'vec3'>]): Node<'vec3'> => {
    const hemi = vec2(encoded.x.add(encoded.y).sub(256 / 255), encoded.y.sub(encoded.x));
    const mapN = vec3(hemi, float(1.0).sub(abs(hemi.x)).sub(abs(hemi.y)));
    const du = dFdx(surfaceUv);
    const dv = dFdy(surfaceUv);
    const det = du.x.mul(dv.y).sub(du.y.mul(dv.x));
    const tangent = dx.mul(dv.y).sub(dy.mul(du.y));
    const length2 = dot(tangent, tangent);
    const valid = abs(det).greaterThan(0.0).and(length2.greaterThan(0.0));
    const handedness = sign(det);
    const orthoTangent = tangent.mul(handedness.mul(inverseSqrt(max(length2, 1e-12))));
    const bitangent = cross(n, orthoTangent).mul(handedness);
    const mapped = normalize(orthoTangent.mul(mapN.x).add(bitangent.mul(mapN.y)).add(n.mul(mapN.z)));
    return select(valid, mapped, n);
  },
);

const tslOctahedronUv = Fn(([direction]: [Node<'vec3'>]): Node<'vec2'> => {
  const denom = max(dot(abs(direction), vec3(1.0)), 1e-5);
  const p = direction.div(denom);
  const signs = select(p.xy.greaterThanEqual(0.0), vec2(1.0), vec2(-1.0));
  const folded = vec2(1.0).sub(abs(p.yx)).mul(signs);
  const oct = select(p.z.lessThan(0.0), folded, p.xy);
  return oct.mul(0.375).add(0.5);
});

const tslPlayerFresnel = Fn(([f0, cosine]: [Node<'vec3'>, Node<'float'>]): Node<'vec3'> => {
  return mix(f0, vec3(1.0), pow(float(1.0).sub(cosine), 5.0));
});

const tslMapEnvironmentFresnel = Fn(
  ([f0, noV, roughness]: [Node<'vec3'>, Node<'float'>, Node<'float'>]): Node<'vec3'> => {
    const grazing = float(1.0).sub(clamp(noV, 0.0, 1.0));
    const sq = grazing.mul(grazing);
    return f0.add(max(vec3(float(1.0).sub(roughness)), f0).sub(f0).mul(sq).mul(sq).mul(grazing));
  },
);

const tslMapSpecularDirection = Fn(
  ([n, view, roughness]: [Node<'vec3'>, Node<'vec3'>, Node<'float'>]): Node<'vec3'> => {
    const alpha = roughness.mul(roughness);
    const smoothness = float(1.0).sub(alpha);
    return normalize(mix(n, reflect(view.negate(), n), smoothness.mul(sqrt(max(smoothness, 0.0)).add(alpha))));
  },
);

const tslComputeSpecularAO = Fn(
  ([noV, ao, roughness]: [Node<'float'>, Node<'float'>, Node<'float'>]): Node<'float'> => {
    return clamp(pow(max(noV.add(ao), 0.0), exp2(roughness.mul(-16.0).sub(1.0))).sub(1.0).add(ao), 0.0, 1.0);
  },
);

const tslPlayerDirectCloth = Fn(
  ([noH, noL, noV, roughness]: [Node<'float'>, Node<'float'>, Node<'float'>, Node<'float'>]): Node<'float'> => {
    const roughnessTerm = max(roughness.mul(roughness), 1e-5);
    const cosine = clamp(noV.add(0.001), 0.0, 1.0);
    return float(2.0)
      .add(float(1.0).div(roughnessTerm))
      .mul(pow(max(0.0, float(1.0).sub(noH.mul(noH))), float(0.5).div(roughnessTerm)))
      .div(noL.add(cosine).sub(noL.mul(cosine)))
      .mul(0.12499991804361343)
      .mul(noL);
  },
);

const tslPlayerGgxDistribution = Fn(([noH, roughness]: [Node<'float'>, Node<'float'>]): Node<'float'> => {
  const alpha = max(roughness.mul(roughness), 1e-4);
  const a = noH.mul(alpha);
  const d = min(alpha.div(float(1.0).sub(noH.mul(noH)).add(a.mul(a))), 453.5);
  return d.mul(d);
});

const tslPlayerGgxVisibility = Fn(
  ([noL, noV, roughness]: [Node<'float'>, Node<'float'>, Node<'float'>]): Node<'float'> => {
    const k = roughness.add(1.0).mul(roughness.add(1.0)).mul(0.125);
    return float(0.25).div(max(mix(noL, 1.0, k).mul(mix(noV, 1.0, k)), 1e-4));
  },
);

const tslMapFogHeightAmount = Fn(([height, altitude]: [Node<'vec3'>, Node<'float'>]): Node<'float'> => {
  const amount = clamp(pow(max(height.x.add(height.y.mul(altitude)), 0.0), max(height.z, 1e-5)), 0.0, 1.0);
  return select(height.z.greaterThan(0.0), amount, float(1.0));
});

const tslLocalLightSoftEdge = Fn(
  ([p, core, roundness]: [Node<'vec2'>, Node<'vec2'>, Node<'float'>]): Node<'float'> => {
    const result = float(0.0).toVar();
    If(roundness.equal(0.0), () => {
      const t = vec2(1.0).sub(smoothstep(core, max(vec2(1.0), core.add(0.00001)), p));
      result.assign(t.x.mul(t.y));
    }).Else(() => {
      const power = float(2.0).div(roundness);
      const outer = pow(max(p, vec2(0.0)), vec2(power));
      const outerDist = pow(max(outer.x.add(outer.y), 1e-30), float(-1.0).div(power));
      const inner = pow(max(core.yx.mul(p), vec2(0.0)), vec2(power));
      const innerDist = core.x.mul(core.y).mul(pow(max(inner.x.add(inner.y), 1e-30), float(-1.0).div(power)));
      result.assign(
        select(
          innerDist.lessThan(outerDist),
          float(1.0).sub(smoothstep(innerDist, outerDist, float(1.0))),
          select(outerDist.greaterThan(1.0), float(1.0), float(0.0)),
        ),
      );
    });
    return result;
  },
);

const STICKER_LUMA = vec3(0.2125, 0.7154, 0.0721);

const tslStickerFit = Fn(
  ([rgb, levels, boost, boostFactor]: [Node<'vec3'>, Node<'vec3'>, Node<'float'>, Node<'float'>]): Node<'vec3'> => {
    const luma = dot(clamp(rgb.mul(boost), 0.0, 1.0), STICKER_LUMA);
    const hue = normalize(max(vec3(0.0003), rgb)).mul(1.06);
    const brightness = pow(max(rgb.x, max(rgb.y, rgb.z)).mul(boost), levels.y);
    const minLuma = hue.mul(levels.x.mul(1.732).div(max(length(hue).mul(dot(hue, STICKER_LUMA)), 1e-6)));
    const fitted = max(minLuma, hue.mul(mix(levels.x, levels.z, clamp(brightness, 0.0, 1.0)))).toVar();
    fitted.assign(
      mix(fitted, min(vec3(levels.z), fitted.add(luma.mul(boost))), max(0.0, boost.sub(1.0)).mul(boostFactor)),
    );
    return mix(vec3(levels.x), fitted, sqrt(smoothstep(0.0003, levels.x, luma)));
  },
);

const tslStickerFlakeNormal = Fn(([rg]: [Node<'vec2'>]): Node<'vec3'> => {
  const xy = vec2(rg.x.add(rg.y).sub(1.003921627998352), rg.x.sub(rg.y));
  return normalize(vec3(xy, float(1.0).sub(abs(xy.x)).sub(abs(xy.y))));
});

const tslStickerGlint = Fn(([view, n]: [Node<'vec3'>, Node<'vec3'>]): Node<'vec3'> => {
  const wave = sin(reflect(view, n).mul(12.0));
  const peak = max(vec3(0.0), wave.sub(0.9900000095367432)).mul(100.0000991821289);
  const dark = pow(dot(clamp(wave.negate(), 0.0, 1.0), STICKER_LUMA), 4.0);
  const middle = dot(clamp(vec3(0.1499999761581421).sub(wave), 0.0, 1.0), STICKER_LUMA).mul(0.25);
  return vec3(dark.add(middle)).add(peak.add(pow(peak.yzx, vec3(4.0))).mul(3.0));
});

function buildDirectionalActorProbe(nodes: PlayerLightingNodes) {
  const actorProbeBox = (index: Node<'int'>, column: number): Node<'vec4'> =>
    nodes.actorProbeBoxes.load(ivec2(int(column), index));

  return Fn(([worldPos, worldNormal]: [Node<'vec3'>, Node<'vec3'>]): Node<'vec4'> => {
    const lighting = vec4(0.5, 0.5, 0.5, 1.0).toVar();
    If(nodes.actorProbeBoxCount.greaterThan(0), () => {
      const p = vec4(worldPos.x, worldPos.z.negate(), worldPos.y, 1.0);
      const selected = int(0).toVar();
      const boxUv = vec3(0.0).toVar();
      const nearest = float(1e30).toVar();
      Loop({ start: int(0), end: int(64), type: 'int', condition: '<' }, ({ i }) => {
        If(i.greaterThanEqual(nodes.actorProbeBoxCount), () => {
          Break();
        });
        const q = vec3(
          dot(p, actorProbeBox(i, 0)),
          dot(p, actorProbeBox(i, 1)),
          dot(p, actorProbeBox(i, 2)),
        );
        const outside = q.sub(clamp(q, 0.0, 1.0));
        const outsideSq = dot(outside, outside);
        If(outsideSq.equal(0.0), () => {
          selected.assign(i);
          boxUv.assign(q);
          Break();
        });
        const scaled = outside.mul(actorProbeBox(i, 3).xyz);
        const distSq = dot(scaled, scaled);
        If(distSq.lessThan(nearest), () => {
          nearest.assign(distSq);
          selected.assign(i);
          boxUv.assign(q);
        });
      });

      const size = actorProbeBox(selected, 5).xyz;
      const texel = actorProbeBox(selected, 4).xyz.add(clamp(boxUv.mul(size), vec3(0.5), size.sub(0.5)));
      const n = vec3(worldNormal.x, worldNormal.z.negate(), worldNormal.y);
      const faceSize = nodes.actorProbeFaceSize;
      const negY = select(n.lessThan(0.0), vec3(faceSize.y), vec3(0.0));
      const invSize = vec3(1.0).div(max(faceSize.mul(vec3(3.0, 2.0, 1.0)), vec3(1.0)));
      const cx = nodes.actorProbeCube.sample(texel.add(vec3(0.0, negY.x, 0.0)).mul(invSize)).rgb;
      const cy = nodes.actorProbeCube.sample(texel.add(vec3(faceSize.x, negY.y, 0.0)).mul(invSize)).rgb;
      const cz = nodes.actorProbeCube.sample(texel.add(vec3(faceSize.x.mul(2.0), negY.z, 0.0)).mul(invSize)).rgb;
      const sun = nodes.actorProbeSun.sample(texel.div(max(faceSize, vec3(1.0)))).r;
      lighting.assign(vec4(cx.mul(n.x).mul(n.x).add(cy.mul(n.y).mul(n.y)).add(cz.mul(n.z).mul(n.z)), sun));
    }).ElseIf(nodes.hasActorProbes, () => {
      const source = tslMapToSource(worldPos);
      const uvw = source.sub(nodes.probeOrigin).mul(nodes.probeInvSize).add(nodes.probeHalfTexel);
      const probe = nodes.actorProbes.sample(uvw);
      lighting.assign(vec4(probe.rgb.mul(probe.rgb).mul(4.0), probe.a));
    });
    return lighting;
  });
}

function buildLocalReflection(nodes: PlayerLightingNodes) {
  const iblEntry = (index: Node<'int'>): Node<'vec4'> =>
    nodes.mapIblLookup.load(ivec2(bitAnd(index, 1023), shiftRight(index, 10)));

  const sampleSky = Fn(([direction, lod]: [Node<'vec3'>, Node<'float'>]): Node<'vec3'> => {
    const out = vec3(0.0).toVar();
    If(nodes.mapHasSky, () => {
      const v = tslMapToSource(direction);
      const rotated = vec3(
        nodes.skyYaw.x.mul(v.x).add(nodes.skyYaw.y.mul(v.y)),
        nodes.skyYaw.y.negate().mul(v.x).add(nodes.skyYaw.x.mul(v.y)),
        v.z,
      );
      out.assign(nodes.skyCube.sample(rotated).level(clamp(lod, 0.0, nodes.mapSkyMaxLod)).rgb.mul(nodes.skyIntensity));
    });
    return out;
  });

  return Fn(([worldPos, worldReflectDir, rawRoughness]: [Node<'vec3'>, Node<'vec3'>, Node<'float'>]): Node<'vec3'> => {
    const roughness = clamp(rawRoughness, 0.0, 1.0);
    const result = vec3(0.0).toVar();
    const remaining = float(1.0).toVar();

    If(nodes.mapHasLocalIbl, () => {
      const p = tslMapToSource(worldPos);
      const dir = tslMapToSource(worldReflectDir);
      const cell = floor(p.sub(nodes.mapIblOrigin).div(max(nodes.mapIblCell, 1e-5)));
      const inBounds = cell.x.greaterThanEqual(0.0)
        .and(cell.y.greaterThanEqual(0.0))
        .and(cell.z.greaterThanEqual(0.0))
        .and(cell.x.lessThan(nodes.mapIblGrid.x))
        .and(cell.y.lessThan(nodes.mapIblGrid.y))
        .and(cell.z.lessThan(nodes.mapIblGrid.z));

      If(inBounds, () => {
        const cellIndex = int(cell.x.add(nodes.mapIblGrid.x.mul(cell.y.add(nodes.mapIblGrid.y.mul(cell.z)))));
        const header = iblEntry(cellIndex);
        const overflow = vec4(0.0).toVar();
        const samples = int(0).toVar();
        const count = int(header.x);

        Loop({ start: int(0), end: int(16), type: 'int', condition: '<' }, ({ i }) => {
          If(i.greaterThanEqual(count), () => {
            Break();
          });
          const probe = int(0).toVar();
          If(i.lessThan(2), () => {
            probe.assign(int(select(i.equal(0), header.z, header.w)));
          }).Else(() => {
            const lane = bitAnd(i.sub(2), 3);
            If(lane.equal(0), () => {
              overflow.assign(iblEntry(int(header.y).add(shiftRight(i.sub(2), 2))));
            });
            const laneVal = select(
              lane.equal(0),
              overflow.x,
              select(lane.equal(1), overflow.y, select(lane.equal(2), overflow.z, overflow.w)),
            );
            probe.assign(int(laneVal));
          });

          const at = nodes.mapIblFirstProbe.add(probe.mul(8));
          const low = iblEntry(at.add(3));
          const high = iblEntry(at.add(4));
          const axisAligned = low.w.lessThan(0.0);
          const worldToBox = mat3(1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0).toVar();
          const q = p.toVar();

          If(axisAligned.not(), () => {
            const rx = iblEntry(at);
            const ry = iblEntry(at.add(1));
            const rz = iblEntry(at.add(2));
            worldToBox.assign(transpose(mat3(rx.xyz, ry.xyz, rz.xyz)));
            q.assign(worldToBox.mul(p).add(vec3(rx.w, ry.w, rz.w)));
          });

          const inside = min(q.sub(low.xyz), high.xyz.sub(q));
          If(min(inside.x, min(inside.y, inside.z)).lessThan(0.0), () => {
            Continue();
          });

          const capture = select(axisAligned, iblEntry(at), vec4(0.0));
          const separateProjection = capture.w.equal(0.0);
          const boxMin = select(separateProjection, iblEntry(at.add(5)), low);
          const boxMax = select(separateProjection, iblEntry(at.add(6)), high);
          const invFade = select(axisAligned, iblEntry(at.add(1)).xyz, vec3(high.w, boxMin.w, boxMax.w));
          const edge = clamp(inside.mul(invFade), 0.0, 1.0);
          const weight = min(edge.x, min(edge.y, edge.z));
          If(weight.lessThanEqual(0.0), () => {
            Continue();
          });

          const corrected = dir.toVar();
          If(roughness.lessThan(0.8), () => {
            const ray = select(axisAligned, dir, worldToBox.mul(dir));
            const invSign = select(ray.greaterThanEqual(0.0), vec3(1.0), vec3(-1.0));
            const inv = invSign.div(max(abs(ray), vec3(1e-5)));
            const a = boxMin.xyz.sub(q).mul(inv);
            const b = boxMax.xyz.sub(q).mul(inv);
            const enter = min(a, b);
            const exit = max(a, b);
            const distance = min(exit.x, min(exit.y, exit.z));
            If(distance.greaterThanEqual(max(0.0, max(enter.x, max(enter.y, enter.z)))), () => {
              const hit = q.add(ray.mul(distance)).sub(capture.xyz);
              If(dot(hit, hit).greaterThan(1e-5), () => {
                const hitDir = select(axisAligned, hit, transpose(worldToBox).mul(hit));
                const blend = select(
                  roughness.greaterThan(0.65),
                  mix(normalize(hitDir), dir, smoothstep(0.65, 0.8, roughness)),
                  hitDir,
                );
                corrected.assign(blend);
              });
            });
          });

          const slice = select(axisAligned, low.w.negate().sub(1.0), low.w);
          const cols = max(nodes.mapIblColumns, 1.0);
          const tile = vec2(mod(slice, cols), floor(slice.div(cols)));
          const atlasUv = tile.add(tslOctahedronUv(corrected)).div(cols);
          const sampleColor = nodes.mapIblAtlas.sample(atlasUv).level(roughness.mul(3.0)).rgb;

          result.addAssign(remaining.mul(weight).mul(sampleColor));
          remaining.mulAssign(float(1.0).sub(weight));
          samples.addAssign(1);
          If(samples.equal(2).or(remaining.lessThan(0.01)), () => {
            Break();
          });
        });
      });
    });

    If(remaining.greaterThan(0.0), () => {
      result.addAssign(remaining.mul(sampleSky(worldReflectDir, roughness.mul(nodes.mapSkyMaxLod))));
    });
    return result;
  });
}

function buildApplyMapFog(nodes: PlayerLightingNodes) {
  return Fn(([radiance, worldPos, eye]: [Node<'vec3'>, Node<'vec3'>, Node<'vec3'>]): Node<'vec3'> => {
    const ray = worldPos.sub(eye);
    const distance = length(ray).mul(nodes.mapFogWorldScale);
    const altitude = worldPos.y.mul(nodes.mapFogWorldScale).add(nodes.mapFogWorldOrigin.y);
    const gradient = float(0.0).toVar();
    If(nodes.mapGradientFog.z.greaterThan(0.0), () => {
      const t = clamp(nodes.mapGradientFog.x.add(nodes.mapGradientFog.y.mul(distance)), 0.0, 1.0);
      gradient.assign(
        pow(t, max(nodes.mapGradientFog.w, 1e-5))
          .mul(tslMapFogHeightAmount(nodes.mapGradientFogHeight, altitude))
          .mul(nodes.mapGradientFog.z),
      );
    });
    const scatter = nodes.mapGradientFogColor.mul(gradient).toVar();
    const transmittance = float(1.0).sub(gradient).toVar();

    const distanceInput = nodes.mapCubemapFog.x.add(nodes.mapCubemapFog.y.mul(distance));
    If(nodes.mapCubemapFogAlpha.greaterThan(0.0).and(distanceInput.greaterThan(0.0)).and(distance.greaterThan(0.0)), () => {
      const heightAmount = tslMapFogHeightAmount(nodes.mapCubemapFogHeight, altitude);
      If(heightAmount.greaterThan(0.0), () => {
        const rawAmount = clamp(pow(distanceInput, max(nodes.mapCubemapFog.z, 1e-5)), 0.0, 1.0).mul(heightAmount);
        const opacity = rawAmount.mul(nodes.mapCubemapFogAlpha);
        const lod = nodes.mapFogCubeMaxLod.mul(clamp(float(1.0).sub(rawAmount.mul(nodes.mapCubemapFogLod)), 0.0, 1.0));
        const dir = normalize(nodes.mapFogWorldToCube.mul(ray));
        const cubeSample = nodes.mapFogCube.sample(dir).level(lod).rgb.mul(nodes.mapFogCubeIntensity);
        scatter.assign(mix(scatter, cubeSample, opacity));
        transmittance.mulAssign(float(1.0).sub(opacity));
      });
    });

    return radiance.mul(transmittance).add(scatter);
  });
}

function buildDynamicPointLights(nodes: PlayerLightingNodes) {
  return Fn(([worldPos, worldNormal]: [Node<'vec3'>, Node<'vec3'>]): Node<'vec3'> => {
    const light = vec3(0.0).toVar();
    Loop({ start: int(0), end: int(MUZZLE_LIGHT_SLOTS), type: 'int', condition: '<' }, ({ i }) => {
      If(i.greaterThanEqual(nodes.dynamicPointCount), () => {
        Break();
      });
      const pr = nodes.dynamicPointPosRadius.element(i);
      const toLight = pr.xyz.sub(worldPos);
      const d2 = dot(toLight, toLight);
      const r2 = pr.w.mul(pr.w);
      If(d2.lessThan(r2), () => {
        const ci = nodes.dynamicPointColorIntensity.element(i);
        const radial = max(0.0, float(1.0).sub(d2.div(max(r2, 1e-6))));
        const facing = max(0.0, dot(worldNormal, toLight).mul(inverseSqrt(max(d2, 0.01))));
        light.addAssign(ci.rgb.mul(ci.w.mul(facing).mul(radial).mul(radial).div(float(1.0).add(d2.mul(0.002)))));
      });
    });
    return light;
  });
}

function buildBakedLocalLights(nodes: PlayerLightingNodes) {
  const lightTexel = (light: Node<'int'>, field: number): Node<'vec4'> =>
    nodes.localLightData.load(ivec2(int(field), light));

  const cookieTexel = (layer: Node<'int'>, px: Node<'int'>, py: Node<'int'>): Node<'vec3'> => {
    const texel = px.add(py.mul(COOKIE_EDGE));
    const col = texel.mod(LIGHT_TEXELS);
    const row = int(MAX_BAKED_LOCAL_LIGHTS).add(layer.sub(1).mul(COOKIE_ROWS)).add(texel.div(LIGHT_TEXELS));
    return nodes.localLightData.load(ivec2(col, row)).rgb;
  };

  const projectCookie = Fn(([layer, ndc]: [Node<'int'>, Node<'vec2'>]): Node<'vec3'> => {
    const projected = vec2(ndc.x.negate(), ndc.y);
    const uvCoord = projected.mul(vec2(0.5, -0.5)).add(0.5);
    const p = clamp(uvCoord.mul(COOKIE_EDGE).sub(0.5), 0.0, COOKIE_EDGE - 1);
    const a = ivec2(p);
    const b = min(a.add(ivec2(1, 1)), ivec2(COOKIE_EDGE - 1, COOKIE_EDGE - 1));
    const f = fract(p);
    const c00 = cookieTexel(layer, a.x, a.y);
    const c10 = cookieTexel(layer, b.x, a.y);
    const c01 = cookieTexel(layer, a.x, b.y);
    const c11 = cookieTexel(layer, b.x, b.y);
    return mix(mix(c00, c10, f.x), mix(c01, c11, f.x), f.y);
  });

  // Returns combined local lighting: baseDiffuse * localDiffuse + localSpecular * specularScale.
  return Fn(
    ([worldPosition, normal, viewDirection, roughness, f0, baseDiffuse, specularScale]: [
      Node<'vec3'>,
      Node<'vec3'>,
      Node<'vec3'>,
      Node<'float'>,
      Node<'vec3'>,
      Node<'vec3'>,
      Node<'float'>,
    ]): Node<'vec3'> => {
      const totalDiffuse = vec3(0.0).toVar();
      const totalSpecular = vec3(0.0).toVar();
      const noV = clamp(dot(normal, viewDirection), 0.0, 1.0);

      Loop({ start: int(0), end: int(MAX_BAKED_LOCAL_LIGHTS), type: 'int', condition: '<' }, ({ i }) => {
        If(i.greaterThanEqual(nodes.localLightCount), () => {
          Break();
        });
        const weight = nodes.localLightWeight.element(i);
        If(weight.lessThanEqual(0.0), () => {
          Continue();
        });
        const p = vec4(worldPosition, 1.0);
        const outsideIllum = abs(dot(lightTexel(i, 8), p)).greaterThan(1.0)
          .or(abs(dot(lightTexel(i, 9), p)).greaterThan(1.0))
          .or(abs(dot(lightTexel(i, 10), p)).greaterThan(1.0));
        If(outsideIllum, () => {
          Continue();
        });

        const colour = lightTexel(i, 1);
        const origin = lightTexel(i, 0);
        const axis = lightTexel(i, 2);
        const delta = worldPosition.sub(origin.xyz);
        const flags = lightTexel(i, 11);
        const gates = int(flags.w);
        const cookieLayer = shiftRight(gates, 2);

        const lightDir = vec3(0.0).toVar();
        const cookie = vec3(1.0).toVar();
        const attenuation = float(0.0).toVar();

        If(axis.w.equal(0.0), () => {
          // Barn light
          const depthVal = dot(delta, axis.xyz);
          If(depthVal.greaterThan(0.0).and(depthVal.lessThan(origin.w)), () => {
            const right = lightTexel(i, 3);
            const up = lightTexel(i, 4);
            const projection = lightTexel(i, 5).xyz;
            const nearPlane = projection.x;
            const invProj = select(nearPlane.greaterThan(0.0), nearPlane.div(nearPlane.add(depthVal)), float(1.0));
            const ndc = vec2(dot(delta, right.xyz), dot(delta, up.xyz))
              .sub(projection.yz.mul(depthVal))
              .mul(invProj)
              .div(max(vec2(right.w, up.w), vec2(1e-6)));
            const xy = abs(ndc);
            If(max(xy.x, xy.y).lessThan(1.0), () => {
              const edges = lightTexel(i, 6);
              const z = select(
                nearPlane.greaterThan(0.0),
                depthVal.mul(nearPlane.add(origin.w)).div(origin.w.mul(nearPlane.add(depthVal))),
                depthVal.div(origin.w),
              );
              const farFade = select(edges.z.greaterThan(0.0), smoothstep(0.0, 1.0, float(1.0).sub(z).mul(edges.z)), float(1.0));
              const nearFade = select(edges.w.greaterThan(0.0), smoothstep(0.0, 1.0, z.mul(edges.w)), float(1.0));
              const fade = farFade.mul(nearFade);
              If(cookieLayer.greaterThan(0), () => {
                cookie.assign(projectCookie(cookieLayer, ndc));
              }).Else(() => {
                cookie.assign(vec3(tslLocalLightSoftEdge(xy, edges.xy, lightTexel(i, 7).z)));
              });
              const beam = axis.xyz.add(right.xyz.mul(projection.y)).add(up.xyz.mul(projection.z));
              If(nearPlane.equal(0.0), () => {
                lightDir.assign(normalize(beam.negate()));
                attenuation.assign(fade);
              }).Else(() => {
                const offset = beam.mul(nearPlane);
                const ray = delta.negate().sub(offset);
                const distSq = dot(ray, ray);
                lightDir.assign(ray.mul(inverseSqrt(max(distSq, 1e-8))));
                attenuation.assign(fade.div(max(distSq, dot(offset, offset))));
              });
            });
          });
        }).Else(() => {
          // Omni / Rect / Spot light
          const distSq = dot(delta, delta);
          If(distSq.lessThan(origin.w.mul(origin.w)).and(distSq.greaterThanEqual(1e-8)), () => {
            const dist = sqrt(distSq);
            lightDir.assign(delta.negate().div(dist));
            const cone = lightTexel(i, 7).xy;
            const angle = cone.x.toVar();
            If(cone.y.notEqual(0.0), () => {
              const halfSegment = lightTexel(i, 5).w;
              const axisRay = delta.toVar();
              If(halfSegment.greaterThan(0.0), () => {
                const right = lightTexel(i, 3).xyz;
                axisRay.subAssign(right.mul(clamp(dot(delta, right), halfSegment.negate(), halfSegment)));
              });
              angle.assign(clamp(cone.x.add(cone.y.mul(dot(axis.xyz, axisRay)).mul(inverseSqrt(max(dot(axisRay, axisRay), 1e-8)))), 0.0, 1.0));
            });
            If(axis.w.equal(3.0), () => {
              const clampedDist = max(dist, 1.0);
              attenuation.assign(angle.div(max(dot(flags.xyz, vec3(1.0, clampedDist, clampedDist.mul(clampedDist))), 1.0)));
            }).Else(() => {
              const skirt = lightTexel(i, 6).z;
              const fade = select(skirt.greaterThan(0.0), smoothstep(0.0, 1.0, float(1.0).sub(dist.div(origin.w)).mul(skirt)), float(1.0));
              attenuation.assign(angle.mul(fade).div(max(distSq, 1.0)));
            });
          });
        });

        If(attenuation.lessThanEqual(0.0), () => {
          Continue();
        });

        // Rect cookie projection
        const rectRejected = float(0.0).toVar();
        If(axis.w.equal(2.0).and(cookieLayer.greaterThan(0)), () => {
          const right = lightTexel(i, 3);
          const up = lightTexel(i, 4);
          If(right.w.greaterThan(0.0).and(up.w.greaterThan(0.0)), () => {
            const ndc = vec2(dot(delta, right.xyz), dot(delta, up.xyz)).div(vec2(right.w, up.w));
            If(dot(delta, axis.xyz).lessThanEqual(0.0).or(abs(ndc.x).greaterThanEqual(1.0)).or(abs(ndc.y).greaterThanEqual(1.0)), () => {
              rectRejected.assign(1.0);
            }).Else(() => {
              cookie.assign(projectCookie(cookieLayer, ndc));
            });
          });
        });
        If(rectRejected.greaterThan(0.5), () => {
          Continue();
        });

        const noL = clamp(dot(normal, lightDir), 0.0, 1.0);
        If(noL.lessThanEqual(0.0), () => {
          Continue();
        });

        const incident = colour.rgb.mul(cookie).mul(attenuation.mul(noL).mul(weight));
        If(bitAnd(gates, 1).notEqual(0), () => {
          totalDiffuse.addAssign(incident);
        });
        If(bitAnd(gates, 2).notEqual(0), () => {
          const halfSum = lightDir.add(viewDirection);
          const halfVector = halfSum.mul(inverseSqrt(max(dot(halfSum, halfSum), 1e-8)));
          const noH = clamp(dot(normal, halfVector), 0.0, 1.0);
          const voH = clamp(dot(viewDirection, halfVector), 0.0, 1.0);
          const perceptual = clamp(max(roughness, lightTexel(i, 7).w), 0.04, 1.0);
          const alpha = perceptual.mul(perceptual);
          const k = min(alpha.div(float(1.0).sub(noH.mul(noH)).add(alpha.mul(alpha).mul(noH).mul(noH))), 453.5);
          const g = perceptual.add(1.0).mul(perceptual.add(1.0)).mul(0.125);
          const smith = float(0.25).div(max(mix(g, 1.0, noL).mul(mix(g, 1.0, noV)), 0.0001));
          const edge = float(1.0).sub(voH);
          const edge2 = edge.mul(edge);
          const fresnel = f0.add(vec3(1.0).sub(f0).mul(edge2.mul(edge2).mul(edge)));
          totalSpecular.addAssign(incident.mul(fresnel).mul(k.mul(k).mul(smith)));
        });
      });

      return baseDiffuse.mul(totalDiffuse).add(totalSpecular.mul(specularScale));
    },
  );
}

function buildViewmodelSunVisibility(viewmodel: ViewmodelLightingUniforms) {
  return Fn(([sunClip, geometricNoL]: [Node<'vec4'>, Node<'float'>]): Node<'float'> => {
    const visibility = float(1.0).toVar();
    If(viewmodel.hasViewmodelSunShadow.and(geometricNoL.greaterThan(0.0)), () => {
      const ndc = sunClip.xyz.div(max(sunClip.w, 1e-6));
      const uvz = vec3(
        ndc.xy.mul(0.5).add(0.5),
        ndc.z.mul(viewmodel.viewmodelSunDepthRemap.x).add(viewmodel.viewmodelSunDepthRemap.y),
      );
      const dx = dFdx(uvz);
      const dy = dFdy(uvz);
      const inside = uvz.x.greaterThanEqual(0.0).and(uvz.y.greaterThanEqual(0.0)).and(uvz.z.greaterThanEqual(0.0))
        .and(uvz.x.lessThanEqual(1.0)).and(uvz.y.lessThanEqual(1.0)).and(uvz.z.lessThanEqual(1.0));
      If(inside, () => {
        const det = dx.x.mul(dy.y).sub(dx.y.mul(dy.x));
        const rawGrad = vec2(dx.z.mul(dy.y).sub(dx.y.mul(dy.z)), dx.x.mul(dy.z).sub(dx.z.mul(dy.x)));
        const depthGradient = select(abs(det).greaterThan(1e-10), rawGrad.div(det), vec2(0.0));
        const shadowSize = vec2(viewmodel.viewmodelSunShadowNode.size(0));
        const texel = vec2(1.0).div(max(shadowSize, vec2(1.0)));
        const slopeLimit = vec2(viewmodel.viewmodelSunBias.mul(4.0));
        const slope = clamp(depthGradient.mul(texel), slopeLimit.negate(), slopeLimit);
        const bias = viewmodel.viewmodelSunBias.mul(0.12).add(dot(abs(slope), vec2(1.0)).mul(0.5));
        const rotation = float(6.2831853).mul(
          fract(float(52.9829189).mul(fract(dot(screenCoordinate.xy, vec2(0.06711056, 0.00583715))))),
        );
        const axis = vec2(cos(rotation), sin(rotation)).mul(2.5);
        const disk = mat2(axis, vec2(axis.y.negate(), axis.x));

        const sum = float(0.0).toVar();
        for (const [ox, oy] of VIEWMODEL_VOGEL) {
          const offset = disk.mul(vec2(ox, oy));
          const tapUv = clamp(uvz.xy.add(offset.mul(texel)), vec2(0.0), vec2(1.0));
          const refDepth = clamp(uvz.z.add(dot(slope, offset)).sub(bias), 0.0, 1.0);
          sum.addAssign(viewmodel.viewmodelSunShadowNode.sample(tapUv).compare(refDepth));
        }
        visibility.assign(sum.div(VIEWMODEL_PCF_TAPS));
      });
    });
    return visibility;
  });
}

/* ── Public exports ─────────────────────────────────────────────────────── */

export type PlayerTextureLookup = (index: number, srgb: boolean) => Texture;

export type PlayerStickerFinish = {
  readonly levelsBoost: readonly [number, number, number, number];
  readonly sizeAndFit: readonly [number, number, number, number];
} & (
  | { readonly kind: 'holo' }
  | { readonly kind: 'glitter'; readonly flakeLayer: number; readonly colourSize: readonly [number, number] }
);

export interface PlayerStickerLayers {
  readonly data: Texture;
  readonly colour: Texture;
  readonly projectionSize: readonly [number, number];
  readonly finishes: readonly PlayerStickerFinish[];
}

export interface PlayerMaterialFeatures {
  readonly viewmodel: boolean;
  readonly weapon: boolean;
  readonly packedSurface: boolean;
  readonly normal: boolean;
  readonly normalRoughnessInBlue: boolean;
  readonly roughnessMetalness: boolean;
  readonly occlusion: boolean;
  readonly anisotropy: boolean;
  readonly sphericalAnisotropy: boolean;
  readonly skin: boolean;
  readonly eyes: boolean;
  readonly sheen: boolean;
  readonly distanceContrast: boolean;
  readonly stickerFinish: boolean;
  readonly label: SkinnedMaterial['label'];
  readonly unlit: boolean;
}

export type PlayerNodeMaterial = MeshBasicNodeMaterial & {
  readonly playerFeatures: PlayerMaterialFeatures;
  readonly playerLighting: PlayerLightingUniforms;
  readonly playerViewmodel?: ViewmodelLightingUniforms;
};

type PlayerMaterialSource = SkinnedMaterial & { readonly stickerLayers?: PlayerStickerLayers };

export function playerEyeRig(model: SkinnedModel) {
  if (!model.materials.some((material) => material.eyes !== undefined)) return undefined;
  const bones = ['eyeball_l', 'eyeball_r', 'eye_target'].map((name) => model.skeleton.bones.indexOf(name));
  if (bones[0]! < 0 || bones[1]! < 0) return undefined;
  const bind = bones.map((bone) => (bone < 0 ? new Matrix4() : new Matrix4().fromArray(model.inverseBinds, bone * 16).invert()));
  return { bones, bind };
}

export function createPlayerMaterial(
  source: PlayerMaterialSource,
  lookupTexture: PlayerTextureLookup,
  lighting: PlayerLightingUniforms,
  display?: WeaponDisplayUniformNodes,
  viewmodel?: ViewmodelLightingUniforms,
  weapon = false,
  eyeRig?: ReturnType<typeof playerEyeRig>,
): PlayerNodeMaterial {
  const blended = source.alpha === 'blend';
  const baseTexture = source.texture === null ? null : lookupTexture(source.texture, true);
  const isWeaponShader = weapon && !source.normalRoughnessInBlue;
  const isPackedSurface = source.occlusion !== null && source.occlusionChannel === 'b';
  const layers = weapon ? source.stickerLayers : undefined;
  const finishes = layers?.finishes ?? [];
  const hasEyes = source.eyes !== undefined && eyeRig !== undefined;
  const label = display !== undefined ? source.label : null;

  const features: PlayerMaterialFeatures = {
    viewmodel: viewmodel !== undefined,
    weapon: isWeaponShader,
    packedSurface: isPackedSurface,
    normal: source.normal !== null,
    normalRoughnessInBlue: source.normal !== null && source.normalRoughnessInBlue,
    roughnessMetalness: source.roughnessMetalness !== null,
    occlusion: source.occlusion !== null,
    anisotropy: source.anisotropicGloss !== undefined,
    sphericalAnisotropy: source.anisotropicGloss !== undefined && source.sphericalAnisotropy !== undefined,
    skin: source.skinScattering !== undefined,
    eyes: hasEyes,
    sheen: source.sheen !== undefined,
    distanceContrast: source.distanceContrast !== undefined && viewmodel === undefined,
    stickerFinish: layers !== undefined,
    label,
    unlit: source.unlit === true,
  };

  const material = Object.assign(
    new MeshBasicNodeMaterial({
      // Preserve map on alpha-test materials so shadow passes can construct cutout depth materials.
      map: source.alpha === 'test' ? baseTexture : null,
      color: new Color(...source.tint),
      opacity: source.opacity === undefined ? 1 : povIronsightOpacity(source.opacity, 0),
      side: source.twoSided ? DoubleSide : FrontSide,
      transparent: blended,
      depthWrite: !blended,
      alphaTest: source.alpha === 'test' ? source.alphaCutoff : 0,
      blending: source.additive ? AdditiveBlending : NormalBlending,
      toneMapped: false,
    }),
    {
      playerFeatures: features,
      playerLighting: lighting,
      ...(viewmodel !== undefined ? { playerViewmodel: viewmodel } : {}),
    },
  );

  const tintColor = uniform(new Color(...source.tint));
  const baseMapNode = baseTexture !== null ? texture(baseTexture) : null;
  const surfaceUv = uv();

  // Sample base diffuse color + metalness/opacity.
  const sampleBase = Fn((): Node<'vec4'> => {
    const diffuse = vec4(tintColor, materialOpacity).toVar();
    if (baseMapNode !== null) {
      if (display !== undefined && (label === 'statTrak' || label === 'statTrakKnife')) {
        const slot = floor(surfaceUv.x).sub(1.0);
        const digit = mod(floor(display.statTrakCount.div(pow(float(10.0), float(5.0).sub(slot)))), 10.0);
        const digitUv = vec2(fract(surfaceUv.x).add(digit.add(1.0).sub(slot).div(16.0)), fract(surfaceUv.y));
        diffuse.mulAssign(baseMapNode.sample(digitUv));
      } else {
        diffuse.mulAssign(baseMapNode.sample(surfaceUv));
      }
      if (display !== undefined && label === 'nameTag') {
        If(display.hasNameTagText, () => {
          const textColor = display.nameTagText.sample(fract(surfaceUv));
          diffuse.assign(vec4(mix(diffuse.rgb, textColor.rgb, textColor.a), diffuse.a));
        });
      }
    }
    return diffuse;
  });

  const { nodes } = lighting;
  const applyTonemap = Fn(([hdr]: [Node<'vec3'>]): Node<'vec3'> => {
    return select(nodes.mapOutputLinear, hdr, tslMapTonemap(hdr, nodes.toneCurve, nodes.toneRange));
  });

  if (source.unlit === true) {
    const base = sampleBase();
    material.colorNode = applyTonemap(base.rgb);
    material.opacityNode = source.metal === 'alpha' ? materialOpacity : base.a;
    return material;
  }

  // Optional surface texture nodes
  const normalMapNode = source.normal !== null ? texture(lookupTexture(source.normal, false)) : null;
  const rmMapNode = source.roughnessMetalness !== null ? texture(lookupTexture(source.roughnessMetalness, false)) : null;
  const metalnessRange = uniform(new Vector2(source.metalnessRange[0], source.metalnessRange[1]));
  const occlusionMapNode = source.occlusion !== null && !isPackedSurface
    ? texture(lookupTexture(source.occlusion, false))
    : null;
  const anisoMapNode = source.anisotropicGloss !== undefined ? texture(lookupTexture(source.anisotropicGloss, false)) : null;
  const sphericalAnisoVec = source.sphericalAnisotropy !== undefined
    ? uniform(new Vector4(...source.sphericalAnisotropy))
    : null;
  const skinSssMaskNode = source.skinScattering !== undefined ? texture(lookupTexture(source.skinScattering.mask, false)) : null;
  const skinFalloffNode = source.skinScattering !== undefined
    ? texture(lookupTexture(source.skinScattering.diffuseFalloff, true))
    : null;
  const skinCurvatureScale = source.skinScattering !== undefined ? uniform(source.skinScattering.curvatureScale) : null;
  const skinNormalSoftness = source.skinScattering !== undefined
    ? uniform(new Vector3(...source.skinScattering.normalSoftness))
    : null;
  const sheenUniform = source.sheen !== undefined ? uniform(new Vector4(...source.sheen)) : null;
  const metalnessBiasUniform = isWeaponShader ? uniform(source.metalnessTransitionBias) : null;
  const distanceContrastUniform = features.distanceContrast && source.distanceContrast !== undefined
    ? uniform(new Vector4(...source.distanceContrast.averageAlbedo, source.distanceContrast.exposure))
    : null;

  // Sticker layer texture arrays
  const stickerDataNode = layers !== undefined ? texture(layers.data) : null;
  const stickerColourNode = layers !== undefined ? texture(layers.colour) : null;
  const stickerProjectionSize = layers !== undefined ? uniform(new Vector2(...layers.projectionSize)) : null;

  // Eye rig world-space transforms synced per-object from the SkinnedMesh skeleton.
  interface EyeRigNodes {
    readonly albedo: TextureNode;
    readonly mask: TextureNode;
    readonly shape: UniformNode<Vector4>;
    readonly saturation: UniformNode<number>;
    readonly walleye: UniformNode<Vector2>;
    readonly leftBindPos: UniformNode<Vector3>;
    readonly rightBindPos: UniformNode<Vector3>;
    readonly leftWorld: UniformNode<Matrix4>;
    readonly rightWorld: UniformNode<Matrix4>;
    readonly targetPos: UniformNode<Vector3>;
    readonly hasTarget: boolean;
  }
  let eyeNodes: EyeRigNodes | null = null;

  if (hasEyes && source.eyes !== undefined && eyeRig !== undefined) {
    const eyes = source.eyes;
    const [leftBone, rightBone, targetBone] = eyeRig.bones;
    const [leftBind, rightBind, targetBind] = eyeRig.bind;
    const leftWorld = uniform(new Matrix4());
    const rightWorld = uniform(new Matrix4());
    const targetPos = uniform(new Vector3());
    const hasTarget = eyes.pointAtTarget && targetBone! >= 0;

    eyeNodes = {
      albedo: texture(lookupTexture(eyes.albedo, true)),
      mask: texture(lookupTexture(eyes.mask, false)),
      shape: uniform(new Vector4(eyes.radius, eyes.irisSize, eyes.pupilSize, eyes.hueShift)),
      saturation: uniform(eyes.saturation),
      walleye: uniform(new Vector2(eyes.walleye[0], eyes.walleye[1])),
      leftBindPos: uniform(new Vector3().setFromMatrixPosition(leftBind!)),
      rightBindPos: uniform(new Vector3().setFromMatrixPosition(rightBind!)),
      leftWorld,
      rightWorld,
      targetPos,
      hasTarget,
    };

    const scratchTarget = new Vector3();
    leftWorld.onUpdate((frame) => {
      const obj = frame.object;
      if (!(obj instanceof SkinnedMesh)) return;
      const bones = obj.skeleton.bones;
      const leftMatrix = bones[leftBone!]?.matrixWorld;
      const rightMatrix = bones[rightBone!]?.matrixWorld;
      if (leftMatrix !== undefined) {
        leftWorld.value.multiplyMatrices(obj.matrixWorld, leftMatrix).multiply(leftBind!);
      }
      if (rightMatrix !== undefined) {
        rightWorld.value.multiplyMatrices(obj.matrixWorld, rightMatrix).multiply(rightBind!);
      }
      if (hasTarget && targetBone !== undefined) {
        const targetMatrix = bones[targetBone]?.matrixWorld;
        if (targetMatrix !== undefined) {
          scratchTarget.setFromMatrixPosition(targetBind!).applyMatrix4(targetMatrix).applyMatrix4(obj.matrixWorld);
          targetPos.value.copy(scratchTarget);
        }
      }
    }, NodeUpdateType.OBJECT);
  }

  // Varying spherical tangent for brushed metal anisotropy.
  let sphericalTangentVarying: Node<'vec3'> | null = null;
  if (sphericalAnisoVec !== null) {
    const projected = Fn((): Node<'vec3'> => {
      const baseProj = cross(sphericalAnisoVec.xyz, normalLocal).toVar();
      const angle = sphericalAnisoVec.w;
      If(angle.notEqual(0.0), () => {
        baseProj.assign(mix(cross(baseProj, normalLocal), baseProj.mul(sign(angle)), abs(angle)));
      });
      const worldTang = modelWorldMatrix.mul(vec4(baseProj, 0.0)).xyz;
      return viewmodel !== undefined ? viewmodel.viewmodelToWorld.mul(worldTang) : worldTang;
    })();
    sphericalTangentVarying = varying(projected, 'vPlayerSphericalTangent');
  }

  // Viewmodel clip position in sun shadow space.
  const viewmodelSunClip = viewmodel !== undefined
    ? varying(viewmodel.viewmodelSunMatrix.mul(vec4(positionWorld, 1.0)), 'vViewmodelSun')
    : null;

  const evaluateDirectionalProbe = buildDirectionalActorProbe(nodes);
  const sampleLocalReflection = buildLocalReflection(nodes);
  const applyMapFog = buildApplyMapFog(nodes);
  const evaluateDynamicPointLights = buildDynamicPointLights(nodes);
  const evaluateBakedLocalLights = buildBakedLocalLights(nodes);
  const viewmodelSunVisibility = viewmodel !== undefined ? buildViewmodelSunVisibility(viewmodel) : null;

  const shadeFragment = Fn((): Node<'vec4'> => {
    const diffuseSample = sampleBase();
    const playerMetal = (source.metal === 'alpha'
      ? diffuseSample.a.div(max(materialOpacity, 1e-6))
      : float(0.0)).toVar();
    const outAlpha = source.metal === 'alpha' ? materialOpacity : diffuseSample.a;

    // Actor position & normal in map-aligned world directions.
    const rawActorPos = viewmodel !== undefined ? viewmodel.viewmodelToWorld.mul(positionWorld) : positionWorld;
    const rawNormal = viewmodel !== undefined ? viewmodel.viewmodelToWorld.mul(normalWorld) : normalWorld;
    const playerNormal = normalize(rawNormal).toVar();
    if (source.twoSided) playerNormal.mulAssign(faceDirection);

    const probePosition = viewmodel !== undefined
      ? select(nodes.actorProbeBoxCount.greaterThan(0), viewmodel.viewmodelEye, viewmodel.viewmodelWorldAnchor)
      : rawActorPos;
    const surfaceToEye = viewmodel !== undefined ? rawActorPos.negate() : cameraPosition.sub(rawActorPos);
    const worldPosition = viewmodel !== undefined ? viewmodel.viewmodelEye.add(rawActorPos) : rawActorPos;

    const geometricNormal = playerNormal.toVar();
    const occlusion = float(1.0).toVar();
    if (occlusionMapNode !== null) {
      const occTexel = occlusionMapNode.sample(surfaceUv);
      const occVal = source.occlusionChannel === 'r'
        ? occTexel.r
        : source.occlusionChannel === 'g'
          ? occTexel.g
          : source.occlusionChannel === 'a'
            ? occTexel.a
            : occTexel.b;
      occlusion.assign(occVal);
    }

    const playerRoughness = float(0.75).toVar();
    const cloth = float(0.0).toVar();
    if (rmMapNode !== null) {
      const rm = rmMapNode.sample(surfaceUv);
      playerRoughness.assign(rm.r);
      if (source.metal !== 'alpha') {
        playerMetal.assign(mix(metalnessRange.x, metalnessRange.y, rm.g));
      }
      if (isPackedSurface) {
        occlusion.assign(rm.b);
        cloth.assign(rm.a);
      }
    }

    if (normalMapNode !== null) {
      const normalTexel = normalMapNode.sample(surfaceUv).rgb;
      if (source.normalRoughnessInBlue) playerRoughness.assign(normalTexel.b);
      playerNormal.assign(
        tslMappedSurfaceNormal(normalTexel.rg, surfaceUv, playerNormal, dFdx(rawActorPos), dFdy(rawActorPos)),
      );
    }

    const albedo = diffuseSample.rgb.toVar();
    const view = normalize(surfaceToEye);
    const stickerSelfIllumination = vec3(0.0).toVar();

    // Weapon sticker holo & glitter layers
    if (stickerDataNode !== null && stickerColourNode !== null && stickerProjectionSize !== null && finishes.length > 0) {
      const dataArrSize = vec2(stickerDataNode.size(0));
      const colourArrSize = vec2(stickerColourNode.size(0));
      const projScale = stickerProjectionSize.div(max(dataArrSize, vec2(1.0)));

      finishes.forEach((finish, index) => {
        const levelsBoost = uniform(new Vector4(...finish.levelsBoost));
        const sizeAndFit = uniform(new Vector4(...finish.sizeAndFit));
        const layerInt = int(index);
        const filteredMask = stickerDataNode
          .sample(fract(surfaceUv).mul(projScale))
          .depth(layerInt)
          .grad(dFdx(surfaceUv).mul(projScale).mul(0.5), dFdy(surfaceUv).mul(projScale).mul(0.5));

        if (finish.kind === 'holo') {
          const pointCoord = ivec2(fract(surfaceUv).mul(stickerProjectionSize));
          const pointMask = stickerDataNode.load(pointCoord).depth(layerInt);
          const interpolation = select(pointMask.r.greaterThan(0.0), pointMask.a.div(max(pointMask.r, 1e-6)), float(1.0));
          const mask = mix(pointMask.rgb, filteredMask.rgb, interpolation);
          const baseSpecUv = mask.gb.div(max(mask.r, 1e-6));
          const spectrumUv = vec2(
            baseSpecUv.x.add(dot(view, geometricNormal)).add(dot(view, nodes.sunDirection)),
            baseSpecUv.y,
          );
          const spectrumSize = sizeAndFit.xy;
          const scaled = spectrumUv.mul(spectrumSize).div(max(colourArrSize, vec2(1.0)));
          const wrappedY = select(
            sizeAndFit.w.greaterThan(0.0),
            clamp(spectrumUv.y, float(0.5).div(max(spectrumSize.y, 1.0)), float(1.0).sub(float(0.5).div(max(spectrumSize.y, 1.0)))),
            fract(spectrumUv.y),
          );
          const wrapped = vec2(fract(spectrumUv.x), wrappedY).mul(spectrumSize).div(max(colourArrSize, vec2(1.0)));
          const filteredRgb = stickerColourNode
            .sample(wrapped)
            .depth(layerInt)
            .grad(dFdx(scaled).mul(0.5), dFdy(scaled).mul(0.5)).rgb;
          const pointRgb = stickerColourNode.load(ivec2(fract(spectrumUv).mul(spectrumSize))).depth(layerInt).rgb;
          const rgb = mix(pointRgb, filteredRgb, interpolation);
          albedo.addAssign(clamp(tslStickerFit(rgb, levelsBoost.xyz, levelsBoost.w, sizeAndFit.z), 0.0, 1.0).mul(mask.r));
        } else {
          const colourSize = uniform(new Vector2(...finish.colourSize));
          const flakeLayerInt = int(finish.flakeLayer);
          const stickerUv = filteredMask.gb.div(max(filteredMask.r, 1e-6));
          const scale = sizeAndFit.z;
          const flakeSize = sizeAndFit.xy;
          const first = stickerDataNode.load(ivec2(fract(stickerUv.mul(scale)).mul(flakeSize))).depth(flakeLayerInt);
          const secondUv = fract(stickerUv.add(0.5).mul(scale)).mul(flakeSize).div(max(dataArrSize, vec2(1.0)));
          const second = stickerDataNode.sample(secondUv).depth(flakeLayerInt).level(0);
          const colourUv = stickerUv.mul(colourSize).div(max(colourArrSize, vec2(1.0)));
          const rawRgb = stickerColourNode.sample(colourUv).depth(layerInt).bias(-1.0).rgb.toVar();
          const dxUv = dFdx(stickerUv);
          const dyUv = dFdy(stickerUv);
          const rawTangent = dFdx(rawActorPos).mul(dyUv.y).sub(dFdy(rawActorPos).mul(dxUv.y));
          const handedness = sign(dxUv.x.mul(dyUv.y).sub(dxUv.y.mul(dyUv.x)));
          const validGlitter = filteredMask.r.greaterThan(0.0)
            .and(dot(rawTangent, rawTangent).greaterThan(0.0))
            .and(handedness.notEqual(0.0));
          If(validGlitter, () => {
            const tangent = normalize(rawTangent).mul(handedness);
            const tbn = mat3(tangent, cross(geometricNormal, tangent).mul(handedness), geometricNormal);
            const firstN = tslStickerFlakeNormal(first.rg);
            const glintA = tslStickerGlint(view, normalize(tbn.mul(firstN.mul(firstN.z)))).mul(first.a);
            const glintB = tslStickerGlint(view, normalize(tbn.mul(tslStickerFlakeNormal(second.rg)))).mul(second.a);
            If(sizeAndFit.w.greaterThan(0.0), () => {
              rawRgb.assign(tslStickerFit(rawRgb, levelsBoost.xyz, float(1.0), float(0.0)));
            });
            stickerSelfIllumination.addAssign(max(glintA, glintB).mul(rawRgb).mul(levelsBoost.w).mul(filteredMask.r));
          });
        }
      });
    }

    // Raytraced character eyes
    if (eyeNodes !== null) {
      const fromLeft = positionGeometry.sub(eyeNodes.leftBindPos);
      const fromRight = positionGeometry.sub(eyeNodes.rightBindPos);
      const leftEye = dot(fromLeft, fromLeft).lessThanEqual(dot(fromRight, fromRight));
      const eyeMatrix = select(leftEye, eyeNodes.leftWorld, eyeNodes.rightWorld);
      const eyeCenterRaw = eyeMatrix.element(3).xyz;
      const eyeScale = length(eyeMatrix.element(0).xyz);
      const eyeForwardRaw = normalize(eyeMatrix.element(0).xyz).toVar();
      const eyeUpRaw = normalize(eyeMatrix.element(2).xyz).toVar();
      if (eyeNodes.hasTarget) {
        const walleyeAngle = select(leftEye, eyeNodes.walleye.x, eyeNodes.walleye.y).mul(Math.PI / 180);
        const baseGaze = normalize(eyeNodes.targetPos.sub(eyeCenterRaw));
        const gaze = normalize(baseGaze.mul(cos(walleyeAngle)).add(cross(eyeUpRaw, baseGaze).mul(sin(walleyeAngle))));
        const side = normalize(cross(gaze, eyeUpRaw));
        eyeUpRaw.assign(cross(side, gaze));
        eyeForwardRaw.assign(gaze);
      }
      const eyeCenter = viewmodel !== undefined ? viewmodel.viewmodelToWorld.mul(eyeCenterRaw) : eyeCenterRaw;
      const eyeForward = normalize(viewmodel !== undefined ? viewmodel.viewmodelToWorld.mul(eyeForwardRaw) : eyeForwardRaw);
      const eyeUp = normalize(viewmodel !== undefined ? viewmodel.viewmodelToWorld.mul(eyeUpRaw) : eyeUpRaw);

      const eyeMask = eyeNodes.mask.sample(surfaceUv).bias(-0.5).g;
      const eyeOffset = rawActorPos.add(surfaceToEye).sub(eyeCenter);
      const eyeRadius = eyeNodes.shape.x.mul(eyeScale);
      const projection = dot(eyeOffset, view);
      const discriminant = projection.mul(projection).sub(dot(eyeOffset, eyeOffset)).add(eyeRadius.mul(eyeRadius));
      const intersection = projection.sub(sqrt(max(discriminant, 0.0)));
      If(eyeMask.greaterThan(0.0).and(discriminant.greaterThan(0.0)).and(intersection.greaterThan(0.0)), () => {
        const sphereNormal = normalize(eyeOffset.sub(view.mul(intersection)));
        const eyeRight = normalize(cross(eyeUp, eyeForward));
        const rawIris = vec2(dot(sphereNormal, eyeRight), dot(sphereNormal, eyeUp).negate());
        const radial = length(rawIris);
        const iris = rawIris.mul(mix(float(2.0).sub(eyeNodes.shape.y), float(1.0), radial));
        const eyeTexel = eyeNodes.albedo.sample(iris.mul(0.5).add(0.5)).bias(-0.5);
        const grayAxis = vec3(0.577350269);
        const hueAngle = eyeNodes.shape.w;
        const cosH = cos(hueAngle);
        const rotated = eyeTexel.rgb.mul(cosH)
          .add(cross(grayAxis, eyeTexel.rgb).mul(sin(hueAngle)))
          .add(grayAxis.mul(dot(grayAxis, eyeTexel.rgb)).mul(float(1.0).sub(cosH)));
        const irisColor = mix(eyeTexel.rgb, rotated, eyeTexel.a).toVar();
        const gray = dot(irisColor, STICKER_LUMA);
        irisColor.assign(mix(irisColor, mix(vec3(gray), irisColor, eyeNodes.saturation), eyeTexel.a));
        const pupil = smoothstep(eyeNodes.shape.z, eyeNodes.shape.z.add(0.03), radial);
        const facing = dot(eyeForward, sphereNormal);
        const coverage = eyeMask.mul(smoothstep(0.1, 0.3, facing));
        albedo.assign(mix(albedo, irisColor.mul(pupil).mul(max(facing, 0.0)), coverage));
        const cornea = normalize(sphereNormal.sub(eyeForward.mul(0.5)));
        const eyeNormal = normalize(mix(sphereNormal, cornea, eyeTexel.a));
        playerNormal.assign(normalize(mix(playerNormal, eyeNormal, sqrt(max(coverage, 0.0)))));
      });
    }

    // Roughness + Source 2 geometric roughness floor
    const roughnessAxes = (anisoMapNode !== null
      ? anisoMapNode.sample(surfaceUv).rg
      : vec2(playerRoughness, playerRoughness)).toVar();
    const normalDx = dFdx(geometricNormal);
    const normalDy = dFdy(geometricNormal);
    const geometricRoughness = pow(clamp(max(dot(normalDx, normalDx), dot(normalDy, normalDy)), 0.0, 1.0), 0.333);
    roughnessAxes.assign(max(roughnessAxes, vec2(geometricRoughness)));
    playerRoughness.assign(dot(roughnessAxes, vec2(0.5, 0.5)));

    // Directional actor light probe + per-channel skin ambient normal softness
    const probe = evaluateDirectionalProbe(probePosition, playerNormal).toVar();
    const skinMask = (skinSssMaskNode !== null ? skinSssMaskNode.sample(surfaceUv).g : float(0.0));
    if (skinSssMaskNode !== null && skinNormalSoftness !== null) {
      const softScale = viewmodel !== undefined ? float(1.0) : skinMask;
      const sR = skinNormalSoftness.x.mul(softScale);
      const sG = skinNormalSoftness.y.mul(softScale);
      const sB = skinNormalSoftness.z.mul(softScale);
      const pR = select(sR.greaterThan(0.0), evaluateDirectionalProbe(probePosition, normalize(mix(playerNormal, geometricNormal, sR))).x, probe.x);
      const pG = select(sG.greaterThan(0.0), evaluateDirectionalProbe(probePosition, normalize(mix(playerNormal, geometricNormal, sG))).y, probe.y);
      const pB = select(sB.greaterThan(0.0), evaluateDirectionalProbe(probePosition, normalize(mix(playerNormal, geometricNormal, sB))).z, probe.z);
      probe.assign(vec4(pR, pG, pB, probe.a));
    }

    const noL = clamp(dot(playerNormal, nodes.sunDirection), 0.0, 1.0);
    const noV = clamp(dot(playerNormal, view), 0.0, 1.0);

    // Base diffuse & F0
    let baseDiffuse: Node<'vec3'>;
    let dielectric: Node<'vec3'>;
    if (isWeaponShader && metalnessBiasUniform !== null) {
      baseDiffuse = albedo.mul(pow(max(float(1.0).sub(playerMetal), 0.0), metalnessBiasUniform));
      dielectric = vec3(0.02);
    } else {
      baseDiffuse = albedo.mul(float(1.0).sub(playerMetal));
      const sheen = sheenUniform !== null
        ? clamp(sqrt(max(albedo, vec3(0.0))).mul(sheenUniform.rgb).mul(sheenUniform.a), 0.0, 1.0)
        : min(sqrt(max(albedo, vec3(0.0))).mul(0.667), vec3(1.0));
      dielectric = mix(vec3(0.04), sheen, cloth);
    }
    const f0 = mix(dielectric, albedo, playerMetal);

    // Environment BRDF (LUT + multi-scattering + cloth energy lobe)
    const indirectFresnel = vec3(0.0).toVar();
    const diffuseWeight = vec3(1.0).toVar();
    If(nodes.hasPlayerBrdf, () => {
      const lutUv = vec2(playerRoughness, sqrt(max(float(1.0).sub(noV), 0.0))).mul(0.984375).add(0.0078125);
      const endpoints = nodes.brdfLut.sample(lutUv).level(0).rg;
      const single = mix(vec3(endpoints.x), vec3(endpoints.y), f0).toVar();
      If(cloth.greaterThan(0.0), () => {
        const clothNoH = dot(normalize(view.add(playerNormal)), view);
        const rTerm = max(playerRoughness.mul(playerRoughness), 1e-5);
        const clothEnv = float(2.0).add(float(1.0).div(rTerm))
          .mul(pow(max(0.0, float(1.0).sub(clothNoH.mul(clothNoH))), float(0.5).div(rTerm)))
          .mul(0.12499991804361343);
        single.assign(mix(single, f0.mul(clothEnv), cloth));
      });
      const missing = float(1.0).sub(endpoints.y);
      const average = f0.add(vec3(1.0).sub(f0).mul(0.0476190485060215));
      const multiple = single.mul(average).div(max(vec3(1.0).sub(average.mul(missing)), vec3(1e-5))).mul(missing);
      diffuseWeight.assign(mix(vec3(1.0), vec3(1.0).sub(single.add(multiple)), float(1.0).sub(cloth)));
      indirectFresnel.assign(single.add(multiple.mul(float(1.0).sub(cloth))));
    }).Else(() => {
      const fallback = tslMapEnvironmentFresnel(f0, noV, playerRoughness);
      diffuseWeight.assign(vec3(1.0).sub(fallback));
      indirectFresnel.assign(fallback);
    });

    // Indirect diffuse + IBL specular reflection
    const indirect = baseDiffuse.mul(diffuseWeight).mul(probe.rgb).mul(occlusion).toVar();
    If(nodes.mapHasLocalIbl.or(nodes.mapHasSky), () => {
      if (isWeaponShader) {
        const ray = tslMapSpecularDirection(playerNormal, view, playerRoughness);
        const radiance = sampleLocalReflection(worldPosition, ray, sqrt(playerRoughness)).toVar();
        if (viewmodel !== undefined) {
          If(nodes.mapHasLocalIbl.and(nodes.actorProbeBoxCount.greaterThan(0)), () => {
            const luma = vec3(0.2126, 0.7152, 0.0722);
            const captured = dot(sampleLocalReflection(worldPosition, playerNormal, float(1.0)), luma);
            const directional = dot(probe.rgb, luma);
            const maxGain = mix(1.0, 3.0, clamp(playerRoughness.sub(0.2).div(0.8), 0.0, 1.0));
            radiance.mulAssign(min(directional.div(max(captured, 0.01)), maxGain));
          });
        }
        indirect.addAssign(indirectFresnel.mul(radiance).mul(occlusion));
      } else {
        const reflected = sampleLocalReflection(worldPosition, reflect(view.negate(), playerNormal), sqrt(playerRoughness));
        indirect.addAssign(indirectFresnel.mul(reflected).mul(tslComputeSpecularAO(noV, occlusion, playerRoughness)));
      }
    });

    // Direct sun lighting + anisotropic GGX + skin scattering + viewmodel self-shadowing
    const visibility = probe.a.toVar();
    if (viewmodelSunVisibility !== null && viewmodelSunClip !== null) {
      visibility.mulAssign(viewmodelSunVisibility(viewmodelSunClip, clamp(dot(geometricNormal, nodes.sunDirection), 0.0, 1.0)));
    }

    const halfSum = nodes.sunDirection.add(view);
    const halfVector = halfSum.mul(inverseSqrt(max(dot(halfSum, halfSum), 1e-8)));
    const noH = clamp(dot(playerNormal, halfVector), 0.0, 1.0);
    const distribution = tslPlayerGgxDistribution(noH, playerRoughness).toVar();

    if (anisoMapNode !== null) {
      const du = dFdx(surfaceUv);
      const dv = dFdy(surfaceUv);
      const orientation = du.x.mul(dv.y).sub(du.y.mul(dv.x)).toVar();
      const tangent = dFdx(rawActorPos).mul(dv.y).sub(dFdy(rawActorPos).mul(du.y)).toVar();
      if (sphericalTangentVarying !== null) {
        If(dot(sphericalTangentVarying, sphericalTangentVarying).greaterThan(1e-10), () => {
          tangent.assign(sphericalTangentVarying);
          orientation.assign(1.0);
        });
      }
      const bitangentRaw = cross(geometricNormal, tangent);
      const orthoTangent = cross(bitangentRaw, playerNormal).mul(sign(orientation));
      const alpha = max(roughnessAxes.mul(roughnessAxes), vec2(1e-4));
      If(dot(orthoTangent, orthoTangent).greaterThanEqual(1e-10).and(orientation.notEqual(0.0)), () => {
        const tUnit = normalize(orthoTangent);
        const bUnit = cross(playerNormal, tUnit);
        const hLocal = vec3(
          dot(halfVector, tUnit).div(alpha.x),
          dot(halfVector, bUnit).div(alpha.y),
          dot(halfVector, playerNormal),
        );
        const denom = dot(hLocal, hLocal);
        distribution.assign(float(1.0).div(max(denom.mul(denom).mul(alpha.x).mul(alpha.y), 1e-4)));
      });
    }

    const diffuseSun = vec3(noL).toVar();
    if (skinSssMaskNode !== null && skinFalloffNode !== null && skinCurvatureScale !== null && skinNormalSoftness !== null) {
      const dnx = dFdx(geometricNormal);
      const dny = dFdy(geometricNormal);
      const dpx = dFdx(rawActorPos);
      const dpy = dFdy(rawActorPos);
      const curvatureRaw = sqrt(
        dot(dnx, dnx).add(dot(dny, dny)).div(max(dot(dpx, dpx).add(dot(dpy, dpy)), 1e-10)),
      );
      const curvature = clamp(curvatureRaw.mul(skinCurvatureScale).sub(0.0254).div(2.54 - 0.0254), 0.0, 1.0);
      const softNoL = dot(geometricNormal, nodes.sunDirection);
      const scatter = clamp(float(1.0).sub(softNoL), 0.0, 1.0);
      const softness = mix(skinNormalSoftness, vec3(1.0), scatter.mul(scatter));
      const diffR = max(0.0, dot(normalize(mix(playerNormal, geometricNormal, softness.x)), nodes.sunDirection));
      const diffG = max(0.0, dot(normalize(mix(playerNormal, geometricNormal, softness.y)), nodes.sunDirection));
      const diffB = max(0.0, dot(normalize(mix(playerNormal, geometricNormal, softness.z)), nodes.sunDirection));
      const warpUv = vec2(softNoL.mul(0.5).add(0.5), curvature);
      const halfTexel = vec2(0.5).div(max(vec2(skinFalloffNode.size(0)), vec2(1.0)));
      const falloff = skinFalloffNode.sample(clamp(warpUv, halfTexel, vec2(1.0).sub(halfTexel))).level(0).rgb;
      diffuseSun.assign(mix(vec3(noL), clamp(vec3(diffR, diffG, diffB).add(falloff.mul(0.5)).sub(0.25), 0.0, 1.0), skinMask));
    }

    const direct = vec3(0.0).toVar();
    If(visibility.greaterThan(0.0), () => {
      const fresnel = tslPlayerFresnel(f0, clamp(dot(view, halfVector), 0.0, 1.0));
      const ndfVis = distribution.mul(tslPlayerGgxVisibility(noL, noV, max(roughnessAxes.x, roughnessAxes.y))).toVar();
      If(cloth.greaterThan(0.0), () => {
        ndfVis.assign(mix(ndfVis, tslPlayerDirectCloth(dot(playerNormal, halfVector), noL, noV, playerRoughness), cloth));
      });
      const sunEnergy = nodes.sunColor.mul(visibility);
      if (isWeaponShader) {
        const rSum = roughnessAxes.x.add(roughnessAxes.y);
        const rSum2 = rSum.mul(rSum);
        const compensation = vec3(1.0).add(f0.mul(rSum2.mul(rSum2).mul(noV).mul(0.125)));
        direct.assign(
          baseDiffuse.mul(diffuseSun).add(fresnel.mul(ndfVis).mul(noL).mul(compensation).mul(occlusion)).mul(sunEnergy),
        );
      } else if (viewmodel !== undefined && skinSssMaskNode !== null) {
        direct.assign(baseDiffuse.mul(diffuseSun).add(fresnel.mul(ndfVis).mul(noL)).mul(sunEnergy));
      } else {
        direct.assign(
          baseDiffuse.mul(vec3(1.0).sub(fresnel)).mul(diffuseSun).add(fresnel.mul(ndfVis).mul(noL)).mul(sunEnergy),
        );
      }
    });

    // Dynamic point lights + baked local lights
    const pointLight = evaluateDynamicPointLights(worldPosition, playerNormal).toVar();
    if (viewmodel !== undefined && isWeaponShader) {
      pointLight.mulAssign(occlusion);
    }
    const localLighting = evaluateBakedLocalLights(
      worldPosition,
      playerNormal,
      view,
      playerRoughness,
      f0,
      baseDiffuse,
      isWeaponShader ? occlusion : float(1.0),
    );

    const outgoing = indirect
      .add(direct)
      .add(baseDiffuse.mul(pointLight))
      .add(localLighting)
      .add(stickerSelfIllumination)
      .toVar();

    // Character distance contrast boost (400..1400 Source units, world actors only)
    if (distanceContrastUniform !== null) {
      const distanceWeight = smoothstep(400.0, 1400.0, length(surfaceToEye));
      if (blended) {
        outgoing.mulAssign(mix(1.0, distanceContrastUniform.a, distanceWeight));
      } else {
        If(distanceWeight.greaterThan(0.0), () => {
          const exposure = max(dot(distanceContrastUniform.rgb, STICKER_LUMA), max(distanceContrastUniform.a, 0.001));
          const baseHue = distanceContrastUniform.rgb.div(exposure);
          const dark = min(baseHue.r, min(baseHue.g, baseHue.b));
          const bright = max(baseHue.r, max(baseHue.g, baseHue.b));
          const hue = mix(baseHue, vec3(1.0), smoothstep(0.45, 0.55, bright.sub(dark).div(max(bright.add(dark), 0.001))));
          const ambient = clamp(dot(probe.rgb, STICKER_LUMA), 0.0, 1.0);
          const baseLuma = dot(albedo, STICKER_LUMA);
          const gain = float(2.0).add(float(1.0).sub(smoothstep(0.0, 0.5, abs(ambient.mul(exposure).sub(baseLuma)))))
            .mul(0.5)
            .mul(smoothstep(0.0, 1.0, baseLuma.div(exposure)).add(smoothstep(0.0, 0.15, baseLuma.sub(exposure))));
          const contrasted = min(outgoing.mul(hue).mul(gain), vec3(1.0))
            .add(max(outgoing.sub(1.0), vec3(0.0)).mul(distanceContrastUniform.a));
          outgoing.assign(mix(outgoing, contrasted, distanceWeight.mul(0.8)));
        });
      }
    }

    if (label === 'statTrak') {
      outgoing.assign(max(outgoing, diffuseSample.rgb.mul(0.8)));
    }
    if (viewmodel === undefined) {
      outgoing.assign(applyMapFog(outgoing, worldPosition, cameraPosition));
    }

    return vec4(applyTonemap(outgoing), outAlpha);
  })();

  material.colorNode = shadeFragment.rgb;
  material.opacityNode = shadeFragment.a;
  return material;
}
