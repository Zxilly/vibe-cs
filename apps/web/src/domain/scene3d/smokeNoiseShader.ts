const SMOKE_NOISE_SHADER_CONFIG = {
  heightScale: 4.6,
  heightUpperEndpoint: 1.05,
  octaveWeights: [1.0, 0.95] as const,
  clockRate: 1.5,
  phaseWobbleFreq: 0.5,
  phaseWobbleAmp: 0.02,
  angleDriftRate: 0.04,
  angleModScale: 0.2,
  angleModFreqB: 0.187,
  angleModZBase: 0.2,
  angleModZAmp: 0.15,
  angleModZFreq: 35.0,
  domainScale: 7.0,
  warpAmp: 0.05,
  warpXFreqZ: 18.9,
  warpZFreqCosX: 2.7,
  warpZFreqSinX: 3.0,
  warpZTimeRateX: 0.35,
  warpZFreqSinY: 2.84,
  warpZTimeRateY: 0.235,
  driftRate: [0.2, 0.2, 0.45] as const,
  coarseFreq: 3.0,
  noiseUvScale: 0.07,
  finiteDiffOffset: 0.2,
  slopeZ: '0.8 / 3.',
  fineNormalWarp: 0.06,
  fineCoarseExponent: 0.1,
  fineVerticalScale: 0.3,
  fineVerticalStretch: [0.4, 0.4, 0.9] as const,
  fineTimeRate: 0.25,
  viewDistanceScale: 0.005,
  viewWeightScale: 0.35,
  radialSlopeRatio: '640. / 200.',
  lightUvSurfaceOffset: 0.025,
  lightUvSlopeOffset: 0.05,
  lightUvBounds: [0.03, 0.97] as const,
  heightBaseline: 0.95,
  radialEpsilon: 1e-8,
} as const;

const N = SMOKE_NOISE_SHADER_CONFIG;

