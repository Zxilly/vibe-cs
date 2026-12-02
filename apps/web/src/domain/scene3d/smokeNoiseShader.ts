/** Two t16 noise octaves and screen-space differences from the CS2 smoke_volume pixel shader. */
export const SOURCE_SMOKE_NOISE = `
vec3 smokeSourceAxes(vec3 p) { return vec3(p.x, -p.z, p.y); }

float smokeNoiseHeight(vec3 uv) {
  // The selected material uses exponent 1, endpoints 0 and 1.05, and no alternate remap.
  return 4.6 * 1.05 * dot(textureLod(smokeNoise, uv, 0.).rg, vec2(1., 0.95));
}

vec2 turbulenceAt(vec3 uvw, float distanceAlongRay, float viewCos, vec3 normal, vec3 sun, float smokeClock, out vec3 lightUv, out vec3 lightNormal) {
  vec3 up = smokeSourceAxes(vec3(viewMatrix[0].y, viewMatrix[1].y, viewMatrix[2].y));
  vec3 right = smokeSourceAxes(vec3(viewMatrix[0].x, viewMatrix[1].x, viewMatrix[2].x));
  vec3 back = smokeSourceAxes(vec3(viewMatrix[0].z, viewMatrix[1].z, viewMatrix[2].z));
  vec3 p = clamp(uvw, 0., 1.) - 0.5;
  float t = smokeClock * 1.5;
  float phase = t + 0.02 * sin(0.5 * t);
  float angle = 0.04 * t + 0.2 * sin(0.5 * t + 0.5) * sin(0.187 * t + 0.5)
    * (0.2 + 0.15 * (sin(35. * p.z) + 0.5));
  vec3 q = 7. * p;
  vec2 rotated = mat2(cos(angle), sin(angle), -sin(angle), cos(angle)) * q.xy;
  vec3 warp = vec3(rotated, q.z);
  warp.x += 0.05 * sin(18.9 * p.z + phase);
  warp.z += 0.05 * (cos(2.7 * rotated.x + phase)
    + sin(3. * warp.x + 0.35 * t) + sin(2.84 * rotated.y + 0.235 * t));
  vec3 drift = t * vec3(0.2, 0.2, 0.45);
  vec3 coarseCoord = 3. * warp;
  float coarse = smokeNoiseHeight(0.07 * (abs(coarseCoord) - drift));
  float coarseUp = smokeNoiseHeight(0.07 * (abs(coarseCoord + 0.2 * up) - drift));
  float coarseRight = smokeNoiseHeight(0.07 * (abs(coarseCoord + 0.2 * right) - drift));
  vec3 slope = normalize(vec3(coarse - coarseRight, coarse - coarseUp, 0.8 / 3.));
  vec3 perturbed = slope + normal;
  vec3 sourceNormal = right * perturbed.x + up * perturbed.y + back * perturbed.z;
  vec3 fineCoord = q - 0.06 * pow(coarse, 0.1) * sourceNormal
    - 0.3 * p.z * (coarse - 1.) * vec3(0.4, 0.4, 0.9);
  fineCoord.x += 0.05 * sin(0.25 * t + warp.z);
  fineCoord *= 7.;
  float fine = smokeNoiseHeight(0.07 * fineCoord);
  float fineUp = smokeNoiseHeight(0.07 * (fineCoord + 0.2 * up));
  float fineRight = smokeNoiseHeight(0.07 * (fineCoord + 0.2 * right));
  vec2 fineSlope = normalize(vec3(fine - fineRight, fine - fineUp, 0.8 / 3.)).xy
    * (0.5 + 0.5 * clamp(coarse - 0.5, 0., 1.));
  float viewWeight = viewCos * min(distanceAlongRay * 0.005, 1.) * 0.35;
  vec2 lightSlope = 0.5 * (0.5 * slope.xy + viewWeight * fineSlope)
    * max(1., length(p) * 640. / 200.);
  // t15 shifts 0.05 along the blended normal and subtracts 0.025 along the
  // radial normal. The captured 50% normal blend cancels the radial term.
  vec3 surfaceNormal = right * normal.x + up * normal.y + back * normal.z;
  vec3 radial = uvw - 0.5;
  radial /= max(length(radial), 1e-8);
  lightNormal = 0.5 * (surfaceNormal + radial) + right * lightSlope.x + up * lightSlope.y;
  lightUv = clamp(uvw + 0.025 * surfaceNormal + 0.05 * (right * lightSlope.x + up * lightSlope.y), 0.03, 0.97);
  float height = 0.95 + 0.5 * (min(coarse, 1.) - 0.95)
    + 0.35 * viewCos * min(distanceAlongRay * 0.005, 1.) * (min(fine, 1.) - 0.95);
  // Project the measured slopes toward the sun for the preview's local lighting estimate.
  float shading = dot(right * (slope.x + fineSlope.x) + up * (slope.y + fineSlope.y), sun);
  return vec2(height, shading);
}
`;
