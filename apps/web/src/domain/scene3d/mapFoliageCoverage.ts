import type { Texture, WebGLRenderer, WebGLRenderTarget } from 'three';

// The HDR scene owns its multisample renderbuffers outside Three.
const externalMultisampleTargets = new WeakSet<WebGLRenderTarget>();

export function registerFoliageMultisampleTarget(target: WebGLRenderTarget): void {
  externalMultisampleTargets.add(target);
}

export function foliageCoverageAvailable(renderer: WebGLRenderer): boolean {
  const target = renderer.getRenderTarget();
  return target === null
    ? renderer.getContextAttributes().antialias === true
    : target.samples > 1 || externalMultisampleTargets.has(target);
}

export function mipCoverageUniforms(texture: Texture, cutoffs: readonly number[]) {
  return {
    mapAlphaCutoffs: { value: new Float32Array(cutoffs) },
    mapAlphaAnisotropy: { value: texture.anisotropy },
  };
}

/** Interpolate the alpha thresholds of the two mips sampled by the texture. */
export const MIP_COVERAGE_GLSL = `
#ifdef USE_ALPHATEST
  #ifdef MAP_ALPHA_MIPS
    uniform float mapAlphaCutoffs[MAP_ALPHA_MIPS];
    uniform float mapAlphaAnisotropy;
  #endif
  #ifdef ALPHA_TO_COVERAGE
    float mapSampleCoverage;
  #endif
  float mapAlphaCutoff() {
    #ifdef MAP_ALPHA_MIPS
      vec2 size = vec2(textureSize(map, 0));
      vec2 x = dFdx(vMapUv) * size, y = dFdy(vMapUv) * size;
      vec2 axes = vec2(dot(x, x), dot(y, y));
      float footprint = max(min(axes.x, axes.y), max(axes.x, axes.y) / (mapAlphaAnisotropy * mapAlphaAnisotropy));
      float lod = clamp(0.5 * log2(max(footprint, 1.0)), 0.0, float(MAP_ALPHA_MIPS - 1));
      int low = int(lod);
      return mix(mapAlphaCutoffs[low], mapAlphaCutoffs[min(low + 1, MAP_ALPHA_MIPS - 1)], fract(lod));
    #else
      return alphaTest;
    #endif
  }
#endif
`;

export const MAP_ALPHA_TEST = `
#ifdef USE_ALPHATEST
  #ifdef MAP_FOLIAGE_SURFACE
    // depth_only_foliage_pc_50_ps 2-0: sample W, compare CB0[0].y, discard.
    if (mapDepthOnly) {
      if (texture2D(map, vMapUv).a < alphaTest) discard;
      gl_FragColor = vec4(0.0, 0.0, 0.0, 1.0);
      return;
    }
  #endif
  float cutoff = mapAlphaCutoff();
  #ifdef ALPHA_TO_COVERAGE
    #ifdef MAP_AUTHORED_ALPHA_EDGE
      #ifdef MAP_LAYER_UVS
        vec2 coverageUv = vLayerUv01.xy;
      #else
        vec2 coverageUv = vMapUv;
      #endif
      float coverage = clamp(0.5 + (diffuseColor.a - cutoff) / max(fwidth(diffuseColor.a), 1e-6), 0.0, 1.0);
      float footprint = clamp(4.0 * length(fwidth(coverageUv)), 0.0, 1.0);
      mapSampleCoverage = mix(coverage, diffuseColor.a, mix(1.0, footprint, mapAlphaEdgeStrength));
      if (mapSampleCoverage < 0.001) discard;
    #else
      mapSampleCoverage = clamp((diffuseColor.a - cutoff) / max(fwidth(diffuseColor.a), 1e-4) + 0.5, 0.0, 1.0);
      if (mapSampleCoverage <= 0.0) discard;
    #endif
  #else
    #ifdef MAP_AUTHORED_ALPHA_EDGE
      if (diffuseColor.a - cutoff < 0.001) discard;
    #else
      if (diffuseColor.a < cutoff) discard;
    #endif
  #endif
  if (mapDepthOnly) { gl_FragColor = vec4(0.0); return; }
#endif
`;
