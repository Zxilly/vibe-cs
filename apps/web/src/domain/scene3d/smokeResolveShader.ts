import { SMOKE_MOMENTS } from './smokeMoments';
import { SMOKE_RAY } from './smokeRayShader';

export const SMOKE_VERTEX = `
uniform vec4 clipRect;
void main() {
  gl_Position = vec4(mix(clipRect.xy, clipRect.zw, position.xy), 0., 1.);
}
`;

export const SMOKE_DEPTH_REDUCTION = `
uniform highp sampler2D sourceDepth;
// Match ANGLE's four-component render-target output. R/RG attachments
// keep only their stored channels, so this also applies to the MRT passes.
out vec4 reducedDepth;
void main() {
  ivec2 lo = ivec2(gl_FragCoord.xy) * 2;
  ivec2 hi = min(lo + 1, textureSize(sourceDepth, 0) - 1);
  float depth = max(max(texelFetch(sourceDepth, lo, 0).r, texelFetch(sourceDepth, ivec2(hi.x, lo.y), 0).r),
    max(texelFetch(sourceDepth, ivec2(lo.x, hi.y), 0).r, texelFetch(sourceDepth, hi, 0).r));
  reducedDepth = vec4(depth, 0., 0., 0.);
}
`;

const DEPTH = `
uniform highp sampler2D sceneDepth;
uniform vec2 depthRange;
uniform ivec2 outputOrigin;
uniform ivec2 levelSize;
float viewDepth(float raw) {
  return depthRange.x * depthRange.y / mix(depthRange.y, depthRange.x, raw);
}
float bilateralDepth(float z) {
  return clamp((1. / SMOKE_NEAR - 1. / z) / (1. / SMOKE_NEAR - 1. / SMOKE_FAR), 0., 1.);
}
`;

