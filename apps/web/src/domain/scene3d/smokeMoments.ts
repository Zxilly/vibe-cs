import { SMOKE_MOMENT_CONFIG } from './smokeRayShader';

const M = SMOKE_MOMENT_CONFIG;

/** Normalized power moments of optical absorbance on [-1, 1]. */
export const SMOKE_MOMENTS = `
const float SMOKE_NEAR = ${M.near};
const float SMOKE_FAR = ${M.far};
const float LOG_RANGE = ${M.logRange};
struct SmokePacket { vec3 colour; float coverage; vec2 bounds; float rayCoverage; };
struct SmokeMoments { float tau; vec2 lower; vec4 upper; };

float smokeLogDepth(float z) {
  return clamp(2. * log(max(z, SMOKE_NEAR) / SMOKE_NEAR) / LOG_RANGE - 1., -1., 1.);
}

float fourTapTau(float a) {
  return -log(max(1. - a, ${M.minTransmittance}) * (1. - 0.75 * a) * (1. - 0.5 * a) * (1. - 0.25 * a));
}

// Carry the calibrated replay transmission through the native four-tap
// packet transfer. The replay density field has its own coverage calibration.
float packetCoverage(float alpha) {
  if (alpha >= ${M.maxCoverage}) return 1.;
  float lo = 0., hi = min(alpha, ${M.maxCoverage});
  for (int i = 0; i < ${M.bisectionIterations}; ++i) {
    float mid = (lo + hi) * 0.5;
    if ((1. - mid) * (1. - 0.75 * mid) * (1. - 0.5 * mid) * (1. - 0.25 * mid) < 1. - alpha) hi = mid;
    else lo = mid;
  }
  return (lo + hi) * 0.5;
}

SmokeMoments smokeMoments(SmokePacket packet) {
  SmokeMoments m = SmokeMoments(0., vec2(0.), vec4(0.));
  if (packet.coverage < ${M.minCoverage}) return m;
  for (int i = 1; i <= ${M.tapCount}; ++i) {
    float s = float(i) * ${M.tapStep};
    float z = mix(packet.bounds.x, packet.bounds.y, s), z2 = z * z;
    float w = -log(1. - clamp(packet.coverage * s, ${M.minCoverage}, ${M.maxCoverage}));
    m.tau += w;
    m.lower += w * vec2(z, z2);
    m.upper += w * z2 * vec4(z, z2, z2 * z, z2 * z2);
  }
  return m;
}

struct SmokeFactor { vec3 off0; vec2 off1; float off2; vec3 invPivot; };
struct SmokeDistribution {
  vec3 mean; SmokeFactor factor; SmokeFactor rescue;
};

SmokeFactor factorMoments(vec2 lower, vec4 upper, float bias) {
  vec2 a = mix(lower, vec2(${M.biasLower[0]}., ${M.biasLower[1]}), bias);
  vec4 b = mix(upper, vec4(${M.biasUpper[0]}., ${M.biasUpper[1]}, ${M.biasUpper[2]}., ${M.biasUpper[3]}), bias);
  vec3 l0 = vec3(a, b.x);
  float d1 = a.y - a.x * a.x;
  vec2 l1 = (b.xy - l0.x * l0.yz) / d1;
  float d2 = b.y - l0.y * l0.y - d1 * l1.x * l1.x;
  float l2 = (b.z - l0.y * l0.z - d1 * l1.x * l1.y) / d2;
  float d3 = b.w - l0.z * l0.z - d1 * l1.y * l1.y - d2 * l2 * l2;
  vec3 inverse = min(min(d1, d2), d3) > 0. ? 1. / vec3(d1, d2, d3) : vec3(0.);
  return SmokeFactor(l0, l1, l2, inverse);
}

vec4 solveMoments(SmokeFactor f, float q) {
  float y1 = q - f.off0.x;
  float y2 = q * q - f.off0.y - f.off1.x * y1;
  float y3 = q * q * q - f.off0.z - f.off1.y * y1 - f.off2 * y2;
  float x3 = y3 * f.invPivot.z;
  float x2 = y2 * f.invPivot.y - f.off2 * x3;
  float x1 = y1 * f.invPivot.x - f.off1.x * x2 - f.off1.y * x3;
  return vec4(1. - dot(f.off0, vec3(x1, x2, x3)), x1, x2, x3);
}

// Normalize the cubic, depress it and use the three-real-root solution. The
// polynomial may become quadratic when q is at the degree-three quadrature node.
bool momentRoots(vec4 c, out vec3 roots) {
  if (abs(c.w) <= ${M.cubicLeadingTolerance} * max(abs(c.z), 1.)) return false;
  vec3 a = c.xyz / c.w;
  float shift = a.z / 3.;
  float p = a.y / 3. - shift * shift;
  float q = (a.x + shift * (2. * shift * shift - a.y)) * 0.5;
  if (!(p < 0.)) return false;
  float radius = sqrt(-p);
  float theta = acos(clamp(-q / (radius * radius * radius), -1., 1.)) / 3.;
  float cs = cos(theta), sn = sin(theta) * ${M.sqrt3};
  roots = radius * vec3(2. * cs, sn - cs, -sn - cs) - shift;
  return !any(isnan(roots)) && !any(isinf(roots));
}

bool queryFraction(SmokeFactor factor, vec3 mean, float q, out float fraction) {
  if (!(factor.invPivot.x > 0.)) return false;
  vec3 z;
  if (!momentRoots(solveMoments(factor, q), z)) return false;
  vec3 dq = z - q;
  vec3 dz = vec3(z.y - z.x, z.z - z.y, z.z - z.x);
  if (any(lessThan(abs(dq), vec3(${M.rootSeparationEpsilon}))) || any(lessThan(abs(dz), vec3(${M.rootSeparationEpsilon})))) return false;
  // Newton divided differences over (q, z0, z1, z2), evaluated
  // analytically against the first three normalized power moments.
  vec3 values = 1. - step(vec3(q), z);
  float d01 = (values.x - ${M.newtonInitialValue}) / dq.x;
  float d12 = (values.y - values.x) / dz.x;
  float d23 = (values.z - values.y) / dz.y;
  float d012 = (d12 - d01) / dq.y;
  float d123 = (d23 - d12) / dz.z;
  float d0123 = (d123 - d012) / dq.z;
  float sum = q + z.x + z.y;
  fraction = ${M.newtonInitialValue} + d01 * (mean.x - q)
    + d012 * (mean.y - (q + z.x) * mean.x + q * z.x)
    + d0123 * (mean.z - sum * mean.y + (q * z.x + (q + z.x) * z.y) * mean.x - q * z.x * z.y);
  return !isnan(fraction) && !isinf(fraction);
}

float smokeQuery(float tau, vec3 mean, SmokeFactor factor, SmokeFactor rescue, float depth) {
  float f;
  vec3 bias = vec3(${M.biasMean[0]}., ${M.biasMean[1]}, ${M.biasMean[2]}.);
  if (!queryFraction(factor, mix(mean, bias, ${M.primaryBias}), depth, f)
    && !queryFraction(rescue, mix(mean, bias, ${M.rescueBias}), depth, f)) f = step(mean.x, depth);
  return exp(-tau * clamp(f, 0., 1.));
}

vec4 weightedSmoke(SmokePacket packet, SmokeMoments m) {
  float weight = ${M.tapCount}.;
  if (m.tau >= ${M.minTau}) {
    vec2 lower = m.lower / m.tau;
    vec4 upper = m.upper / m.tau;
    SmokeFactor factor = factorMoments(lower, upper, ${M.primaryBias});
    SmokeFactor rescue = factorMoments(lower, upper, ${M.rescueBias});
    weight = 0.;
    for (int i = 1; i <= ${M.tapCount}; ++i) {
      float z = mix(packet.bounds.x, packet.bounds.y, float(i) * ${M.tapStep});
      weight += smokeQuery(m.tau, vec3(lower, upper.x), factor, rescue, z);
    }
  }
  return vec4(packet.colour, 1.) * clamp(packet.coverage, ${M.minCoverage}, ${M.maxCoverage}) * weight;
}

vec4 compositeSmoke(float tau, vec4 weighted) {
  float a = 1. - exp(-tau);
  return vec4(weighted.rgb * a / (weighted.a + ${M.compositeAlphaEpsilon}), a >= ${M.maxCoverage} ? 1. : a);
}
`;
