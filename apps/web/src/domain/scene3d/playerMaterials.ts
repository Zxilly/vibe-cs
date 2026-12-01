import {
  AdditiveBlending, Color, DoubleSide, FrontSide, MeshBasicMaterial, NormalBlending, Vector3, Vector4,
  type Data3DTexture, type IUniform, type Texture,
} from 'three';

import type { SkinnedMaterial } from '../../data/playerAssetBinary';
import { TONEMAP } from './mapSceneShaders';

/** The ambient fill used by static map surfaces without probe data. */
const UNPROBED_AMBIENT = 0.5;

/** A separate set for each renderer, shared by its agents and weapon materials. */
export function playerLightingUniforms() {
  return {
    toneCurve: { value: new Vector4() },
    toneRange: { value: new Vector4() },
    sunDirection: { value: new Vector3() },
    sunColor: { value: new Vector3() },
    actorProbes: { value: null as Data3DTexture | null },
    probeOrigin: { value: new Vector3() },
    probeInvSize: { value: new Vector3() },
    probeHalfTexel: { value: new Vector3() },
    hasActorProbes: { value: false },
  };
}
export type PlayerLightingUniforms = ReturnType<typeof playerLightingUniforms>;

const VERTEX_PARS = 'varying vec3 vPlayerNormal;\nvarying vec3 vActorPosition;\n';
const VERTEX_NORMAL = `
#include <worldpos_vertex>
#ifdef USE_SKINNING
  vPlayerNormal = mat3(modelMatrix) * objectNormal;
#else
  vPlayerNormal = mat3(modelMatrix) * normal;
#endif
vActorPosition = (modelMatrix * vec4(transformed, 1.0)).xyz;
`;
const FRAGMENT_PARS = `${TONEMAP}
uniform vec3 sunDirection;
uniform vec3 sunColor;
uniform highp sampler3D actorProbes;
uniform vec3 probeOrigin;
uniform vec3 probeInvSize;
uniform vec3 probeHalfTexel;
uniform bool hasActorProbes;
#ifdef PLAYER_NAME_TAG
uniform sampler2D nameTagText;
uniform bool hasNameTagText;
#endif
#if defined(PLAYER_STAT_TRAK) || defined(PLAYER_STAT_TRAK_KNIFE)
uniform float statTrakCount;
#endif
varying vec3 vPlayerNormal;
varying vec3 vActorPosition;
`;
// A metal texture's alpha is metalness, never coverage.
const FRAGMENT_ALBEDO = `
#if defined(PLAYER_STAT_TRAK) || defined(PLAYER_STAT_TRAK_KNIFE)
  #ifdef USE_MAP
    // The native display encodes the digit slot 1..6 in the whole U coordinate.
    // Its fractional part points at that slot's atlas cell. The first atlas
    // column is blank, followed by columns 0..9.
    float slot = floor(vMapUv.x) - 1.0;
    float digit = mod(floor(statTrakCount / pow(10.0, 5.0 - slot)), 10.0);
    vec2 digitUV = vec2(fract(vMapUv.x) + (digit + 1.0 - slot) / 16.0, fract(vMapUv.y));
    diffuseColor *= texture2D(map, digitUV);
  #endif
#else
  #include <map_fragment>
#endif
#if defined(PLAYER_NAME_TAG) && defined(USE_MAP)
  if (hasNameTagText) {
    vec4 textColor = texture2D(nameTagText, fract(vMapUv));
    diffuseColor.rgb = mix(diffuseColor.rgb, textColor.rgb, textColor.a);
  }
#endif
#ifdef PLAYER_METAL
  float playerMetal = diffuseColor.a / opacity;
  diffuseColor.a = opacity;
#else
  float playerMetal = 0.0;
#endif
`;
const FRAGMENT_OUTPUT = `
vec3 playerNormal = normalize(vPlayerNormal);
#ifdef DOUBLE_SIDED
  playerNormal *= gl_FrontFacing ? 1.0 : -1.0;
#endif
vec3 actorInSource = vec3(vActorPosition.x, -vActorPosition.z, vActorPosition.y);
vec3 probeUV = (actorInSource - probeOrigin) * probeInvSize + probeHalfTexel;
vec4 probe = hasActorProbes ? texture(actorProbes, probeUV) : vec4(vec3(sqrt(${UNPROBED_AMBIENT} / 4.0)), 1.0);
vec3 irradiance = probe.rgb * probe.rgb * 4.0;
// The game probe contains diffuse ambient, not a specular cube. Use that
// average for the metallic environment and keep the diffuse sun off bare metal.
outgoingLight *= irradiance + (1.0 - playerMetal) * probe.a * sunColor * max(dot(playerNormal, sunDirection), 0.0);
#ifdef PLAYER_STAT_TRAK
  // The regular module is a self-illuminated LED. The knife display is engraved.
  outgoingLight = max(outgoingLight, diffuseColor.rgb * 0.8);
#endif
outgoingLight = mapTonemap(outgoingLight);
#include <opaque_fragment>
`;

export function createPlayerMaterial(
  source: SkinnedMaterial, texture: Texture | null, lighting: PlayerLightingUniforms, display?: Record<string, IUniform>,
): MeshBasicMaterial {
  const blended = source.alpha === 'blend';
  const material = new MeshBasicMaterial({
    map: texture,
    color: new Color(...source.tint),
    side: source.twoSided ? DoubleSide : FrontSide,
    transparent: blended,
    depthWrite: !blended,
    alphaTest: source.alpha === 'test' ? source.alphaCutoff : 0,
    blending: source.additive ? AdditiveBlending : NormalBlending,
  });
  material.defines = { PLAYER_ACTOR: '' };
  if (source.metal === 'alpha') material.defines['PLAYER_METAL'] = '';
  if (display !== undefined && source.label !== null) {
    const define = { statTrak: 'PLAYER_STAT_TRAK', statTrakKnife: 'PLAYER_STAT_TRAK_KNIFE', nameTag: 'PLAYER_NAME_TAG' }[source.label];
    material.defines[define] = '';
  }
  material.onBeforeCompile = (shader) => {
    Object.assign(shader.uniforms, lighting, display);
    shader.vertexShader = VERTEX_PARS + shader.vertexShader.replace('#include <worldpos_vertex>', VERTEX_NORMAL);
    shader.fragmentShader = FRAGMENT_PARS + shader.fragmentShader
      .replace('#include <map_fragment>', FRAGMENT_ALBEDO)
      .replace('#include <opaque_fragment>', FRAGMENT_OUTPUT);
  };
  // One source; Three keys the variants by defines, skinning and map.
  material.customProgramCacheKey = () => 'player-actor';
  return material;
}