const REPROJECT = `
uniform highp sampler2D coarseDepth;
uniform highp sampler2D quarterDepth;
uniform highp sampler2D coarseTau;
uniform highp sampler2D coarseColour;
uniform highp sampler2D coarseBounds;
uniform highp sampler2D coarseCoverage;
uniform ivec4 coarseRect;

struct SmokeResolve { float tau; vec4 weighted; vec2 bounds; float coverage; };
const SmokeResolve CLEAR = SmokeResolve(0., vec4(0.), vec2(1., -1.), 0.);

struct SmokeTap { float z; float relative; float tau; vec4 colour; float coverage; };
SmokeTap readSmokeTap(ivec2 tap, float d, inout vec2 bound) {
  bool inRect = all(greaterThanEqual(tap, coarseRect.xy)) && all(lessThan(tap, coarseRect.zw));
  float z = viewDepth(texelFetch(coarseDepth, tap, 0).r);
  float relative = abs(d - bilateralDepth(z)) / max(d, 1e-6);
  float tau = inRect ? texelFetch(coarseTau, tap, 0).r : 0.;
  vec4 colour = vec4(0.);
  if (tau > 0.) {
    colour = texelFetch(coarseColour, tap, 0);
    vec2 interval = texelFetch(coarseBounds, tap, 0).rg;
    bound = vec2(min(bound.x, interval.x), max(bound.y, interval.y));
  }
  float coverage = inRect ? texelFetch(coarseCoverage, tap, 0).r : 0.;
  return SmokeTap(z, relative, tau, colour, coverage);
}

SmokeResolve resolveSmoke(vec2 uv, float dstZ, out bool compatible) {
  ivec2 size = textureSize(coarseDepth, 0);
  vec2 pos = uv * vec2(size) - 0.5;
  ivec2 lo = ivec2(floor(pos));
  vec2 a = fract(pos), b = 1. - a;
  vec4 weights = vec4(b.x * b.y, a.x * b.y, b.x * a.y, a.x * a.y);
  vec2 bound = CLEAR.bounds;
  float d = bilateralDepth(dstZ);
  // Name the four taps so ANGLE can keep their values in registers.
  ivec2 hi = clamp(lo + 1, ivec2(0), size - 1);
  lo = clamp(lo, ivec2(0), size - 1);
  SmokeTap t00 = readSmokeTap(lo, d, bound);
  SmokeTap t10 = readSmokeTap(ivec2(hi.x, lo.y), d, bound);
  SmokeTap t01 = readSmokeTap(ivec2(lo.x, hi.y), d, bound);
  SmokeTap t11 = readSmokeTap(hi, d, bound);
  vec4 relative = vec4(t00.relative, t10.relative, t01.relative, t11.relative);
  vec4 taus = vec4(t00.tau, t10.tau, t01.tau, t11.tau);
  vec4 coverage = vec4(t00.coverage, t10.coverage, t01.coverage, t11.coverage);
  compatible = true;
  if (!any(greaterThan(taus, vec4(0.)))) return CLEAR;

  // The interval branch is valid only when all four taps contain smoke and
  // the destination is behind their farthest ray endpoint.
  if (all(greaterThan(taus, vec4(0.))) && smokeLogDepth(dstZ) > bound.y + 0.0005) relative = vec4(0.);
  float tolerance = 0.0012 - 0.00116 * max((d - 0.97) / 0.03, 0.);
  if (any(greaterThanEqual(relative, vec4(tolerance)))) {
    float sigma = 0.0009 - 0.00084 * max((d - 0.9) / 0.1, 0.);
    vec4 scaled = relative / sigma;
    weights *= exp(-0.5 * scaled * scaled);
    float total = dot(weights, vec4(1.));
    if (total < 1e-5) {
      // Native fallback is the nearest tap. A foreground depth on the wrong
      // side of a smoke interval must request a new ray or resolve to clear.
      SmokeTap nearest = t00;
      if (a.y >= 0.5) {
        nearest = t01;
        if (a.x >= 0.5) nearest = t11;
      } else if (a.x >= 0.5) {
        nearest = t10;
      }
      compatible = abs(dstZ - nearest.z) < 32. || dstZ >= nearest.z;
      if (!compatible || nearest.tau == 0.) return CLEAR;
      return SmokeResolve(nearest.tau, nearest.colour, bound, nearest.coverage);
    }
    weights /= total;
  }
  float tau = dot(taus, weights);
  return SmokeResolve(tau, weights.x * t00.colour + weights.y * t10.colour + weights.z * t01.colour + weights.w * t11.colour,
    tau > 0. ? bound : CLEAR.bounds, dot(coverage, weights));
}


`;

export const SMOKE_PACKET_PASS = `
${SMOKE_MOMENTS}
${DEPTH}
${SMOKE_RAY}
layout(location = 0) out vec4 rayPacket;
layout(location = 1) out vec4 rayBounds;
layout(location = 2) out vec4 rayCoverage;
void main() {
  ivec2 pixel = ivec2(gl_FragCoord.xy);
  vec2 uv = gl_FragCoord.xy / vec2(levelSize);
  vec3 ray = smokeRay(uv);
  float alongZ = -(viewMatrix * vec4(ray, 0.)).z;
  float z = viewDepth(texelFetch(sceneDepth, pixel, 0).r);
  SmokePacket packet = marchSmoke(uv, pixel, levelSize, ray, alongZ, z, depthRange.x);
  rayPacket = vec4(packet.colour * packet.coverage, packet.coverage);
  rayBounds = vec4(packet.bounds, 0., 0.);
  rayCoverage = vec4(packet.rayCoverage, 0., 0., 0.);
}
`;

export const SMOKE_MOMENT_PASS = `
${SMOKE_MOMENTS}
uniform highp sampler2D rayPacket;
uniform highp sampler2D rayBounds;
layout(location = 0) out vec4 tau;
layout(location = 1) out vec4 lower;
layout(location = 2) out vec4 upper;
void main() {
  ivec2 pixel = ivec2(gl_FragCoord.xy);
  vec4 rgba = texelFetch(rayPacket, pixel, 0);
  if (rgba.a < 1e-5) discard;
  SmokePacket packet = SmokePacket(rgba.rgb / rgba.a, rgba.a, texelFetch(rayBounds, pixel, 0).rg, 0.);
  SmokeMoments moments = smokeMoments(packet);
  tau = vec4(moments.tau, 0., 0., 0.);
  lower = vec4(moments.lower, 0., 0.);
  upper = moments.upper;
}
`;

