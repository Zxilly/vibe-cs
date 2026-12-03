import { MAP_ACTOR_PROBES } from './mapActorProbes';
import { SMOKE_BRICK_MASK_WORDS, SMOKE_BRICKS_PER_AXIS, SMOKE_CELL, SMOKE_EDGE } from './smokeGrid';
import { SMOKE_BULLET_SHADER } from './smokeBulletChannels';
import { SOURCE_SMOKE_NOISE } from './smokeNoiseShader';
import { TONEMAP } from './mapSceneShaders';

const SPAN = SMOKE_EDGE * SMOKE_CELL;
export const SMOKE_SLOT_EDGE = SMOKE_EDGE + 2;
export const SMOKE_TILE = 32;

export const SMOKE_RAY = `
precision highp sampler3D;
precision highp isampler2D;
${TONEMAP}
${MAP_ACTOR_PROBES}
uniform highp sampler2D cloudRecords;
uniform highp isampler2D cloudTiles;
uniform int tilesWide;
uniform ivec2 fullSize;
uniform mat4 inverseProjection;
uniform sampler3D historyAtlas;
uniform sampler3D lightAtlas;
uniform vec3 invAtlasSize;
uniform sampler3D smokeNoise;
uniform sampler2D smokeDither;
uniform vec3 sunDirection;
uniform vec3 sunColor;

vec4 smokeRecord(int id, int column) { return texelFetch(cloudRecords, ivec2(column, id), 0); }
int tileIndex(int index) {
  int width = textureSize(cloudTiles, 0).x;
  return texelFetch(cloudTiles, ivec2(index % width, index / width), 0).r;
}
ivec2 cloudRange(vec2 uv) {
  ivec2 tile = min(ivec2(uv * vec2(fullSize)), fullSize - 1) / ${SMOKE_TILE};
  int index = 2 * (tile.x + tile.y * tilesWide);
  return ivec2(tileIndex(index), tileIndex(index + 1));
}
vec3 smokeRay(vec2 uv) {
  vec3 cameraRay = (inverseProjection * vec4(uv * 2. - 1., 1., 1.)).xyz;
  return normalize(transpose(mat3(viewMatrix)) * cameraRay);
}

${SMOKE_BULLET_SHADER}
${SOURCE_SMOKE_NOISE}

struct Cloud {
  vec3 origin; vec3 slot;
  float first; float last;
  float phase; float age; float opacity; float clock;
  vec3 tint; vec3 dye; bool lit;
  vec4 blast; vec4 optics;
  int id; int shotCount; uint shots;
};

vec3 atlasUv(vec3 slot, vec3 uvw) {
  return (slot + 1. + clamp(uvw, 0., 1.) * ${SMOKE_EDGE.toFixed(1)}) * invAtlasSize;
}

float fieldDensity(Cloud cloud, vec3 uvw, float edgeWeight) {
  vec4 history = textureLod(historyAtlas, atlasUv(cloud.slot, uvw), 0.);
  float core = mix(history.b, history.a, cloud.phase);
  float expanded = mix(history.r, history.g, cloud.phase);
  return mix(core, max(expanded, core), edgeWeight);
}

ivec3 brickAt(Cloud cloud, vec3 ray, float t) {
  vec3 uvw = smokeSourceAxes(cloud.origin + ray * t) / ${SPAN.toFixed(1)} + 0.5;
  return clamp(ivec3(floor(uvw * ${SMOKE_BRICKS_PER_AXIS.toFixed(1)})), ivec3(0), ivec3(${SMOKE_BRICKS_PER_AXIS - 1}));
}

bool emptyBrick(Cloud cloud, ivec3 b) {
  int i = b.x + ${SMOKE_BRICKS_PER_AXIS} * (b.y + ${SMOKE_BRICKS_PER_AXIS} * b.z);
  int word = i >> 5;
  vec4 packedBits = smokeRecord(cloud.id, 7 + (word >> 1));
  vec2 halves = (word & 1) == 0 ? packedBits.xy : packedBits.zw;
  uint bits = uint((i & 16) == 0 ? halves.x : halves.y);
  return (bits & (1u << uint(i & 15))) == 0u;
}

float rayJitter(ivec2 pixel, ivec2 size, float clock, float entry) {
  ivec2 mask = textureSize(smokeDither, 0) - 1;
  float blue = mask.x == 0 ? 0.5 : fract(texelFetch(smokeDither, ivec2(pixel.x, size.y - 1 - pixel.y) & mask, 0).r
    + clock * 0.618034);
  return blue * 4.8 * (0.1 + 0.7 * clamp((entry + 150.) * 0.05, 0., 1.));
}

Cloud interval(int id, vec3 ray, vec3 inverse, float limit, float nearT, ivec2 pixel, ivec2 size) {
  vec4 centre = smokeRecord(id, 0), low = smokeRecord(id, 1), high = smokeRecord(id, 2);
  vec3 origin = cameraPosition - centre.xyz;
  vec3 a = (low.xyz - origin) * inverse, b = (high.xyz - origin) * inverse;
  vec3 front = min(a, b), back = max(a, b);
  float entry = max(front.x, max(front.y, front.z));
  vec4 state = smokeRecord(id, 3), tint = smokeRecord(id, 4), dye = smokeRecord(id, 5);
  float jitter = size.x > 0 ? rayJitter(pixel, size, state.w, entry) : 0.;
  float first = max(max(entry, 4.) + jitter, nearT);
  float last = min(limit, min(back.x, min(back.y, back.z)));
  vec3 slot = vec3(centre.w, low.w, high.w);
  return Cloud(origin, slot, first, last, state.x, state.y, state.z, state.w, tint.xyz, dye.xyz,
    tint.w > 0., smokeRecord(id, 6), smokeRecord(id, 6 + ${SMOKE_BRICK_MASK_WORDS / 2} + 1), id, int(dye.w), 0u);
}

bool smokeCandidate(vec2 uv, vec3 ray, float limit, float nearestOpaque, float farthestOpaque, float nearT) {
  vec3 inverse = mix(vec3(-1.), vec3(1.), step(vec3(0.), ray)) / max(abs(ray), vec3(1e-8));
  ivec2 range = cloudRange(uv);
  for (int i = range.x; i < range.y; ++i) {
    Cloud cloud = interval(tileIndex(i), ray, inverse, farthestOpaque, nearT, ivec2(0), ivec2(0));
    // A depth break behind the entire interval cannot change this ray's
    // opaque clipping. Leave its inherited quarter-resolution sample intact.
    if (cloud.last <= nearestOpaque) continue;
    cloud.last = min(cloud.last, limit);
    if (cloud.last <= cloud.first) continue;
    vec4 sum = vec4(0.);
    for (float t = cloud.first; t <= cloud.last; t += 32.) {
      vec3 uvw = smokeSourceAxes(cloud.origin + ray * t) / ${SPAN.toFixed(1)} + 0.5;
      sum += textureLod(historyAtlas, atlasUv(cloud.slot, uvw), 0.);
      if (any(greaterThan(sum, vec4(0.14)))) return true;
    }
  }
  return false;
}

struct SmokeLight { vec3 source; vec3 direct; float extinction; };
// Replay optical transfer calibrated after mixed-resolution reconstruction.
const float REPLAY_EXTINCTION_SCALE = 0.98;
const vec3 LUMA = vec3(0.2125, 0.7154, 0.0721);

SmokeLight shadeSmoke(Cloud cloud, vec3 ray, float t, float alongZ, vec3 sourceSun) {
  vec3 p = cloud.origin + ray * t;
  vec3 uvw = smokeSourceAxes(p) / ${SPAN.toFixed(1)} + 0.5;
  SmokeLight clear = SmokeLight(vec3(0.), vec3(0.), 0.);
  vec4 channel = cloud.shots != 0u ? smokeBulletInfluence(p, cloud.shots, cloud.id, cloud.shotCount) : vec4(0.);
  uvw += smokeSourceAxes(channel.xyz) / ${SPAN.toFixed(1)};
  float edgeWeight = smoothstep(10., 40., length(ray * (cloud.last - t) - channel.xyz));
  float cell = clamp(mix(fieldDensity(cloud, uvw, edgeWeight), -0.05, channel.w), 0., 1.);
  if (cell <= 0.01) return clear;
  vec3 cameraUp = smokeSourceAxes(vec3(viewMatrix[0].y, viewMatrix[1].y, viewMatrix[2].y));
  vec3 cameraRight = smokeSourceAxes(vec3(viewMatrix[0].x, viewMatrix[1].x, viewMatrix[2].x));
  float upDensity = fieldDensity(cloud, uvw - 0.03 * cameraUp, edgeWeight);
  float rightDensity = fieldDensity(cloud, uvw + 0.03 * cameraRight, edgeWeight);
  vec3 normal = normalize(vec3(cell - rightDensity, upDensity - cell, 0.06));
  vec3 lightUv, lightNormal;
  vec2 sampleNoise = turbulenceAt(uvw, t, alongZ, normal, sourceSun, cloud.clock, lightUv, lightNormal);
  float turbulence = sampleNoise.x;
  float density = clamp((cell - 0.01) / 0.99 * (2. - clamp(t * 0.1, 0., 1.)), 0., 1.);
  float core = smoothstep(0., 0.2, 2. * density - 1. + turbulence);
  float fringe = smoothstep(0., 0.56, cell) * mix(0.45, 1.35, turbulence);
  float extinction = REPLAY_EXTINCTION_SCALE * cloud.opacity * cloud.opacity * (0.15 * fringe + 0.22 * core);

  if (!cloud.lit) {
    float brightness = (0.34 + 0.94 * turbulence) * clamp(1. + sampleNoise.y, 0.42, 1.30);
    if (!hasActorProbes) return SmokeLight(brightness * cloud.tint, vec3(0.), extinction);
    vec4 probe = sampleActorProbe(cameraPosition + ray * t);
    float incidence = dot(normalize(p + vec3(1e-8)), sunDirection);
    float broad = clamp(0.8 * incidence + 0.2, 0., 1.);
    float narrow = clamp(1.4 * incidence - 0.5, 0., 1.);
    vec3 direct = 0.175 * sunColor * (pow(broad, 1.5) + narrow * narrow * narrow);
    vec3 light = 0.5 * actorProbeIrradiance(probe) * brightness + direct;
    vec3 dyed = light * cloud.dye;
    return SmokeLight(mix(light, dyed * dot(light, LUMA) / dot(dyed + 0.001, LUMA), 0.4), vec3(0.), extinction);
  }

  vec4 lpv = textureLod(lightAtlas, atlasUv(cloud.slot, lightUv), 0.);
  vec3 radial = normalize(uvw - 0.5 + vec3(1e-8));
  float incidence = dot(mix(radial, lightNormal, 0.5), sourceSun);
  float broad = pow(clamp(0.8 * incidence + 0.2, 0., 1.), 1.5);
  float narrow = clamp(1.4 * incidence - 0.5, 0., 1.);
  float facing = lpv.a * (broad + narrow * narrow * narrow);
  float value = max(max(lpv.r, lpv.g), lpv.b);
  vec3 saturated = max(vec3(0.), value + 1.1 * (lpv.rgb - value));
  vec3 ambient = min(length(saturated), 4.) * normalize(saturated + 0.001);
  float stepDensity = max(2. * density + turbulence - 1., 0.);
  ambient *= (1. - min(stepDensity, 0.25)) * clamp(1. - 0.5 * (2.4 * density - stepDensity), 0., 1.);
  ambient *= turbulence * (0.75 + 0.25 * facing) * (1. + 0.5 * lightNormal.z);
  vec3 direct = 0.175 * facing * (1. - channel.w) * sunColor;
  vec3 light = 0.6 * ambient + direct;
  float dyeMix = 0.5 * (1. - smoothstep(4., 18., cloud.age));
  vec3 dyed = light * cloud.dye;
  vec3 dyeTransfer = mix(vec3(1.), cloud.dye * dot(light, LUMA) / dot(dyed + 0.001, LUMA), dyeMix);
  return SmokeLight(light * dyeTransfer, direct * dyeTransfer, extinction);
}


SmokePacket marchSmoke(vec2 uv, ivec2 pixel, ivec2 size, vec3 ray, float alongZ, float opaqueZ, float nearZ) {
  vec3 inverse = mix(vec3(-1.), vec3(1.), step(vec3(0.), ray)) / max(abs(ray), vec3(1e-8));
  vec3 sourceSun = smokeSourceAxes(sunDirection) * step(1e-6, dot(sunColor, sunColor));
  ivec2 range = cloudRange(uv);
  float nearT = nearZ / alongZ, limit = opaqueZ / alongZ - 2.;
  Cloud clouds[SMOKE_TILE_CAPACITY];
  SmokeLight samples[SMOKE_TILE_CAPACITY];
  vec3 radiance[SMOKE_TILE_CAPACITY];
  vec3 direct[SMOKE_TILE_CAPACITY];
  vec2 visible[SMOKE_TILE_CAPACITY];
  float skipThrough[SMOKE_TILE_CAPACITY];
  int count = 0;
  float t = limit, end = 0.;
  float stepSize = 6.;
  for (int i = range.x; i < range.y; ++i) {
    Cloud cloud = interval(tileIndex(i), ray, inverse, limit, nearT, pixel, size);
    if (cloud.last <= cloud.first) continue;
    cloud.shots = smokeBulletRayMask(cloud.origin, ray, cloud.id, cloud.shotCount);
    clouds[count] = cloud;
    radiance[count] = direct[count] = vec3(0.);
    visible[count] = vec2(0.);
    skipThrough[count] = 0.;
    ++count;
    t = min(t, cloud.first);
    end = max(end, cloud.last);
    if (cloud.blast.w >= 0.) {
      float opening = smoothstep(0.85, 0.94, cloud.optics.x) * smoothstep(0.30, 0.37, cloud.optics.y);
      stepSize = max(stepSize, 6. + 2. * opening);
    }
  }
  float alpha = 0.;
  vec2 bounds = vec2(t, end);
  // A segment ends at the next entry or exit. Empty gaps advance directly
  // to the next entry. Optical distance is counted once on a shared ray.
  while (t < end) {
    float next = end;
    float extinction = 0.;
    float nextSample = end;
    for (int i = 0; i < count; ++i) {
      Cloud cloud = clouds[i];
      samples[i].extinction = 0.;
      if (cloud.first > t) next = min(next, cloud.first);
      else if (cloud.last > t) {
        next = min(next, cloud.last);
        if (cloud.shots == 0u) {
          if (skipThrough[i] >= t) {
            nextSample = min(nextSample, t + stepSize);
            continue;
          }
          ivec3 brick = brickAt(cloud, ray, t);
          if (emptyBrick(cloud, brick)) {
            // A brick with the same first and fourth sample is empty for
            // the intervening positions as well. Keep the sample lattice.
            float tail = t + 3. * stepSize;
            if (tail < cloud.last && all(equal(brick, brickAt(cloud, ray, tail)))) {
              skipThrough[i] = tail;
              nextSample = min(nextSample, tail + stepSize);
            } else nextSample = min(nextSample, t + stepSize);
            continue;
          }
        }
        nextSample = min(nextSample, t + stepSize);
        samples[i] = shadeSmoke(cloud, ray, t, alongZ, sourceSun);
        extinction += samples[i].extinction;
      }
    }
    next = min(next, nextSample);
    if (extinction > 0.) {
      float da = (1. - alpha) * (1. - exp2(-extinction * (next - t)));
      alpha += da;
      for (int i = 0; i < count; ++i) {
        SmokeLight light = samples[i];
        if (light.extinction <= 0.) continue;
        float weight = da * light.extinction / extinction;
        radiance[i] += weight * light.source;
        visible[i].y += weight;
        if (clouds[i].blast.w >= 0.) {
          direct[i] += weight * light.direct;
          visible[i].x += weight * t;
        }
      }
      if (alpha > 0.991) {
        alpha = 1.;
        break;
      }
    }
    t = next;
  }
  if (alpha < 1e-5) return SmokePacket(vec3(0.), 0., vec2(1., -1.), 0.);
  vec3 colour = vec3(0.);
  float maturity = 0.;
  for (int i = 0; i < count; ++i) {
    Cloud cloud = clouds[i];
    maturity += visible[i].y * smoothstep(1., 1.5, cloud.age) * smoothstep(0.88, 0.99, cloud.opacity);
    if (cloud.blast.w >= 0. && visible[i].y > 0.) {
      float visibleWeight = count == 1 ? alpha : visible[i].y;
      vec3 d = cloud.origin + ray * (visible[i].x / visibleWeight) - cloud.blast.xyz;
      float radial = 1. - smoothstep(185. * 185., 260. * 260., dot(d.xz, d.xz));
      float local = radial * (1. - smoothstep(cloud.optics.z, cloud.optics.w, d.y));
      float directCut = cloud.optics.x * smoothstep(-82., -18., d.y);
      // Exposed disturbed smoke absorbs more of the blue ambient scattering.
      vec3 ambientCut = cloud.optics.y + cloud.blast.w * vec3(-0.20, 0.08, 0.35);
      radiance[i] -= local * (ambientCut * (radiance[i] - direct[i]) + directCut * direct[i]);
    }
    colour += radiance[i];
  }
  colour /= alpha;
  if (hasActorProbes || count > 0 && clouds[0].lit) colour = mapTonemap(colour);
  float calibratedAlpha = mix(alpha, alpha * alpha, clamp(maturity / alpha, 0., 1.));
  return SmokePacket(colour, packetCoverage(calibratedAlpha),
    vec2(smokeLogDepth(bounds.x * alongZ), smokeLogDepth(bounds.y * alongZ)), alpha);
}
`;
