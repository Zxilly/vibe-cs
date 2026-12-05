/** CS2 1.42.0.1 csgo_water_fancy Vulkan 5c-2 and csgo_water Vulkan 19-4. */
export const MAP_WATER_GLSL = /* glsl */ `
uniform sampler2D wavesMap;
uniform vec4 waterColumn;  // offline depth (Source units), native depth cap, fog strength, decay strength
uniform vec2 waterOptics;
uniform vec3 waterBody;    // fog shadow, darkening, Source units per world unit
uniform vec3 fogColor;
uniform vec4 waterGlint;
uniform float waterTime;

const vec3 waterLuma = vec3(0.2125, 0.7154, 0.0721);

float waterSat(float x) { return clamp(x, 0.0, 1.0); }
vec2 waterSourceXY(vec3 world) { return vec2(world.x, -world.z); }
vec3 waterToWorld(vec3 source) { return vec3(source.x, source.z, -source.y); }

#ifdef MAP_WATER_OPAQUE_SCENE
uniform sampler2D tOpaqueColor;
uniform highp sampler2D tOpaqueDepth;
uniform vec2 uScreenSize;
uniform vec2 uCameraNearFar;
uniform bool hasOpaqueScene;
uniform float waterRefractionLimit;
uniform mat4 projectionMatrix;

float waterViewDepth(float depth) {
  return uCameraNearFar.x * uCameraNearFar.y / mix(uCameraNearFar.y, uCameraNearFar.x, depth);
}

vec3 waterBed(vec2 uv, float depth) {
  vec2 ndc = uv * 2.0 - 1.0 + projectionMatrix[2].xy;
  vec3 ray = vec3(ndc / vec2(projectionMatrix[0].x, projectionMatrix[1].y), -1.0);
  return cameraPosition + (ray * mat3(viewMatrix)) * depth;
}

float waterDepthAt(vec2 uv) {
  return waterViewDepth(textureLod(tOpaqueDepth, uv, 0.0).r);
}
#endif

#ifdef MAP_WATER_FLOW
uniform sampler2D waterFlowMap;
uniform sampler2D waterNoiseMap;
uniform vec4 waterFlowScale;   // world position, mesh UV, normal UV, noise UV
uniform vec4 waterFlowTiming;  // flow time scale, phase interval, scroll distance, lerp exponent
uniform vec4 waterFlowBump;    // noise strength, bump strength, refraction amount, clip plane adjustment
uniform vec2 waterFlowDepth;   // start and end in Source units
uniform vec3 waterRefractionTint;
uniform vec3 waterFlowReflectionDirection;
uniform vec4 waterFlowReflection; // colour and exponent

vec3 waterFlowNormal(vec2 sourceXY, vec2 meshUv) {
  vec2 world = sourceXY * waterFlowScale.x * vec2(1.0, -1.0);
  vec2 base = world * waterFlowScale.z;
  vec2 flow = texture(waterFlowMap, meshUv * waterFlowScale.y).xy * 2.0 - 1.0;
  float clock = waterTime * waterFlowTiming.x / (2.0 * waterFlowTiming.y)
    + texture(waterNoiseMap, world * waterFlowScale.w).y * waterFlowBump.x;
  float phase = fract(clock);
  float second = clock + 0.5;
  vec2 travel = flow * waterFlowTiming.z;
  vec2 firstNormal = texture(wavesMap, base + floor(clock) * 0.311 + travel * phase).wy;
  vec2 secondNormal = texture(wavesMap, base + floor(second) * 0.311 + 0.5 + travel * fract(second)).wy;
  float blend = pow(abs(2.0 * phase - 1.0), waterFlowTiming.w);
  vec2 slope = (mix(firstNormal, secondNormal, blend) * 2.0 - 1.0)
    * ((dot(flow, flow) + 0.1) * waterFlowBump.y);
  if (dot(slope, slope) > 1.0) slope = normalize(slope);
  return vec3(slope, sqrt(waterSat(1.0 - dot(slope, slope))));
}

vec4 shadeWater() {
  vec3 world = mapWorldPosition();
  vec3 normal = waterFlowNormal(waterSourceXY(world) * waterBody.z, vMapUv);
  vec3 n = waterToWorld(normal);
  vec3 view = normalize(cameraPosition - world);
  float column = waterColumn.x;
  vec3 refracted = vec3(0.0);
  bool scene = false;
  #ifdef MAP_WATER_OPAQUE_SCENE
    scene = hasOpaqueScene;
    vec2 uv = gl_FragCoord.xy / uScreenSize;
    if (scene) column = (world.y - waterBed(uv, waterDepthAt(uv)).y) * waterBody.z;
  #endif
  float depth = waterSat((column - waterFlowBump.w + waterFlowDepth.x) / (waterFlowDepth.y - waterFlowDepth.x));
  #ifdef MAP_WATER_OPAQUE_SCENE
    if (scene) {
      vec2 offset = uv - normal.xy * vec2(1.0, -1.0) * (waterFlowBump.z * depth);
      if (textureLod(tOpaqueDepth, offset, 0.0).r < gl_FragCoord.z) offset = uv;
      refracted = texture(tOpaqueColor, offset).rgb;
    }
  #endif

  vec4 lights = mapLighting();
  float noL = max(0.0, dot(n, sunDirection));
  vec3 bakedFog = fogColor * (lights.rgb + mapPointLighting(n)
    + sunColor * (noL * mapSunVisibility(lights.a, noL, n)));
  vec3 tint = mix(vec3(1.0), waterRefractionTint, waterSat(3.5 * depth));
  vec3 colour = mix(refracted * tint, bakedFog, depth);
  float fresnel = mix(waterGlint.x, 1.0, pow(1.0 - waterSat(dot(view, n)), 5.0));
  vec3 reflected = reflect(-view, n);
  #ifdef MAP_LOCAL_REFLECTION
    vec3 ray = normalize(mix(n, reflected, 0.02231119));
    colour += sampleLocalReflection(world, ray, 0.9949874) * waterSat(2.0 * depth)
      * (fresnel * waterSat((depth - 0.05) * 20.0));
  #endif
  colour += waterFlowReflection.rgb * pow(waterSat(dot(waterFlowReflectionDirection, -reflected)), waterFlowReflection.w);
  colour = clamp(colour, 0.0, 1.0);
  #ifdef MAP_FOG
    vec4 air = mapFogTransfer(world, cameraPosition);
    colour = colour * air.a + air.rgb;
  #endif
  return vec4(mapTonemap(colour), scene ? 1.0 : depth);
}
#else
uniform vec4 waveOctave[4];   // scale and source frequency weights
uniform vec2 waveOffset[4];
uniform int waveIterations;
uniform vec4 waveShape;      // high weight, sharpness, phase offset, normal strength
uniform vec2 waterRoughness; // painted roughness range
uniform vec3 decayColor;
uniform vec4 waterWaveOptics; // height offset, distance effect, jitter, edge shape effect
uniform vec4 waterSurface;    // edge hardness, debris wobble, cube intensity, environment brightness
uniform vec2 waterCubeRoughness;
uniform vec4 waterSpecular;   // normal multiple, bloom threshold, bloom strength, debris oilyness
uniform highp sampler2D waterBlueNoise;
#ifdef MAP_WATER_SKYBOX_FADE
uniform vec4 waterFadeBounds;
uniform float waterFadeRange;
#endif
#ifdef MAP_WATER_DEBRIS
uniform sampler2D debrisMap;
uniform vec4 debrisShape;
uniform vec3 debrisTint;
#endif
#ifdef MAP_WATER_DEBRIS_NORMAL
uniform sampler2D waterDebrisNormalMap;
uniform float waterDebrisNormalStrength;
#endif
#ifdef MAP_WATER_FOAM
uniform sampler2D waterFoamMap;
uniform vec3 waterFoamShape; // scale, unused inverse edge hardness, wobble
uniform vec2 waterFoamRange;
uniform vec3 waterFoamColor;
#endif
#ifdef MAP_WATER_CAUSTICS
uniform vec4 waterCausticShape; // UV scale, distortion, sharpness, depth falloff (Source units)
uniform vec2 waterCausticLight; // strength, shadow cutoff
uniform vec3 waterCausticsTint;
uniform bool waterTriplanarCaustics;
#endif

vec2 waterNoise() {
  ivec2 size = max(textureSize(waterBlueNoise, 0), ivec2(1));
  ivec2 pixel = ivec2(gl_FragCoord.xy);
  #ifdef MAP_WATER_OPAQUE_SCENE
    pixel.y = int(uScreenSize.y) - 1 - pixel.y;
  #endif
  // The renderer provides the red tile. Use another position for the second component.
  ivec2 wrapped = (pixel % size + size) % size;
  vec2 sampled = vec2(texelFetch(waterBlueNoise, wrapped, 0).r,
    texelFetch(waterBlueNoise, (wrapped + ivec2(37, 17)) % size, 0).r);
  vec2 fallback = fract(52.9829189 * fract(vec2(dot(vec2(pixel), vec2(0.06711056, 0.00583715)),
    dot(vec2(pixel), vec2(0.035119, 0.098514)))));
  return mix(fallback, sampled, float(size.x > 1));
}

struct WaterWaves { vec2 slope; vec2 phase; float height; };

WaterWaves waterWaves(vec2 base, vec2 normalXY, float roughness, float distanceFactor) {
  vec2 heightOffset = vec2(0.0);
  vec2 phase = vec2(0.0);
  vec2 slope = vec2(0.0);
  float height = 0.0;
  for (int i = 0; i < waveIterations; i++) {
    vec2 scale = waveOctave[i].xy;
    float weight = mix(waveOctave[i].z, waveShape.x * roughness, waveOctave[i].w);
    vec3 wave = texture(wavesMap, (base + 3.0 * heightOffset + phase) / scale + waveOffset[i],
      -clamp(distanceFactor, 0.0, 0.5)).xyz - 0.5;
    float octaveHeight = wave.z * weight * length(scale) * 0.01;
    vec2 octaveSlope = wave.xy * 2.0 * min(vec2(1.0), scale.yx / scale) * (weight * 0.1);
    heightOffset += normalXY * octaveHeight * waterWaveOptics.x * roughness;
    phase += octaveSlope * waveShape.y * scale * waveShape.z;
    slope += octaveSlope;
    height += octaveHeight;
  }
  return WaterWaves(slope, phase * 0.1, height * roughness * 60.0);
}

float waterMirror(float noV, float debrisWeight, float debrisAlpha, float foam) {
  float r = mix(waterGlint.x, waterGlint.w, debrisWeight);
  return (r + (1.0 - r) * pow(1.0 - noV, waterGlint.y)) * ((1.0 - 0.75 * debrisAlpha) - 2.0 * foam) * 1.5;
}

#if defined(MAP_WATER_CAUSTICS) && defined(MAP_WATER_OPAQUE_SCENE)
vec3 waterCaustics(vec3 bedColor, vec3 bed, vec3 surface, vec3 bedNormal,
                   float roughness, float noise, float debrisBlock) {
  float lit = waterSat((dot(bedColor, waterLuma) - waterCausticLight.y) * (2.0 + waterCausticLight.y));
  vec3 direction = sunDirection;
  if (waterTriplanarCaustics) {
    vec3 n = abs(bedNormal);
    vec3 axis = n.y > max(n.x, n.z) ? vec3(0.0, 1.0, 0.0)
      : n.z < n.x ? vec3(0.0, 1.0, -1.0) : vec3(1.0, 1.0, 0.0);
    direction = mix(direction, axis, 0.65);
  }
  vec3 target = mix(bed + direction * direction.y * (surface.y - bed.y), surface,
    waterSat(noise * noise * waterColumn.z * 0.0125));
  float distanceToBed = length(target - bed) * waterBody.z;
  float relativeDepth = distanceToBed / waterCausticShape.w;
  float falloff = waterSat(1.0 - relativeDepth);
  float sharpness = waterCausticShape.z * falloff;
  float bias = (1.0 - sharpness) * 6.0;
  vec2 base = waterSourceXY(target) * (waterBody.z / 30.0 * waterCausticShape.x);
  vec2 warp = vec2(0.0);
  for (int i = 0; i < 3; i++) {
    vec2 scale = waveOctave[i].xy;
    vec2 tap = texture(wavesMap, (base + warp) / scale + waveOffset[i], bias).xy - 0.5;
    warp += tap * 0.5 * waterCausticShape.y * (1.0 + scale) * (0.25 + relativeDepth);
  }
  float field = 0.0;
  for (int i = 0; i < 3; i++) {
    vec2 scale = waveOctave[i].xy;
    float height = texture(wavesMap, (base + warp) / scale + waveOffset[i], bias).z;
    float weight = clamp(mix(waveOctave[i].z, waveShape.x * roughness, waveOctave[i].w), 0.1, 0.4);
    field += pow(height, sharpness * 5.0) * weight * (1.0 + field * 2.0) * falloff * sharpness * 2.0;
  }
  float depthTerm = field * (1.0 - waterSat(2.0 * debrisBlock));
  vec3 chroma = 1.0 + vec3(1.25, -0.25, -1.0)
    * clamp(200.0 * dFdx(depthTerm), -1.0, 1.0) * waterSat(1.0 - 3.0 * depthTerm);
  vec3 caustics = pow(max(vec3(0.001), depthTerm * chroma) * 8.0, vec3(2.5));
  float intensity = lit * waterSat(distanceToBed * 0.05) * falloff;
  if (!waterTriplanarCaustics) intensity *= waterSat(dot(bedNormal, direction));
  vec3 result = bedColor * (1.0 + caustics * intensity * sunColor * waterCausticsTint * (0.1 * waterCausticLight.x));
  float luma = pow(max(0.0, dot(result, waterLuma)), 0.2);
  float edge = clamp(dFdx(luma), -1.0, 1.0) - clamp(dFdy(luma), -1.0, 1.0);
  return result * (1.0 + vec3(2.5, 0.0, -2.0) * sign(edge) * float(abs(edge) > 0.1)
    * waterSat(200.0 / (length(surface - cameraPosition) * waterBody.z)) * 0.1);
}
#endif

// The cube, sky and SSR reflections use a 6x wave normal stretched along view-space Y and Z,
// which draws the reflections out into vertical streaks.
vec3 waterReflectionNormal(vec3 n) {
  vec3 normal = mat3(viewMatrix) * normalize(vec3(n.x * 6.0, n.y, n.z * 6.0));
  return normalize(normal * vec3(1.0, 2.0, 2.0)) * mat3(viewMatrix);
}

#if defined(MAP_WATER_SSR) && defined(MAP_WATER_OPAQUE_SCENE)
uniform int waterSSRSteps;
uniform vec4 waterSSRTrace; // initial step (Source), jitter, thickness, brightness
uniform vec2 waterSSRBoost; // threshold, gain

vec2 waterProject(vec3 position) {
  vec4 clip = projectionMatrix * vec4(position, 1.0);
  return clip.xy / clip.w * 0.5 + 0.5;
}

vec3 waterSSR(vec3 fallback, vec3 surface, vec3 n, float noV, float distanceFactor, float noise) {
  vec3 position = (viewMatrix * vec4(surface, 1.0)).xyz;
  float cameraPitch = viewMatrix[1].z;
  float pitchWeight = waterSat((0.75 - cameraPitch) * 4.0);
  int stepCount = int(float(waterSSRSteps) * pitchWeight);
  float jitter = (2.0 * (noise - 0.5)) * waterSSRTrace.y;
  float thickness = waterSSRTrace.z + jitter;
  float stepSize = (waterSSRTrace.x + jitter) / (1.0 + 2.0 * distanceFactor)
    * mix(20.0, 1.0, noV) / waterBody.z;
  vec3 ray = normalize(reflect(normalize(position), mat3(viewMatrix) * waterReflectionNormal(n)));
  vec2 previousUv = waterProject(position);
  float previousGap = 0.0;
  for (int i = 1; i <= stepCount; i++) {
    stepSize *= 1.15;
    position += ray * stepSize;
    if (position.z >= 0.0) break;
    vec2 uv = waterProject(position);
    if (any(lessThan(uv, vec2(0.0))) || any(greaterThan(uv, vec2(1.0)))) break;
    float gap = -position.z - waterDepthAt(uv);
    if (gap >= 0.0 && gap < thickness * stepSize) {
      float fraction = gap == previousGap ? 0.0 : waterSat(gap / (gap - previousGap));
      uv = mix(uv, previousUv, fraction);
      float progress = (float(i) - fraction) / float(stepCount);
      float confidence = waterSat(1.0 - pow(progress, 4.0)) * waterSat((1.0 - uv.y) * 8.0)
        * waterSat(pitchWeight * 2.0);
      // Source's filter offsets are in normalized coordinates and its screen Y points down.
      float spread = -progress / 256.0;
      vec3 taps = texture(tOpaqueColor, uv + vec2(spread, -spread)).rgb * 4.0
        + texture(tOpaqueColor, uv + vec2(1.0 / 512.0, -spread)).rgb * 2.0
        + texture(tOpaqueColor, uv + vec2(spread, -1.0 / 512.0)).rgb * 2.0
        + texture(tOpaqueColor, uv + vec2(1.0, -1.0) / 512.0).rgb;
      vec3 hit = taps / 9.0;
      hit += normalize(hit + 0.001) * max(0.0, dot(hit, waterLuma) - waterSSRBoost.x) * waterSSRBoost.y;
      return mix(fallback, hit * waterSSRTrace.w, confidence);
    }
    previousUv = uv;
    previousGap = gap;
  }
  return fallback;
}
#endif

vec4 shadeWater() {
  vec3 world = mapWorldPosition();
  vec3 view = normalize(cameraPosition - world);
  vec2 sourceXY = waterSourceXY(world) * waterBody.z;
  vec2 viewXY = waterSourceXY(view);
  float up = max(view.y, 0.0);
  vec2 lean = viewXY / (up + 0.25);
  vec3 liftRay = vec3(view.xz / max(up, 0.0001), sqrt(up)).xzy;
  #ifdef MAP_WATER_SKY_COPY
    liftRay = vec3(0.0);
  #endif
  float planeOffset = waterOptics.x * waterBody.z;
  vec2 base = (sourceXY + waterSourceXY(liftRay) * (0.5 - planeOffset)) / 30.0;
  vec2 dx = dFdx(base), dy = dFdy(base);
  float distanceFactor = 0.5 * pow(max(dot(dx, dx), dot(dy, dy)), 0.1) * waterWaveOptics.y;
  float roughness = max(0.0, mix(waterRoughness.x, waterRoughness.y, vPaint.r));
  WaterWaves waves = waterWaves(base, lean, roughness, distanceFactor);
  vec2 random = waterNoise();
  vec2 noise = random - 0.5;
  bool scene = false;
  vec3 unshifted = vec3(0.0);
  float columnAdjustment = 0.0;
  #ifdef MAP_WATER_SKY_COPY
    // CS2 sees no scene behind 3D-skybox water and gives it a fixed 100-unit column.
    float column = 1.0;
  #else
    float column = waterColumn.x * 0.01;
  #endif
  vec3 bedNormal = vec3(0.0, 1.0, 0.0);
  float edgeShape = waterWaveOptics.w;
  #ifdef MAP_WATER_OPAQUE_SCENE
    scene = hasOpaqueScene;
    vec2 screenUv = gl_FragCoord.xy / uScreenSize;
    float surfaceVs = (viewMatrix * vec4(world, 1.0)).z;
    float rawDepth = textureLod(tOpaqueDepth, screenUv, 0.0).r;
    vec3 bed = waterBed(screenUv, waterViewDepth(rawDepth));
    if (scene) {
      unshifted = textureLod(tOpaqueColor, screenUv, 0.0).rgb;
      float luma = clamp(dot(unshifted, waterLuma), 0.0, 0.4);
      columnAdjustment = -0.03 * luma;
      column = max(surfaceVs + waterViewDepth(rawDepth), 0.0) * waterBody.z * 0.01 + columnAdjustment;
      vec3 shapedBed = bed + liftRay * (luma / waterBody.z);
      vec3 gradient = cross(dFdx(shapedBed), dFdy(shapedBed));
      if (dot(gradient, gradient) > 0.0) bedNormal = normalize(gradient);
      bedNormal.xz += noise * 0.05;
      edgeShape *= waterSat(1.2 - bedNormal.y * (1.0 - waterSat(column * up * 8.0)));
    }
  #endif

  float shoreDepth = max(0.0, column - 0.02);
  float depthTerm = max(0.0, column * up);
  vec3 foamSurface = world + liftRay * ((mix(0.5, waves.height, edgeShape * 0.5) - planeOffset) / waterBody.z);
  float pulse = waterTime * 3.0 + sin(waterTime * 0.5) * 0.1;
  vec2 bedXY = waterSourceXY(foamSurface) * waterBody.z;
  vec2 wavePulse = vec2(sin(pulse + bedXY.y * 0.07), cos(pulse + bedXY.x * 0.07));
  vec2 slope = waves.slope * roughness * 2.0 * waveShape.w * mix(1.0, 2.0, distanceFactor);
  float debrisCover = 0.0;
  float debrisWeight = 0.0;
  float debrisAlpha = 0.0;
  float submerged = 0.0;
  float debrisHeight = 0.0;
  float submergedCover = 0.0;
  vec3 debrisColor = vec3(0.0);
  #ifdef MAP_WATER_DEBRIS
    float debrisPaint = max(0.0, mix(debrisShape.x, debrisShape.y, vPaint.b));
    vec2 debrisBase = bedXY / debrisShape.z;
    float debrisDepth = pow(depthTerm, 1.5);
    vec2 wobble = waves.phase * waterSurface.y;
    float wobbleBlend = waterSat(shoreDepth * 4.0);
    vec2 debrisUv = mix(debrisBase, debrisBase + wobble * (1.0 - debrisPaint)
      - lean * ((1.0 + sin(depthTerm * 50.0) * 4.0 * waterSat(0.1 - debrisDepth)) * debrisDepth * 0.1)
      + wavePulse * ((0.1 + depthTerm) * 0.02), wobbleBlend);
    vec4 debris = texture(debrisMap, debrisUv, 3.0 * debrisDepth);
    debrisAlpha = debris.a;
    debrisHeight = (debris.a - 0.5) * 2.0;
    float threshold = 1.0 - debrisPaint * waterSat(1.4 - depthTerm / mix(1.0, 0.4, debris.a));
    debrisCover = waterSat((debris.a - threshold) * debrisShape.w);
    submerged = max(0.0, 2.0 * debrisDepth - debrisHeight);
    debrisWeight = waterSat(1.0 - submerged * 10.0) * debrisCover;
    debrisColor = debris.rgb * (0.5 + 0.5 * debrisWeight) * debrisTint;
  #endif

  float foamField = 0.0;
  float foam = 0.0;
  vec2 foamSlope = vec2(0.0);
  vec3 foamColor = vec3(0.0);
  #ifdef MAP_WATER_FOAM
    float foamPaint = max(0.0, mix(waterFoamRange.x, waterFoamRange.y, vPaint.g));
    vec2 foamBase = bedXY / waterFoamShape.x;
    vec2 foamWobble = foamBase + waves.phase * (waterFoamShape.z * 0.5 * (1.0 - foamPaint));
    float rippleWeight = 0.05 + depthTerm;
    float blend = waterSat(shoreDepth * 10.0);
    vec4 a = texture(waterFoamMap, mix(foamBase, foamWobble + wavePulse * (0.03 * rippleWeight), blend));
    vec2 secondPulse = vec2(sin(pulse + bedXY.y * 0.06), cos(pulse + bedXY.x * 0.06));
    vec4 b = texture(waterFoamMap, mix(foamBase.yx * 0.731,
      foamWobble.yx * 0.731 + secondPulse * (0.02 * rippleWeight), blend));
    float foamMask = waterSat(max(a.b, b.b) + sin(random.x) * 0.125);
    foamField = waterSat(foamPaint * (1.0 + waves.height * 0.008));
    foam = waterSat(foamField * foamMask * 0.25 + waterSat(foamField - (1.0 - foamMask)) * 0.75 - debrisWeight);
    foamSlope = (b.b > a.b ? b.xy : a.xy) - 0.5;
    foamColor = waterFoamColor * (1.0 + 0.5 * foam);
  #endif

  float mixedHeight = mix(waves.height, waves.height * 0.5 + debrisHeight, debrisWeight);
  vec3 surface = world + liftRay * ((mix(0.5, mixedHeight, edgeShape) - planeOffset) / waterBody.z);
  #ifdef MAP_WATER_OPAQUE_SCENE
    if (scene) {
      surfaceVs = (viewMatrix * vec4(surface, 1.0)).z;
      column = max(surfaceVs + waterViewDepth(rawDepth), 0.0) * waterBody.z * 0.01 + columnAdjustment;
    }
  #endif
  slope *= 1.0 + waterSat(0.2 - column) * 8.0;
  #ifdef MAP_WATER_DEBRIS_NORMAL
    slope += (texture(waterDebrisNormalMap, debrisUv).xy - 0.5) * vec2(1.0, -1.0)
      * (waterDebrisNormalStrength * debrisWeight * 1.5);
  #endif
  slope = (slope + foamSlope * foam) * (1.0 + 2.0 * noise * waterWaveOptics.z);
  vec2 strongSlope = slope * 3.0;
  vec3 n = waterToWorld(vec3(slope, sqrt(1.0 - waterSat(dot(slope, slope)))));
  vec3 strongNormal = waterToWorld(vec3(strongSlope, sqrt(1.0 - waterSat(dot(strongSlope, strongSlope)))));
  #ifdef MAP_WATER_OPAQUE_SCENE
    if (scene) {
      float width = mix(60.0, 120.0, bedNormal.y);
      float shoreNormal = waterSat(waterSat((1.0 / width - column) * width)
        + waterSat((0.025 - column) * 8.0) - fwidth(rawDepth) * 1000.0)
        / (1.0 + length(world - cameraPosition) * waterBody.z * 0.002) * 0.6;
      n = normalize(mix(n, bedNormal, shoreNormal));
      strongNormal = normalize(mix(strongNormal, bedNormal, shoreNormal));
    }
  #endif

  vec3 transmitted = vec3(0.0);
  #ifdef MAP_WATER_OPAQUE_SCENE
    if (scene) {
      vec2 strongXY = waterSourceXY(strongNormal);
      vec2 projected = vec2(dot(strongXY, vec2(-viewXY.y, viewXY.x)), -dot(strongXY, viewXY));
      vec2 offset = (projected + noise * vec2(1.0, -1.0) * (0.002 * waterColumn.z))
        * min(waterRefractionLimit, column);
      float displaced = waterDepthAt(screenUv + offset);
      offset *= waterSat(10.0 * (max(surfaceVs + displaced, 0.0) * waterBody.z * 0.01 + columnAdjustment));
      vec2 refractionUv = screenUv + offset;
      float viewDepth = waterDepthAt(refractionUv);
      column = max(surfaceVs + viewDepth, 0.0) * waterBody.z * 0.01 + columnAdjustment;
      vec2 halfPixel = 0.5 / uScreenSize;
      transmitted = pow(texture(tOpaqueColor, clamp(refractionUv, halfPixel, 1.0 - halfPixel)).rgb,
        vec3(1.1)) * waterBody.y;
      vec3 refractedBed = waterBed(refractionUv, viewDepth);
      #ifdef MAP_WATER_DEBRIS
        vec2 submergedUv = waterSourceXY(refractedBed) * waterBody.z / debrisShape.z;
        submergedUv += (wobble * threshold - lean * submerged * 0.1 + 0.004 * wavePulse) * wobbleBlend;
        float bedGap = (foamSurface.y - refractedBed.y) * waterBody.z;
        float underwater = texture(debrisMap, submergedUv, bedGap * 0.05).a;
        submergedCover = waterSat((underwater - threshold * 0.9 - debrisCover) * 1.1);
      #endif
      #ifdef MAP_WATER_CAUSTICS
        transmitted = waterCaustics(transmitted, refractedBed, surface, bedNormal, roughness, random.x, submergedCover);
      #endif
    }
  #endif

  float depth = min(waterColumn.y, column);
  vec3 decay = exp((decayColor - 1.0) * waterColumn.w * depth);
  float fogStrength = max(0.0, waterColumn.z);
  float fog = 1.0 - exp(-fogStrength * depth) + 0.1 * (foamField - 0.25 * waterSat(random.x));
  vec3 body = mix(fogColor, foamColor, 0.1 * foamField) * mix(decay, vec3(1.0), waterSat(fogStrength * 0.04));
  float through = waterSat((1.0 - debrisCover) + submerged) * waterSat(1.0 - 4.0 * foam) * (1.0 - fog);
  float opacity = waterSat(debrisCover + foam);
  float noV = waterSat(dot(view, strongNormal));
  float mirror = waterMirror(noV, debrisWeight, opacity, foam);
  vec4 baked = mapLighting();
  float noL = max(dot(n, sunDirection), 0.0);
  float sunVisible = mapSunVisibility(baked.a, noL, n);
  vec3 total = baked.rgb + mapPointLighting(n) + sunColor * (sunVisible * noL);
  #ifdef MAP_BAKED_LOCAL_LIGHTS
    // The barn lights add to the diffuse light only; csgo_water_fancy overwrites their specular.
    if (mapLocalLightCount > 0) {
      vec3 localDiffuse, localSpecular;
      mapBakedLocalLights(world, n, view, roughness, vec3(0.0), texture2D(shadowMap, vLightmapUv),
        localDiffuse, localSpecular);
      total += localDiffuse;
    }
  #endif
  vec3 albedo = mix(mix(body * fog * waterBody.x, foamColor, foam), debrisColor, waterSat(debrisCover - submerged));
  vec3 colour = mix(total * albedo, transmitted * decay, through);
  colour = mix(colour, body * 4.0 * baked.rgb,
    fog * waterSat(1.0 - opacity + submerged) * (1.0 - waterBody.x));
  float specular = mix(waterGlint.z, waterGlint.w * 8.0, debrisCover) * mix(2.0, 0.2, waterSat(roughness));
  float distanceToEye = length(surface - cameraPosition) * waterBody.z;
  vec3 specularNormal = normalize(mix(n, strongNormal, waterSpecular.x * (1.0 + distanceToEye * 0.0005)));
  float alignment = waterSat(dot(reflect(-view, specularNormal), sunDirection));
  float glint = pow(alignment, specular) * 0.1 + pow(alignment, specular * 10.0);
  glint += max(0.0, glint - (1.0 - waterSpecular.y)) * waterSpecular.z;
  colour += sunColor * sunVisible * glint * mix(1.0, waterGlint.w * 0.05, debrisCover) * mirror;

  float cubeMip = sqrt(dot(mix(waterCubeRoughness, vec2(1.0), clamp(distanceFactor, 0.0, 0.35)), vec2(0.5))) * 6.0;
  vec3 reflected = baked.rgb;
  #ifdef MAP_LOCAL_REFLECTION
    vec3 direction = reflect(-view, waterReflectionNormal(n));
    reflected = sampleLocalReflection(world, direction, cubeMip / 6.0);
    if (mapHasSky && direction.y > 0.0) {
      vec3 sky = sampleMapSky(direction, cubeMip * (mapSkyMaxLod / 6.0)) / max(skyIntensity, vec3(1.0));
      reflected = mix(reflected, sky, sunVisible);
    }
  #endif
  reflected *= dot(baked.rgb, waterLuma) * waterSurface.z * waterSurface.w;
  #if defined(MAP_WATER_SSR) && defined(MAP_WATER_OPAQUE_SCENE)
    if (scene) reflected = waterSSR(reflected, surface, n, noV, distanceFactor, random.x);
  #endif
  #ifdef MAP_WATER_DEBRIS
    float fresnel = pow(1.0 - noV, waterGlint.y);
    float hue = fract(fresnel * 20.0 + (debrisAlpha - 0.5) * 8.0 + waterTime * 0.1);
    vec3 oil = clamp(abs(fract(hue + vec3(0.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0 - 3.0) - 1.0, 0.0, 1.0) * 0.75;
    float film = waterSat(submerged * 20.0) * waterSpecular.w
      / (1.0 + distanceToEye * 0.005) * waterSat(1.0 - depthTerm * 5.0);
    reflected = mix(reflected, reflected * oil, film);
  #endif
  colour = mix(colour * mix(vec3(1.0), baked.rgb * 0.75, waterSat(submergedCover * 4.0) * (1.0 - fog)),
    reflected, waterSat(mirror));
  #ifdef MAP_FOG
    vec4 air = mapFogTransfer(world, cameraPosition);
    colour = colour * air.a + air.rgb;
  #endif
  #ifdef MAP_WATER_SKYBOX_FADE
    vec2 authoredUv = (sourceXY - waterFadeBounds.xy) * waterFadeBounds.zw;
    vec2 extent = abs(authoredUv * 2.0 - 1.0);
    float fade = waterSat((1.0 - max(extent.x, extent.y)) / waterFadeRange);
    if (fade < random.x) discard;
  #endif
  if (scene) {
    #ifdef MAP_WATER_DEBRIS
      float edgeNoise = debrisAlpha * 2.0 - 1.0;
    #else
      float edgeNoise = 2.0 * random.x - 1.0;
    #endif
    float shoreline = waterSat(waterSurface.x * depth + waterSat(foam) + edgeNoise - 0.5);
    return vec4(mapTonemap(mix(unshifted, colour, shoreline)), 1.0);
  }
  #ifdef MAP_WATER_SKY_COPY
    // Nothing shows through 3D-skybox water: CS2 refracts black there and writes alpha 1.
    return vec4(mapTonemap(colour), 1.0);
  #else
    float keep = waterSat(through * waterBody.y * dot(decay, waterLuma) * (1.0 - waterSat(mirror)));
    float alpha = 1.0 - keep;
    return vec4(mapTonemap(colour / max(alpha, 0.001)), mapOutputLinear ? alpha : 1.0 - pow(keep, 1.0 / 2.2));
  #endif
}
#endif
`;