export const SMOKE_COLOUR_PASS = `
${SMOKE_MOMENTS}
uniform highp sampler2D rayPacket;
uniform highp sampler2D rayBounds;
uniform highp sampler2D opticalDepth;
uniform highp sampler2D lowerMoments;
uniform highp sampler2D upperMoments;
out vec4 weighted;
void main() {
  ivec2 pixel = ivec2(gl_FragCoord.xy);
  float tau = texelFetch(opticalDepth, pixel, 0).r;
  if (tau == 0.) {
    weighted = vec4(0.);
    return;
  }
  vec4 rgba = texelFetch(rayPacket, pixel, 0);
  SmokePacket packet = SmokePacket(rgba.rgb / rgba.a, rgba.a, texelFetch(rayBounds, pixel, 0).rg, 0.);
  SmokeMoments moments = SmokeMoments(tau, texelFetch(lowerMoments, pixel, 0).rg, texelFetch(upperMoments, pixel, 0));
  weighted = weightedSmoke(packet, moments);
}
`;

export const SMOKE_HALF_PASS = `
${SMOKE_MOMENTS}
${DEPTH}
${REPROJECT}
layout(location = 0) out vec4 tau;
layout(location = 1) out vec4 weighted;
layout(location = 2) out vec4 bounds;
layout(location = 3) out vec4 rayCoverage;
void main() {
  ivec2 pixel = ivec2(gl_FragCoord.xy);
  vec2 uv = gl_FragCoord.xy / vec2(levelSize);
  bool compatible;
  SmokeResolve result = resolveSmoke(uv, viewDepth(texelFetch(sceneDepth, pixel, 0).r), compatible);
  tau = vec4(result.tau, 0., 0., 0.);
  weighted = result.weighted;
  bounds = vec4(result.bounds, 0., 0.);
  rayCoverage = vec4(result.coverage, 0., 0., 0.);
}
`;

export const SMOKE_EDGE_MASK = `
${SMOKE_MOMENTS}
${DEPTH}
${SMOKE_RAY}
${REPROJECT}
uniform highp sampler2D quarterCoverage;
uniform ivec4 quarterRect;
out vec4 unusedColour;
bool needsFineSmoke(vec2 uv, float dstZ) {
  ivec2 size = textureSize(coarseDepth, 0);
  ivec2 nearest = min(ivec2(uv * vec2(size)), size - 1);
  float nearestZ = viewDepth(texelFetch(coarseDepth, nearest, 0).r);
  ivec2 qSize = textureSize(quarterDepth, 0);
  ivec2 q = min(ivec2(uv * vec2(qSize)), qSize - 1);
  float quarterZ = viewDepth(texelFetch(quarterDepth, q, 0).r);
  float delta = max(abs(dstZ - nearestZ), abs(dstZ - quarterZ));
  float minimumZ = min(dstZ, min(nearestZ, quarterZ));
  float maximumZ = max(dstZ, max(nearestZ, quarterZ));
  // Ray distance differs from view Z by the projection's obliquity. Compute
  // it in camera space and rotate only the surviving candidate rays.
  vec3 viewRay = (inverseProjection * vec4(uv * 2. - 1., 1., 1.)).xyz;
  float alongZ = -viewRay.z * inversesqrt(dot(viewRay, viewRay));
  if (delta < 32. * alongZ) return false;

  bool inside = all(greaterThanEqual(nearest, coarseRect.xy)) && all(lessThan(nearest, coarseRect.zw));
  // The native selector reads geometric ray coverage separately from τ.
  bool dense = inside && texelFetch(coarseCoverage, nearest, 0).r > 0.9;
  if (all(greaterThanEqual(q, quarterRect.xy)) && all(lessThan(q, quarterRect.zw))) {
    dense = dense || texelFetch(quarterCoverage, q, 0).r > 0.9;
  }
  if (dense) {
    if (nearestZ - dstZ < 32.) return false;
    bool compatible;
    resolveSmoke(uv, dstZ, compatible);
    if (compatible) return false;
  }
  vec3 ray = normalize(transpose(mat3(viewMatrix)) * viewRay);
  return smokeCandidate(uv, ray, dstZ / alongZ - 2., minimumZ / alongZ - 2.,
    maximumZ / alongZ - 2., depthRange.x / alongZ);
}
void main() {
  ivec2 pixel = ivec2(gl_FragCoord.xy);
  if (!needsFineSmoke(gl_FragCoord.xy / vec2(levelSize), viewDepth(texelFetch(sceneDepth, pixel, 0).r))) discard;
  unusedColour = vec4(0.);
}
`;

