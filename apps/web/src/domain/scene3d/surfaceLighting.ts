// VRF's common/utils.slang and common/pbr.slang. The scene stores quantized
// geometry without tangents, so derive a frame from the actual mapped UV.
export const SURFACE_LIGHTING = `
vec3 mappedSurfaceNormal(vec2 encoded, vec2 uv, vec3 n, vec3 dx, vec3 dy) {
  vec2 hemi = vec2(encoded.x + encoded.y - 256.0 / 255.0, encoded.y - encoded.x);
  vec3 mapN = vec3(hemi, 1.0 - abs(hemi.x) - abs(hemi.y));
  #ifdef MAP_FOLIAGE_SURFACE
    mapN.xy *= foliageNormalRoughness.x;
  #endif
  vec2 du = dFdx(uv);
  vec2 dv = dFdy(uv);
  float det = du.x * dv.y - du.y * dv.x;
  vec3 tangent = dx * dv.y - dy * du.y;
  float length2 = dot(tangent, tangent);
  if (det == 0.0 || length2 == 0.0) return n;
  // Retain handedness on mirrored islands and on the back of a two-sided face.
  tangent *= sign(det) * inversesqrt(length2);
  float handedness = sign(det);
  #ifdef MAP_FOLIAGE_KEEP_BACKFACE_NORMAL
    handedness *= gl_FrontFacing ? 1.0 : -1.0;
  #endif
  vec3 bitangent = cross(n, tangent) * handedness;
  return normalize(tangent * mapN.x + bitangent * mapN.y + n * mapN.z);
}

vec3 surfaceSunSpecular(vec3 n, vec3 view, float noL, float roughness, vec3 f0) {
  vec3 h = sunDirection + view;
  h *= inversesqrt(max(dot(h, h), 1e-8));
  float noH = clamp(dot(n, h), 0.0, 1.0);
  float noV = clamp(dot(n, view), 0.0, 1.0);
  float voH = clamp(dot(view, h), 0.0, 1.0);
  float alpha = max(roughness * roughness, 0.002);
  float alpha2 = alpha * alpha;
  float d = (1.0 - noH * noH) + noH * noH * alpha2;
  float distribution = alpha2 / (d * d);
  float k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
  float visibility = 0.25 / (mix(noL, 1.0, k) * mix(noV, 1.0, k));
  vec3 fresnel = f0 + (1.0 - f0) * pow(1.0 - voH, 5.0);
  return distribution * visibility * fresnel;
}
`;