/** Two t16 noise octaves and screen-space differences from the CS2 smoke_volume pixel shader. */
export const SOURCE_SMOKE_NOISE = `
vec3 smokeSourceAxes(vec3 p) { return vec3(p.x, -p.z, p.y); }

float smokeNoiseHeight(vec3 uv) {
  // The selected material uses exponent 1, endpoints 0 and 1.05, and no alternate remap.
  return ${N.heightScale} * ${N.heightUpperEndpoint} * dot(textureLod(smokeNoise, uv, 0.).rg, vec2(${N.octaveWeights[0]}., ${N.octaveWeights[1]}));
}

vec2 turbulenceAt(vec3 uvw, float distanceAlongRay, float viewCos, vec3 normal, vec3 sun, float smokeClock, out vec3 lightUv, out vec3 lightNormal) {
  vec3 up = smokeSourceAxes(vec3(viewMatrix[0].y, viewMatrix[1].y, viewMatrix[2].y));
  vec3 right = smokeSourceAxes(vec3(viewMatrix[0].x, viewMatrix[1].x, viewMatrix[2].x));
  vec3 back = smokeSourceAxes(vec3(viewMatrix[0].z, viewMatrix[1].z, viewMatrix[2].z));
  vec3 p = clamp(uvw, 0., 1.) - 0.5;
  float t = smokeClock * ${N.clockRate};
  float phase = t + ${N.phaseWobbleAmp} * sin(${N.phaseWobbleFreq} * t);
  float angle = ${N.angleDriftRate} * t + ${N.angleModScale} * sin(${N.phaseWobbleFreq} * t + 0.5) * sin(${N.angleModFreqB} * t + 0.5)
    * (${N.angleModZBase} + ${N.angleModZAmp} * (sin(${N.angleModZFreq}. * p.z) + 0.5));
  vec3 q = ${N.domainScale}. * p;
  vec2 rotated = mat2(cos(angle), sin(angle), -sin(angle), cos(angle)) * q.xy;
  vec3 warp = vec3(rotated, q.z);
  warp.x += ${N.warpAmp} * sin(${N.warpXFreqZ} * p.z + phase);
  warp.z += ${N.warpAmp} * (cos(${N.warpZFreqCosX} * rotated.x + phase)
    + sin(${N.warpZFreqSinX}. * warp.x + ${N.warpZTimeRateX} * t) + sin(${N.warpZFreqSinY} * rotated.y + ${N.warpZTimeRateY} * t));
  vec3 drift = t * vec3(${N.driftRate[0]}, ${N.driftRate[1]}, ${N.driftRate[2]});
  vec3 coarseCoord = ${N.coarseFreq}. * warp;
  float coarse = smokeNoiseHeight(${N.noiseUvScale} * (abs(coarseCoord) - drift));
  float coarseUp = smokeNoiseHeight(${N.noiseUvScale} * (abs(coarseCoord + ${N.finiteDiffOffset} * up) - drift));
  float coarseRight = smokeNoiseHeight(${N.noiseUvScale} * (abs(coarseCoord + ${N.finiteDiffOffset} * right) - drift));
  vec3 slope = normalize(vec3(coarse - coarseRight, coarse - coarseUp, ${N.slopeZ}));
  vec3 perturbed = slope + normal;
  vec3 sourceNormal = right * perturbed.x + up * perturbed.y + back * perturbed.z;
  vec3 fineCoord = q - ${N.fineNormalWarp} * pow(coarse, ${N.fineCoarseExponent}) * sourceNormal
    - ${N.fineVerticalScale} * p.z * (coarse - 1.) * vec3(${N.fineVerticalStretch[0]}, ${N.fineVerticalStretch[1]}, ${N.fineVerticalStretch[2]});
  fineCoord.x += ${N.warpAmp} * sin(${N.fineTimeRate} * t + warp.z);
  fineCoord *= ${N.domainScale}.;
  float fine = smokeNoiseHeight(${N.noiseUvScale} * fineCoord);
  float fineUp = smokeNoiseHeight(${N.noiseUvScale} * (fineCoord + ${N.finiteDiffOffset} * up));
  float fineRight = smokeNoiseHeight(${N.noiseUvScale} * (fineCoord + ${N.finiteDiffOffset} * right));
  vec2 fineSlope = normalize(vec3(fine - fineRight, fine - fineUp, ${N.slopeZ})).xy
    * (0.5 + 0.5 * clamp(coarse - 0.5, 0., 1.));
  float viewWeight = viewCos * min(distanceAlongRay * ${N.viewDistanceScale}, 1.) * ${N.viewWeightScale};
  vec2 lightSlope = 0.5 * (0.5 * slope.xy + viewWeight * fineSlope)
    * max(1., length(p) * ${N.radialSlopeRatio});
  // t15 shifts 0.05 along the blended normal and subtracts 0.025 along the
  // radial normal. The captured 50% normal blend cancels the radial term.
  vec3 surfaceNormal = right * normal.x + up * normal.y + back * normal.z;
  vec3 radial = uvw - 0.5;
  radial /= max(length(radial), ${N.radialEpsilon});
  lightNormal = 0.5 * (surfaceNormal + radial) + right * lightSlope.x + up * lightSlope.y;
  lightUv = clamp(uvw + ${N.lightUvSurfaceOffset} * surfaceNormal + ${N.lightUvSlopeOffset} * (right * lightSlope.x + up * lightSlope.y), ${N.lightUvBounds[0]}, ${N.lightUvBounds[1]});
  float height = ${N.heightBaseline} + 0.5 * (min(coarse, 1.) - ${N.heightBaseline})
    + ${N.viewWeightScale} * viewCos * min(distanceAlongRay * ${N.viewDistanceScale}, 1.) * (min(fine, 1.) - ${N.heightBaseline});
  // Project the measured slopes toward the sun for the preview's local lighting estimate.
  float shading = dot(right * (slope.x + fineSlope.x) + up * (slope.y + fineSlope.y), sun);
  return vec2(height, shading);
}
`;