export const SMOKE_EDGE_RAY = `
${SMOKE_MOMENTS}
${DEPTH}
${SMOKE_RAY}
layout(location = 0) out vec4 tau;
layout(location = 1) out vec4 weighted;
void main() {
  ivec2 pixel = ivec2(gl_FragCoord.xy);
  vec2 uv = gl_FragCoord.xy / vec2(levelSize);
  vec3 ray = smokeRay(uv);
  float opaqueZ = viewDepth(texelFetch(sceneDepth, pixel, 0).r);
  SmokePacket packet = marchSmoke(uv, pixel, levelSize, ray, -(viewMatrix * vec4(ray, 0.)).z, opaqueZ, depthRange.x);
  SmokeMoments moments = smokeMoments(packet);
  // A selected ray replaces its inherited data even if it sees clear air.
  tau = vec4(moments.tau, 0., 0., 0.);
  weighted = weightedSmoke(packet, moments);
}
`;

export const SMOKE_COMPOSITE = `
${SMOKE_MOMENTS}
${DEPTH}
#ifdef SMOKE_DIRECT
  ${SMOKE_RAY}
#else
  ${REPROJECT}
  uniform highp sampler2D fineTau;
  uniform highp sampler2D fineColour;
#endif
out vec4 outputColor;
void main() {
  ivec2 pixel = ivec2(gl_FragCoord.xy) - outputOrigin;
  vec2 uv = (vec2(pixel) + 0.5) / vec2(levelSize);
  #ifdef SMOKE_DIRECT
    float dstZ = viewDepth(texelFetch(sceneDepth, pixel, 0).r);
    vec3 ray = smokeRay(uv);
    SmokePacket packet = marchSmoke(uv, pixel, levelSize, ray, -(viewMatrix * vec4(ray, 0.)).z, dstZ, depthRange.x);
    float a = 1. - exp(-fourTapTau(packet.coverage));
    if (a < 1e-5) discard;
    vec4 rgba = vec4(packet.colour * a, a);
  #else
    // Selected rays write a positive weight even when their optical depth is
    // zero, so an empty fine ray still replaces inherited smoke.
    vec4 weighted = texelFetch(fineColour, pixel, 0);
    float tau;
    if (weighted.a > 0.) {
      tau = texelFetch(fineTau, pixel, 0).r;
    } else {
      float dstZ = viewDepth(texelFetch(sceneDepth, pixel, 0).r);
      bool compatible;
      SmokeResolve result = resolveSmoke(uv, dstZ, compatible);
      tau = result.tau;
      weighted = result.weighted;
    }
    if (tau < 1e-5) discard;
    vec4 rgba = compositeSmoke(tau, weighted);
  #endif
  // The destination is linear HDR with post enabled; the default framebuffer
  // uses the same output conversion as its opaque and transparent materials.
  outputColor = vec4(linearToOutputTexel(vec4(rgba.rgb / rgba.a, rgba.a)).rgb * rgba.a, rgba.a);
}
`;
