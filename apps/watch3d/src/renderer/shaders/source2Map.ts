import {
  AdditiveBlending, CustomBlending, DataTexture, DirectionalLight, DoubleSide, DstColorFactor, Group,
  LinearFilter, LinearMipmapLinearFilter, MeshStandardMaterial, MeshStandardNodeMaterial, OneFactor, OneMinusSrcAlphaFactor,
  NoColorSpace, PhysicalLightingModel,
  RepeatWrapping, RGBAFormat, SrcColorFactor, SRGBColorSpace, Texture, Vector4, ZeroFactor,
  type AnalyticLightNode, type Light, type Node, type NodeBuilder,
} from 'three/webgpu';
import {
  Fn, If, Loop, attribute, cameraPosition, clamp, cos, dFdx, dFdy, diffuseColor, diffuseContribution, dot, exp, float,
  frontFacing, fwidth, int, inverseSqrt, length, materialAlphaTest, materialAO, materialColor,
  materialMetalness, materialOpacity, materialReference, materialRoughness,
  max, metalness, min, mix, normalLocal, normalMap, normalView, normalViewGeometry, normalize,
  positionLocal, positionView, positionViewDirection,
  positionWorld, pow, reflect, roughness, screenUV, select, sin, specularColorBlended, sqrt,
  smoothstep, uv, varying, vec2, vec3, vec4, viewportDepthTexture, viewportSharedTexture,
} from 'three/tsl';
import type { MapLighting } from '../../types/sandbox';
import type { MapEffects, Water } from '../MapEffects';
import type { SurfaceProfile } from '../surfaceProfiles.ts';
import { createDioramaMaskNode, createSightlineMask, UNBOUNDED_Z, type DioramaCutUniforms } from './dioramaCut.ts';

export interface Source2Surface {
  alpha: string;
  overlay: boolean;
  order: number;
  noShadow: boolean;
  mode: 'base' | 'paint' | 'decal' | 'decalMul' | 'glass';
  glass: [number, number] | null;
  water: Water | null;
  generic: boolean;
  lightmap: boolean;
  vertexLight: boolean;
  metalAlpha: boolean;
  unlit: boolean;
  specular: [boolean, boolean];
  layer: number | null;
  third: number | null;
  tones: number[][];
}

interface SharedNodes {
  layeredPaint: boolean;
  materialOcclusion: Node<'float'>;
  transmitSun: boolean;
  reflectionSky?: Node<'vec3'>;
  colorNode: any;
  roughnessNode: any;
  metalnessNode: any;
  normalNode: any;
  bakedRgb: Node<'vec3'> | null;
  sunVisibility: Node<'float'>;
  opacityNode?: any;
  maskNode: any;
  maskShadowNode: any;
}

function makeNeutralTex(rgba: [number, number, number, number], channel = 0): DataTexture {
  const tex = new DataTexture(new Uint8Array(rgba), 1, 1, RGBAFormat);
  tex.colorSpace = NoColorSpace;
  tex.wrapS = tex.wrapT = RepeatWrapping;
  // Three chooses textureLoad vs textureSample while building WGSL. Match
  // the eventual detail maps so the first frame cannot bake in nearest reads.
  tex.magFilter = LinearFilter;
  tex.minFilter = LinearMipmapLinearFilter;
  tex.generateMipmaps = true;
  tex.channel = channel;
  tex.needsUpdate = true;
  return tex;
}

const NEUTRAL_WHITE_TEX = makeNeutralTex([255, 255, 255, 255], 0);
// The exporter reserves UV1 for baked light. Independent detail transforms
// use UV2 and UV3, which must be selected before the first shader compile.
const NEUTRAL_NORMAL = [0, 1, 2, 3].map(i => makeNeutralTex([128, 128, 255, 255], i));
const NEUTRAL_AO = [0, 1, 2, 3].map(i => makeNeutralTex([255, 255, 255, 255], i));

const sharedDioramaMasks = new WeakMap<DioramaCutUniforms, ReturnType<typeof createDioramaMaskNode>>();
const sharedSmokeVis = new WeakMap<MapEffects, ReturnType<typeof buildSmokeVisibilityNode>>();
const sharedVariantCache = new WeakMap<DioramaCutUniforms, Map<string, SharedNodes>>();

function getDioramaMask(diorama: DioramaCutUniforms) {
  let node = sharedDioramaMasks.get(diorama);
  if (!node) {
    node = createDioramaMaskNode(diorama);
    sharedDioramaMasks.set(diorama, node);
  }
  return node;
}

function buildSmokeVisibilityNode(effects: MapEffects) {
  return Fn(() => {
    const vis = float(1).toVar();
    Loop(int(effects.uSmokeCount), ({ i }) => {
      const cloud = effects.uSmokeCloud.element(i);
      const ray = cloud.xyz.sub(positionLocal).div(max(cloud.w, float(1)));
      const along = dot(ray, effects.uSun);
      If(along.greaterThan(0).and(ray.z.greaterThanEqual(0)), () => {
        const offset = ray.sub(effects.uSun.mul(along));
        const shadow = float(1).sub(smoothstep(0.54, 0.98, length(offset.mul(vec3(1, 1, 1.2)))));
        vis.mulAssign(float(1).sub(shadow.mul(effects.uSmokeMeta.element(i).x)));
      });
    });
    return vis;
  })();
}

function getSmokeVisibility(effects: MapEffects) {
  let node = sharedSmokeVis.get(effects);
  if (!node) {
    node = buildSmokeVisibilityNode(effects);
    sharedSmokeVis.set(effects, node);
  }
  return node;
}

// map_full.wgsl::{eval_directional_lightmap,generic_directional_irradiance}.
// Blue is the ambient fraction. Recover direction Z from the packed disk.
function buildDirectionMod(effects: MapEffects, normalSample: any, generic: boolean) {
  const nTan = normalize(normalSample.xyz.mul(2).sub(1));
  const packed = effects.uDirectionTex;
  const minZ = 0.0872;
  const maxXY = generic ? 0.9961908459663391 : Math.sqrt(1 - minZ * minZ);
  const raw = packed.xy.mul(2).sub(1);
  const xy = raw.mul(float(maxXY).div(max(length(raw), maxXY)));
  let z = sqrt(max(float(1).sub(dot(xy, xy)), generic ? 0 : minZ * minZ));
  if (generic) {
    const curvature = length(fwidth(normalLocal)).div(max(length(fwidth(positionLocal)), 1e-6));
    const weight = float(1).sub(smoothstep(0.01, 0.1, curvature)).mul(0.8);
    const factor = mix(0.1, 2, clamp(float(1).sub(z).mul(1.5), 0, 1));
    z = z.mul(mix(1, factor, weight));
  }
  // Normalizing the direction cancels out in the dot / Z ratio.
  const diffuse = max(dot(vec3(xy, z), nTan), 0).div(z);
  return mix(diffuse, float(1), packed.b);
}

function vertexIrradiance() {
  // The native vertex stage decodes before interpolation.
  const v = attribute('_vlight', 'vec4');
  return varying(vec4(v.rgb.mul(v.rgb).mul(25), v.a));
}

// map_full.wgsl §8. The geometric term is a floor. Only the variation
// of the final shaded normal broadens highlights on a flat surface.
function surfaceRoughness(authored: Node<'float'>, filterNormals: boolean) {
  const gx = dFdx(normalViewGeometry), gy = dFdy(normalViewGeometry);
  const floor = pow(clamp(max(dot(gx, gx), dot(gy, gy)), 0, 1), 0.333);
  const r = max(authored, floor);
  if (!filterNormals) return r;
  const nx = dFdx(normalView), ny = dFdy(normalView);
  const variance = min(dot(nx, nx).add(dot(ny, ny)).mul(0.12), 0.06);
  return sqrt(clamp(r.mul(r).add(variance), 0.05 ** 2, 1));
}

type DirectLight = Parameters<PhysicalLightingModel['direct']>[0];

// Three's default model accumulates sky and hemisphere diffuse on top of
// baked lighting and applies its own BRDF to the sun. Keep its local lights
// and PMREM reflections, but use map_full.wgsl's diffuse and direct terms.
class Source2Lighting extends PhysicalLightingModel {
  private readonly nodes: SharedNodes;
  private readonly surface: Source2Surface;
  private sunlight?: Node<'vec3'>;

  constructor(nodes: SharedNodes, surface: Source2Surface) {
    super();
    this.nodes = nodes;
    this.surface = surface;
  }

  override direct(input: DirectLight, builder: NodeBuilder) {
    const light = (input.lightNode as AnalyticLightNode<Light>).light;
    if (!(light instanceof DirectionalLight)) {
      super.direct(input, builder);
      return;
    }
    if (light.userData.studio) return;
    const l = input.lightDirection as Node<'vec3'>;
    const nDotL = max(dot(normalView, l), 0);
    // ArenaScene scales the key by pi for Three's Lambert materials.
    const incident = (input.lightColor as Node<'vec3'>).mul(1 / Math.PI).mul(this.nodes.sunVisibility);
    const sun = incident.mul(nDotL);
    if (this.nodes.reflectionSky) this.sunlight = sun;
    const diffuse = input.reflectedLight.directDiffuse as Node<'vec3'>;
    if (this.nodes.layeredPaint) {
      // Diffuse sunlight passes through the finish twice. Attenuate
      // both the incident and outgoing rays with rough Schlick Fresnel
      // instead of adding a full diffuse lobe beneath the highlights.
      const edge = max(float(.04), roughness.oneMinus());
      const transmit = (cosine: Node<'float'>) =>
        mix(float(.96), edge.oneMinus(), pow(clamp(cosine.oneMinus(), 0, 1), 5));
      const nv = dot(normalView, positionViewDirection);
      diffuse.addAssign(sun.mul(diffuseContribution).mul(transmit(nv)).mul(transmit(nDotL)));
    } else diffuse.addAssign(sun.mul(diffuseContribution));
    if (this.nodes.transmitSun) {
      // As in map_full.wgsl, a thin leaf transmits sunlight through its
      // geometric back face. The mapped normal still shades the front.
      const through = max(dot(select(frontFacing, normalViewGeometry.negate(), normalViewGeometry), l), 0);
      diffuse.addAssign(incident.mul(through).mul(diffuseContribution));
    }
    if (this.surface.generic && !this.surface.specular[0]) return;

    const h = normalize(l.add(positionViewDirection));
    const nDotH = dot(normalView, h);
    const lDotH = max(dot(l, h), 0);
    const a = roughness.mul(roughness);
    const d = a.div(nDotH.mul(nDotH).mul(a.mul(a).sub(1)).add(1));
    const f0 = specularColorBlended.rgb;
    const specular = input.reflectedLight.directSpecular as Node<'vec3'>;
    if (this.surface.generic) {
      // shadow_sample.wgsl::{csgo_sun_ggx,csgo_sun_fresnel}.
      const r = roughness.add(1);
      const k = r.mul(r).mul(0.125);
      const nDotV = max(dot(normalView, positionViewDirection), 0);
      const g = mix(nDotL, 1, k).mul(mix(nDotV, 1, k)).mul(4);
      const fresnel = mix(f0, vec3(1), pow(max(float(1).sub(lDotH), 1e-6), 5));
      specular.addAssign(sun.mul(fresnel).mul(d.mul(d).div(g)));
    } else {
      const g = max(lDotH.mul(lDotH), 1e-6).mul(roughness.mul(4).add(2));
      specular.addAssign(sun.mul(f0).mul(d.mul(d).div(g)));
    }
  }

  override indirect(builder: NodeBuilder) {
    const { reflectedLight } = builder.context as { reflectedLight: DirectLight['reflectedLight'] };
    const { bakedRgb } = this.nodes;
    const wantReflections = !this.surface.generic || this.surface.specular[1];
    if (!bakedRgb || wantReflections) super.indirect(builder);
    if (bakedRgb) {
      const indirect = reflectedLight.indirectDiffuse as Node<'vec3'>;
      indirect.assign(diffuseContribution.mul(bakedRgb));
      if (this.nodes.reflectionSky && this.sunlight) {
        // map_full.wgsl normalizes local reflections by the sum of direct
        // and indirect irradiance. Our environment is sky-only. Use the
        // lit/sky ratio to temper blue glare on occluded walls as well.
        const incoming = bakedRgb.add(this.sunlight);
        const scale = min(float(1.75).div(max(length(incoming), 1e-4)), 1);
        const env = reflectedLight.indirectSpecular as Node<'vec3'>;
        const skyWeight = clamp(incoming.div(max(this.nodes.reflectionSky, vec3(.001))), 0, 1);
        // Rough, pigmented surfaces tint the local bounce. For neutral
        // walls, retain the ambient component from both hemispheres.
        const chroma = max(diffuseColor.r, max(diffuseColor.g, diffuseColor.b))
          .sub(min(diffuseColor.r, min(diffuseColor.g, diffuseColor.b)));
        const exposure = mix(vec3(1), skyWeight, clamp(normalLocal.z.add(chroma.mul(3)), 0, 1));
        env.mulAssign(incoming.mul(scale).mul(normalize(bakedRgb.add(.001)).mul(.5).add(1)).mul(exposure));
      }
    }
    const directSpec = reflectedLight.directSpecular as Node<'vec3'>;
    if (!this.surface.generic || this.surface.specular[0]) directSpec.mulAssign(this.nodes.materialOcclusion);
    else directSpec.assign(vec3(0));
  }
}

function buildWaterColorNode(water: Water, effects: MapEffects, bakedRgb: any, bakedAlpha: any, smokeVis: any) {
  const uTime = effects.uWaterTime;
  const uSun = effects.uSun;
  const uSunColor = effects.uSunColor;
  const uSkyColor = effects.uSkyColor;
  const waveScale = vec2(water.waveScale[0], water.waveScale[1]);
  const waterFog = vec3(water.fogColor[0], water.fogColor[1], water.fogColor[2]);
  const decayCol = vec3(water.decayColor[0], water.decayColor[1], water.decayColor[2]);
  const glintRefl = float(water.reflectance);
  const fresnelExp = float(Math.max(1, water.fresnelExponent));
  const specPower = float(Math.max(16, water.specularPower));

  const travel = uTime.mul(water.speed * 0.5);
  const dirVec = vec2(Math.sin(water.direction), Math.cos(water.direction));
  const p1 = positionLocal.xy.div(30).div(max(waveScale, vec2(0.05)))
    .add(dirVec.mul(travel)).mul(6.2831853);
  const w1 = sin(p1.add(cos(p1.yx))).mul(water.normalStrength * 0.08);
  const p2 = positionLocal.xy.div(16).div(max(waveScale, vec2(0.05)))
    .add(vec2(dirVec.y.negate(), dirVec.x).mul(travel.mul(1.3))).mul(6.2831853);
  const w2 = sin(p2.add(cos(p2.yx))).mul(water.normalStrength * 0.045);
  const slope = w1.add(w2);
  const n = normalize(vec3(slope.x, 1, slope.y.negate()));

  // Native absorption depends on the water column in metres, not the
  // camera-to-bed distance. Reject refractions that land on foreground props.
  const metersPerUnit = float(0.01).div(effects.uWaterScale);
  const surface = positionView.z.negate();
  const offset = clamp(float(0.035).div(max(surface.mul(metersPerUnit), 0.25)), 0, 0.04);
  const refractedUv = clamp(screenUV.add(n.xz.mul(offset)), vec2(0.001), vec2(0.999));
  const near = effects.uWaterCam.x;
  const far = effects.uWaterCam.y;
  const bed = near.mul(far).div(mix(far, near, viewportDepthTexture(refractedUv).r));
  const occluded = bed.lessThan(surface);
  const bedColor = viewportSharedTexture(select(occluded, screenUV, refractedUv)).rgb;
  const meters = clamp(bed.sub(surface).mul(metersPerUnit), 0, water.maxDepth);
  const decay = exp(vec3(1).sub(decayCol).mul(meters.mul(-water.decayStrength)));
  const fogMix = float(1).sub(exp(meters.mul(-water.fogStrength)));
  const transmitted = mix(bedColor.mul(decay), waterFog.mul(bakedRgb), fogMix);

  const viewDir = normalize(cameraPosition.sub(positionWorld));
  const fresnel = clamp(
    glintRefl.add(float(1).sub(glintRefl).mul(pow(float(1).sub(clamp(dot(n, viewDir), 0, 1)), fresnelExp))),
    0.02,
    0.98,
  );
  const sunDir = normalize(vec3(uSun.x, uSun.z, uSun.y.negate()));
  const alignSun = clamp(dot(reflect(viewDir.negate(), n), sunDir), 0, 1);
  const glint = pow(alignSun, specPower).mul(0.1).add(pow(alignSun, specPower.mul(10)));
  return mix(transmitted, uSkyColor, fresnel).add(uSunColor.mul(glint).mul(bakedAlpha).mul(fresnel).mul(smokeVis));
}

const IDENTITY_ROW0 = new Vector4(1, 0, 0, 0);
const IDENTITY_ROW1 = new Vector4(0, 1, 0, 0);
const IDENTITY_ROW2 = new Vector4(0, 0, 1, 0);

function matFloatRef(property: string, fallback = 0): any {
  const ref: any = materialReference(property, 'float');
  const origGet = ref.getValueFromReference.bind(ref);
  ref.getValueFromReference = (obj?: unknown) => {
    const target = obj ?? ref.reference;
    return target ? (origGet(target) ?? fallback) : fallback;
  };
  return ref;
}

function matVec4Ref(property: string, fallback: Vector4): any {
  const ref: any = materialReference(property, 'vec4');
  const origGet = ref.getValueFromReference.bind(ref);
  ref.getValueFromReference = (obj?: unknown) => {
    const target = obj ?? ref.reference;
    return target ? (origGet(target) ?? fallback) : fallback;
  };
  return ref;
}

function matTexRef(property: string, fallback: Texture, getUV?: () => any): any {
  const ref: any = materialReference(property, 'texture');
  const origGet = ref.getValueFromReference.bind(ref);
  ref.getValueFromReference = (obj?: unknown) => {
    const target = obj ?? ref.reference;
    return target ? (origGet(target) ?? fallback) : fallback;
  };
  ref.setNodeType('texture');
  // The exporter bakes UV transforms into the vertex streams.
  ref.node.setUpdateMatrix(false);
  ref.node.value = fallback;
  return getUV ? ref.context({ getUV }) : ref;
}

type Tone = `s2${'Tone' | 'Correct'}${0 | 1 | 2}`;
function applyToneRef(rgb: any, prefix: Tone) {
  const c = vec4(rgb.rgb, 1);
  const r0 = matVec4Ref(`${prefix}0`, IDENTITY_ROW0);
  const r1 = matVec4Ref(`${prefix}1`, IDENTITY_ROW1);
  const r2 = matVec4Ref(`${prefix}2`, IDENTITY_ROW2);
  return max(vec3(dot(c, r0), dot(c, r1), dot(c, r2)), vec3(0));
}

function assignToneRows(
  target: Record<string, unknown>,
  prefix: Tone,
  rows: number[] | undefined,
) {
  if (rows && rows.length >= 12) {
    target[`${prefix}0`] = new Vector4(rows[0], rows[1], rows[2], rows[3]);
    target[`${prefix}1`] = new Vector4(rows[4], rows[5], rows[6], rows[7]);
    target[`${prefix}2`] = new Vector4(rows[8], rows[9], rows[10], rows[11]);
  } else {
    target[`${prefix}0`] = new Vector4(1, 0, 0, 0);
    target[`${prefix}1`] = new Vector4(0, 1, 0, 0);
    target[`${prefix}2`] = new Vector4(0, 0, 1, 0);
  }
}

type SurfaceFinish = 'plaster' | 'render' | 'flowers' | 'masonry' | 'stucco' | 'trim' | undefined;

// The compact scene contains vertex paint but omits the original per-pixel
// tint masks. Identify the measured material families by scene revision and
// texture set, never by camera position or the colour of an arbitrary wall.
export function infernoFinish(map: string, revision: string,
  slots?: { base?: number; layer?: number; material: number }): SurfaceFinish {
  if (map !== 'de_inferno' || revision !== 'ac9390a2' || !slots) return;
  if (slots.base === 603) return 'flowers';
  if (slots.base === 66 && slots.material === 36) return 'trim';
  if (slots.base === 108 && slots.layer === 29 && (slots.material === 89 || slots.material === 90)) return 'stucco';
  if ((slots.base === 292 && slots.material === 234) || (slots.base === 699 && slots.material === 440)
    || (slots.base === 95 && slots.material >= 56 && slots.material <= 59)) return 'masonry';
  if (slots.base !== 108 || slots.layer !== 109) return;
  if (slots.material === 80 || slots.material === 81) return 'render';
  if (slots.material >= 74 && slots.material <= 79) return 'plaster';
}

interface SharedTemplateOpts {
  blend: boolean;
  response: boolean;
  signed: boolean;
  hasTintMask: boolean;
  finish: SurfaceFinish;
  kind: 'base' | 'paint' | 'decal' | 'decalMul' | 'glassLayered';
  hasLayer: boolean;
  hasThird: boolean;
  hasLightMap: boolean;
  vertexLight: boolean;
  generic: boolean;
  metalAlpha: boolean;
  normalTexCoord: number;
  transparent: boolean;
  hasAlphaTest: boolean;
  hasGlass: boolean;
  filterNormals: boolean;
}

// The compact map already has albedo, cavity and roughness. The companion
// table fits height and tint against those channels in the original VPK,
// so recovering either response requires no extra samplers.
const LUMA = vec3(.2126, .7152, .0722);
function predictors(raw: Node<'vec4'>, r: Node<'float'>) {
  return vec4(dot(raw.rgb, LUMA), raw.a, r, 1);
}

function layerColor(index: 0 | 1 | 2, raw: Node<'vec4'>, r: Node<'float'>, instance: Node<'vec3'>) {
  const inputs = predictors(raw, r);
  const ref = (field: string) => matVec4Ref(`s2${field}${index}`, IDENTITY_ROW0) as Node<'vec4'>;
  const mask = clamp(dot(inputs, ref('Mask')), 0, 1);
  const height = clamp(dot(inputs, ref('Height')), 0, 1);
  const params = ref('Color');
  const albedo = mix(applyToneRef(raw, `s2Correct${index}`), applyToneRef(raw, `s2Tone${index}`), mask);
  // map_full.wgsl::hb_layer_albedo preserves brightness when tinting a
  // wall. The exported vertex color already folds in model_tint_amount.
  const amount = mask.mul(params.x).mul(min(instance.r, min(instance.g, instance.b)).oneMinus());
  const hue = normalize(max(instance, vec3(.001)));
  const luma = dot(albedo, LUMA);
  const level = min(luma.div(dot(hue, LUMA)), luma.mul(3).mul(max(instance.r, max(instance.g, instance.b))));
  const multiplier = ref('Overlay');
  const strength = mix(float(1), select(multiplier.w.greaterThan(0), mask, mask.oneMinus()), multiplier.w.abs());
  const color = clamp(mix(albedo, hue.mul(level), amount), 0, 1).mul(mix(vec3(1), multiplier.rgb, strength));
  const levels = ref('Levels');
  const occlusion = mix(levels.x, levels.z, pow(max(raw.a, .0001), levels.y));
  return { color, height, params, range: ref('Range'), occlusion, hasAO: levels.w };
}

type Band = ReturnType<typeof layerColor>;

// Source 2 has two paint systems. A signed band adds the painted height
// to the preceding layer. The earlier relief model uses overlapping
// ranges, and the direction of the upper slope depends on softness.
function layerWeight(signed: boolean, base: Band, top: Band, under: Node<'float'>,
  paint: Node<'float'>, softness: Node<'float'>) {
  const p = clamp(paint.mul(1.1).sub(.05), 0, 1);
  const band = top.range;
  const soft = clamp(softness.add(band.z), .0001, 1);
  const upper = top.height.sub(band.y);
  const mask = mix(.5, top.height, band.w).mul(2);
  if (signed) {
    const height = upper.mul(band.x).add(p.mul(2).sub(1));
    const diff = height.sub(under.mul(top.params.w));
    const quarter = soft.mul(.25), edge = quarter.add(.02);
    const high = clamp(p.add(diff.mul(.1)).add(quarter).sub(.78).div(edge), 0, 1);
    const low = clamp(p.add(diff.mul(.05)).sub(.05).div(edge), 0, 1);
    const cross = clamp(diff.div(soft.mul(2)).add(.5), 0, 1);
    const weight = clamp(mix(cross, 1, high).mul(low).mul(mask), 0, 1);
    return { weight, carry: mix(under, max(under, height), weight) };
  }
  const scale = base.range.x.add(soft);
  const full = band.x.add(soft);
  const low = base.range.y.mul(scale).negate().sub(band.y.oneMinus().mul(full)).sub(soft);
  const high = base.range.y.oneMinus().mul(scale).add(band.y.mul(full));
  const height = mix(low, high, p).add(upper.mul(band.x.sub(soft)));
  const peak = max(under, height);
  const a = max(under.sub(peak).add(soft), 0);
  const b = max(height.sub(peak).add(soft), 0);
  const weight = clamp(b.div(a.add(b).add(.0001)).mul(mask), 0, 1);
  return { weight, carry: peak };
}

function paintLayers(opts: SharedTemplateOpts, base: Node<'vec4'>, detail: Node<'vec4'>, tint: Node<'vec3'>) {
  const ground = layerColor(0, base, detail.a, tint);
  let color = ground.color;
  let occlusion = mix(materialAO, ground.occlusion, ground.hasAO);
  let alpha = base.a;
  if (opts.hasLayer) {
    const paint = attribute('_paint', 'vec4');
    const coords = attribute('_layers', 'vec4');
    const delta = ground.height.sub(ground.range.y);
    let carry = delta.mul(ground.range.x);
    const compose = (index: 1 | 2, sample: Node<'vec4'>, fraction: Node<'float'>) => {
      const top = layerColor(index, sample, float(0), tint);
      if (index === 1 && !opts.signed) {
        carry = delta.mul(ground.range.x.add(clamp(paint.a.add(top.range.z), .0001, 1)));
      }
      const result = layerWeight(opts.signed, ground, top, carry, fraction, paint.a);
      carry = result.carry;
      const weight = select(result.weight.greaterThan(.05), result.weight, float(0));
      const overlay = pow(max(top.color, vec3(.0001)), vec3(1 / 2.2)).mul(2);
      color = mix(color.mul(mix(vec3(1), overlay, weight.mul(top.params.y))), top.color, weight.mul(top.params.z));
      occlusion = mix(occlusion, top.occlusion, weight.mul(top.hasAO));
      alpha = mix(alpha, sample.a, weight);
    };
    compose(1, matTexRef('s2LayerMap', NEUTRAL_WHITE_TEX, () => coords.xy), paint.x);
    if (opts.hasThird) compose(2, matTexRef('s2ThirdMap', NEUTRAL_WHITE_TEX, () => coords.zw), paint.y);
  }
  return { color, alpha, occlusion };
}

function getSharedMapNodes(
  key: string,
  opts: SharedTemplateOpts,
  diorama: DioramaCutUniforms,
  effects: MapEffects,
): SharedNodes {
  let cache = sharedVariantCache.get(diorama);
  if (!cache) {
    cache = new Map();
    sharedVariantCache.set(diorama, cache);
  }
  const existing = cache.get(key);
  if (existing) return existing;

  // Recover measured normal variance before evaluating the directional
  // lightmap and sun, leaving the packed roughness unchanged.
  const detail: Node<'vec4'> = matTexRef('normalMap', NEUTRAL_NORMAL[opts.normalTexCoord]);
  const transmitSun = opts.finish === 'flowers';
  const stone = opts.finish === 'masonry' || opts.finish === 'stucco' || opts.finish === 'plaster';
  const boost = matFloatRef('s2Slope', 1) as Node<'float'>;
  const normalSample = vec4(detail.xy.sub(.5).mul(boost).add(.5), detail.zw);
  const tint = attribute('color', 'vec4');
  let materialOcclusion: Node<'float'> = materialAO;
  if (opts.generic) {
    const scale = matFloatRef('s2AOScale');
    materialOcclusion = select(scale.greaterThan(0), clamp(mix(float(1), materialAO.mul(2), scale), 0, 1), materialAO);
  }

  let composedRgb: any;
  let composedAlpha: any;
  let glassTint = tint.rgb;

  if (opts.kind === 'base') {
    // materialOpacity alone ignores the RGBA base texture. Keep the raw
    // texture alpha for metalness before applying the vertex/material fade.
    const base = vec4(materialColor as unknown as Node<'vec4'>);
    composedRgb = base.rgb;
    composedAlpha = base.a;
  } else {
    const baseSample = matTexRef('s2BaseMap', NEUTRAL_WHITE_TEX);
    composedRgb = baseSample.rgb.mul(materialColor.rgb);
    composedAlpha = baseSample.a;

    if (opts.response) {
      const layers = paintLayers(opts, vec4(baseSample), detail, tint.rgb);
      composedRgb = layers.color.mul(materialColor.rgb);
      composedAlpha = layers.alpha;
      materialOcclusion = layers.occlusion;
    } else if (opts.kind === 'paint') {
      composedRgb = applyToneRef(composedRgb, 's2Tone0');
      if (opts.hasLayer) {
        const layerAttr = attribute('_layers', 'vec4');
        const paintAttr = attribute('_paint', 'vec4');
        const upper = matTexRef('s2LayerMap', NEUTRAL_WHITE_TEX, () => layerAttr.xy);
        const upperRgb = applyToneRef(upper.rgb, 's2Tone1');
        if (opts.blend) {
          const params = matVec4Ref('s2Blend', IDENTITY_ROW0) as Node<'vec4'>;
          const edge = matVec4Ref('s2Border', IDENTITY_ROW0) as Node<'vec4'>;
          const inputs = predictors(mix(vec4(baseSample), vec4(upper), params.y), float(0));
          const threshold = clamp(dot(inputs, matVec4Ref('s2Threshold', IDENTITY_ROW0)), 0, 1);
          const red = clamp(dot(inputs, matVec4Ref('s2Red', IDENTITY_ROW0)), 0, 1);
          const width = select(params.x.lessThan(0), max(paintAttr.a, .1),
            select(params.x.equal(0), max(red, .02), params.x));
          const w = smoothstep(threshold.sub(width), threshold.add(width), paintAttr.x);
          const rim = smoothstep(0, params.w, w.sub(.5).add(params.z).abs()).oneMinus();
          composedRgb = mix(composedRgb, upperRgb, w).mul(mix(vec3(1), edge.rgb, edge.a.mul(rim)));
          composedAlpha = mix(composedAlpha, upper.a, w);
        } else {
          composedRgb = mix(composedRgb, upperRgb, paintAttr.x);
          composedAlpha = mix(composedAlpha, upper.a, paintAttr.x);
        }
        if (opts.hasThird) {
          const topLayer = matTexRef('s2ThirdMap', NEUTRAL_WHITE_TEX, () => layerAttr.zw);
          const topRgb = applyToneRef(topLayer.rgb, 's2Tone2');
          composedRgb = mix(composedRgb, topRgb, paintAttr.y);
          composedAlpha = mix(composedAlpha, topLayer.a, paintAttr.y);
        }
      }
    } else if (opts.kind === 'decal' || opts.kind === 'decalMul') {
      if (opts.hasLayer) {
        const layerAttr = attribute('_layers', 'vec4');
        const decal = matTexRef('s2LayerMap', NEUTRAL_WHITE_TEX, () => layerAttr.xy);
        const decalRgb = opts.kind === 'decalMul' ? decal.rgb.mul(composedRgb) : decal.rgb;
        composedRgb = mix(composedRgb, decalRgb, decal.a);
      }
    } else if (opts.kind === 'glassLayered' && opts.hasLayer) {
      const tintTex = matTexRef('s2LayerMap', NEUTRAL_WHITE_TEX);
      glassTint = tint.rgb.mul(tintTex.rgb);
    }
  }

  let bakedRgb: Node<'vec3'> | null = null;
  let bakedAlpha: any = float(1);
  if (opts.hasLightMap) {
    const lm = matTexRef('s2LightMap', NEUTRAL_WHITE_TEX, () => uv(1));
    const irradiance = lm.rgb.mul(lm.rgb).mul(25);
    let lmRgb = irradiance.mul(buildDirectionMod(effects, normalSample, opts.generic));
    bakedAlpha = lm.a;
    if (opts.vertexLight && !opts.generic) {
      const vRgb = vertexIrradiance().rgb;
      const peak = max(irradiance.r, max(irradiance.g, irradiance.b));
      const vPeak = max(vRgb.r, max(vRgb.g, vRgb.b));
      const covered = smoothstep(1 / 1024, 1 / 256, peak.div(max(vPeak, float(1e-6))));
      lmRgb = select(vPeak.greaterThan(0), mix(vRgb, lmRgb, covered), lmRgb);
    }
    bakedRgb = lmRgb;
  } else if (opts.vertexLight) {
    const v = vertexIrradiance();
    bakedRgb = v.rgb;
    bakedAlpha = v.a;
  }

  // Many inside-only ceilings are also the exterior roof seen from above.
  // Keep the authored albedo, but never project interior radiance or the
  // indoor sun mask onto the outside. Three flips the normal for DoubleSide.
  // A ceiling exposed by slicing off a higher floor is still indoors.
  const outside = diorama.uFloorRange.y.greaterThanEqual(UNBOUNDED_Z);
  if (bakedRgb) {
    const sky = effects.uSkyColor.mul(clamp(normalLocal.z.mul(-0.5).add(0.5), 0, 1));
    // The two sides of a leaf share the same baked sample and sun mask.
    bakedRgb = transmitSun ? bakedRgb.mul(materialOcclusion) :
      select(frontFacing, bakedRgb.mul(materialOcclusion), select(outside, sky, vec3(0.16)));
  }
  const smokeVis = getSmokeVisibility(effects);
  const visibility = transmitSun ? bakedAlpha : select(frontFacing, bakedAlpha, select(outside, float(1), float(0)));
  const sunVisibility = clamp(visibility.mul(smokeVis), 0, 1);
  let pigment = tint.rgb;
  if (opts.response) {
    pigment = vec3(1);
  } else if (opts.hasTintMask) {
    const mask = dot(predictors(vec4(composedRgb, composedAlpha), float(0)), matVec4Ref('s2Tint', IDENTITY_ROW0));
    pigment = mix(vec3(1), tint.rgb, clamp(mask, 0, 1));
  } else if (opts.finish === 'flowers') {
    // The authored red tint is for the petals. Green texels are leaves.
    const green = smoothstep(-.006, .036, composedRgb.g.sub(composedRgb.r));
    pigment = mix(tint.rgb.mul(1.55), vec3(1.33, 1.39, .68), green);
  } else if (opts.finish === 'trim') {
    // The pale stone edging is a blended decal. Recover its coverage
    // without using the alpha channel as the stone cavity mask below.
    pigment = tint.rgb.mul(1.18);
    composedAlpha = smoothstep(.15, .85, composedAlpha);
  } else if (opts.finish === 'stucco') {
    const warm = clamp(tint.r.sub(tint.b).mul(3.5), 0, 1);
    pigment = mix(tint.rgb, pow(tint.rgb, vec3(.69)).mul(1.74), warm);
  } else if (opts.finish === 'plaster' || opts.finish === 'render') {
    // On the walls the lower render and flaked edges expose pale mortar.
    // Let neutral walls weather towards mortar and break up the coloured
    // paint along seams in the AO and roughness maps. A neutral fallback
    // normal has alpha 1, so use paint alone until detail arrives.
    const warm = clamp(tint.r.sub(tint.b).mul(3.5), 0, 1);
    const mortar = vec3(.88, .79, .71);
    if (opts.finish === 'render') {
      pigment = mix(tint.rgb, mortar, warm);
    } else {
      const wear = attribute('_paint', 'vec2').x;
      const cavity = clamp(float(1).sub(materialAO).mul(3), 0, 1);
      const crease = select(normalSample.a.lessThan(.999), normalSample.a.sub(.63).mul(4), float(0));
      const chip = smoothstep(.625, .734, wear.add(cavity.add(crease).mul(.62)));
      const binder = pow(tint.rgb, vec3(.55)).mul(1.52);
      pigment = mix(mix(tint.rgb, mortar, sqrt(wear)), mix(binder, mortar.mul(1.55), chip), warm);
    }
  }
  let colorNode = composedRgb.mul(pigment);
  if (stone && !opts.response) {
    // These opaque tiles also carry cavity detail in their colour alpha.
    // Limit darkening to the deep seams, preserving the broad AO gradient.
    colorNode = colorNode.mul(clamp(composedAlpha.mul(1.07), .5, 1));
  }
  const normalNode = normalMap(normalSample.xyz);
  const raw = materialRoughness.mul(normalSample.a);
  const roughnessNode = surfaceRoughness(clamp(opts.hasGlass ? raw.mul(tint.a) : raw, 0.04, 1), opts.filterNormals);
  const metalnessNode = opts.metalAlpha ? clamp(composedAlpha, 0, 1) : materialMetalness;

  composedAlpha = composedAlpha.mul(materialOpacity).mul(tint.a);
  let opacityNode: any;
  if (opts.hasGlass) {
    // map_full.wgsl::shade_glass. The base image describes dust. The
    // separate tint controls light transmitted through the pane.
    const dust = mix(matFloatRef('s2GlassMin'), matFloatRef('s2GlassMax', 1), clamp(composedAlpha, 0, 1));
    const geomV = dot(normalViewGeometry, positionViewDirection);
    const path = inverseSqrt(geomV.mul(geomV).mul(4 / 9).add(5 / 9));
    const noV = clamp(dot(normalView, positionViewDirection), 0, 1);
    const fresnel = mix(0.04, 1, pow(noV.oneMinus(), 5));
    const transmission = pow(glassTint, vec3(path)).mul(fresnel.oneMinus()).mul(dust.oneMinus());
    opacityNode = dot(transmission, vec3(0.2125, 0.7154, 0.0721)).oneMinus();
    colorNode = composedRgb.mul(dust).mul(transmission.mul(pow(glassTint, vec3(1.6))).add(1));
  } else if (opts.transparent) {
    opacityNode = composedAlpha;
  }

  const dioramaMask = getDioramaMask(diorama);
  const maskShadowNode = opts.hasAlphaTest
    ? dioramaMask.and(composedAlpha.greaterThanEqual(materialAlphaTest))
    : dioramaMask;

  const maskNode = maskShadowNode.and(createSightlineMask(diorama));
  const built: SharedNodes = {
    colorNode, normalNode, roughnessNode, metalnessNode, bakedRgb, sunVisibility, opacityNode, maskNode, maskShadowNode,
    transmitSun, materialOcclusion, layeredPaint: opts.response || opts.blend,
    reflectionSky: stone || opts.finish === 'trim' || opts.response || opts.blend ? effects.uSkyColor : undefined,
  };
  cache.set(key, built);
  return built;
}

/** Share TSL templates across map materials and keep the detail texture slots stable. */
export function createSource2MapMaterial(
  source: MeshStandardMaterial,
  surface: Source2Surface,
  textures: Texture[],
  scene: Group,
  light: MapLighting,
  diorama: DioramaCutUniforms,
  effects: MapEffects,
  aoTexCoord = 0,
  normalTexCoord = 0,
  finish?: SurfaceFinish,
  profile?: SurfaceProfile,
): MeshStandardNodeMaterial {
  const mat = new MeshStandardNodeMaterial();
  const bag = mat as unknown as Record<string, unknown>;
  mat.name = source.name;
  mat.side = DoubleSide;
  mat.color.copy(source.color);
  mat.roughness = Math.max(source.roughness, light.sunShadow.min_roughness);
  mat.metalness = source.metalness;
  mat.transparent = source.transparent;
  mat.opacity = source.opacity;
  mat.alphaTest = source.alphaTest;

  const { layer, third, glass, alpha, overlay } = surface;
  const layered = layer !== null && !glass;

  if (source.map) source.map.colorSpace = SRGBColorSpace;
  for (const idx of [layer, third]) {
    if (idx !== null && textures[idx]) textures[idx].colorSpace = SRGBColorSpace;
  }

  const lightMapTex = surface.lightmap ? textures[scene.userData.lightMap] : undefined;
  // watch3d_export/lighting.rs packs sqrt(irradiance)/5 and sun visibility.
  // Three's built-in lightMap would add the encoded RGB as a second light.
  if (lightMapTex) bag.s2LightMap = lightMapTex;

  if (mat.transparent || overlay) {
    mat.depthWrite = false;
  }
  if (overlay) {
    mat.polygonOffset = true;
    mat.polygonOffsetFactor = mat.polygonOffsetUnits = -1;
  }
  if (alpha === 'Additive') mat.blending = AdditiveBlending;
  if (alpha === 'Multiply' || alpha === 'Mod2x') {
    // map_lighting_gpu/pipeline_variants.rs multiplies straight RGB,
    // independently compositing alpha. Three's Multiply requires premultiplication.
    mat.blending = CustomBlending;
    mat.blendSrc = DstColorFactor;
    mat.blendDst = alpha === 'Multiply' ? ZeroFactor : SrcColorFactor;
    mat.blendSrcAlpha = OneFactor;
    mat.blendDstAlpha = OneMinusSrcAlphaFactor;
    // A multiplier is a linear coefficient. A color material can share
    // this image (Cache), so keep the sRGB sampler intact for that draw.
    if (source.map) {
      source.map = source.map.clone();
      source.map.colorSpace = NoColorSpace;
    }
  }

  if (glass) {
    bag.s2GlassMin = glass[0];
    bag.s2GlassMax = glass[1];
    // Dust is already weighted by coverage. Specular stays visible on
    // clean panes, and the destination receives the transmitted fraction.
    mat.blending = CustomBlending;
    mat.blendSrc = mat.blendSrcAlpha = OneFactor;
    mat.blendDst = mat.blendDstAlpha = OneMinusSrcAlphaFactor;
  }

  // Dedicated water refraction shader (0-2 meshes per map).
  if (surface.water) {
    let bakedRgb: any = vec3(0);
    let bakedAlpha: any = float(1);
    if (lightMapTex) {
      const lm = matTexRef('s2LightMap', NEUTRAL_WHITE_TEX, () => uv(1));
      bakedRgb = lm.rgb.mul(lm.rgb).mul(25);
      bakedAlpha = lm.a;
    } else if (surface.vertexLight) {
      const v = vertexIrradiance();
      bakedRgb = v.rgb;
      bakedAlpha = v.a;
    }
    const smokeVis = getSmokeVisibility(effects);
    const frontRgb = buildWaterColorNode(surface.water, effects, bakedRgb, bakedAlpha, smokeVis);
    mat.lights = false;
    mat.colorNode = select(frontFacing, frontRgb, vec3(...surface.water.fogColor));
    mat.maskNode = getDioramaMask(diorama).and(createSightlineMask(diorama));
    return mat;
  }

  mat.lights = !(surface.unlit || alpha === 'Multiply' || alpha === 'Mod2x');
  mat.normalMap = NEUTRAL_NORMAL[normalTexCoord];
  mat.aoMap = NEUTRAL_AO[aoTexCoord];

  const hasLayerTex = layer !== null && Boolean(textures[layer]);
  const hasThirdTex = third !== null && Boolean(textures[third]);
  const response = surface.mode === 'paint' && profile?.layers?.length === 1 + Number(hasLayerTex) + Number(hasThirdTex);
  const signed = response && !!profile?.signed;
  const blend = !!profile?.blend;
  const hasTintMask = !!profile?.tint;
  bag.s2Slope = profile?.slope ?? (finish === 'plaster' ? 1.5 : finish && !['render', 'flowers'].includes(finish) ? 2 : 1);
  bag.s2AOScale = profile?.ao ?? 0;
  if (profile?.tint) bag.s2Tint = new Vector4(...profile.tint);
  if (profile?.blend) {
    const { threshold, red, upper, softness, border } = profile.blend;
    bag.s2Threshold = new Vector4(...threshold);
    bag.s2Red = new Vector4(...red);
    bag.s2Blend = new Vector4(softness, Number(upper), border?.offset ?? 0, Math.max(border?.softness ?? 0, .02));
    bag.s2Border = border ? new Vector4(...border.tint, border.strength) : new Vector4(1, 1, 1, 0);
  }
  if (response) profile.layers?.forEach((band, i) => {
    assignToneRows(bag, `s2Correct${i as 0 | 1 | 2}`, band.correct ?? undefined);
    bag[`s2Height${i}`] = new Vector4(...band.height);
    bag[`s2Mask${i}`] = new Vector4(...band.mask);
    bag[`s2Range${i}`] = new Vector4(...band.range);
    bag[`s2Color${i}`] = new Vector4(...band.color);
    bag[`s2Levels${i}`] = new Vector4(...band.levels);
    bag[`s2Overlay${i}`] = new Vector4(...band.overlay);
  });
  let kind: SharedTemplateOpts['kind'] = 'base';
  if (surface.mode === 'paint') {
    kind = 'paint';
  } else if (layered && hasLayerTex) {
    kind = surface.mode === 'decalMul' ? 'decalMul' : 'decal';
  } else if (glass && hasLayerTex) {
    kind = 'glassLayered';
  }

  if (kind === 'base') {
    mat.map = source.map;
  } else {
    // Keep mat.map = null so `materialColor` is ONLY mat.color (avoiding albedo * albedo squaring).
    bag.s2BaseMap = source.map ?? NEUTRAL_WHITE_TEX;
    bag.s2LayerMap = hasLayerTex ? textures[layer!] : NEUTRAL_WHITE_TEX;
    bag.s2ThirdMap = hasThirdTex ? textures[third!] : NEUTRAL_WHITE_TEX;
    if (kind === 'paint') {
      assignToneRows(bag, 's2Tone0', surface.tones[0]);
      assignToneRows(bag, 's2Tone1', surface.tones[1]);
      assignToneRows(bag, 's2Tone2', surface.tones[2]);
    }
  }

  // watch3d_export/material.rs sets roughnessFactor to 1 when roughness
  // comes from the normal texture, and 0.75 for a constant surface.
  const filterNormals = mat.lights && !surface.generic && !glass && source.name !== 'csgo_foliage' &&
    source.roughness === 1;
  const key = [
    Number(response), Number(signed), Number(hasTintMask), Number(blend),
    kind,
    finish,
    kind === 'base' ? Number(Boolean(source.map)) : Number(hasLayerTex),
    Number(kind === 'paint' && hasLayerTex && hasThirdTex),
    Number(Boolean(lightMapTex)),
    Number(surface.vertexLight),
    Number(surface.generic),
    Number(surface.metalAlpha),
    Number(mat.lights),
    Number(surface.generic && surface.specular[0]),
    Number(surface.generic && surface.specular[1]),
    Number(mat.transparent),
    Number(source.alphaTest > 0),
    Number(Boolean(glass)),
    Number(filterNormals),
    aoTexCoord,
    normalTexCoord,
  ].join(':');

  const shared = getSharedMapNodes(key, {
    response, signed, hasTintMask, blend,
    kind,
    finish,
    hasLayer: hasLayerTex,
    hasThird: kind === 'paint' && hasLayerTex && hasThirdTex,
    hasLightMap: Boolean(lightMapTex),
    vertexLight: surface.vertexLight,
    generic: surface.generic,
    metalAlpha: surface.metalAlpha,
    normalTexCoord,
    transparent: mat.transparent,
    hasAlphaTest: source.alphaTest > 0,
    hasGlass: Boolean(glass),
    filterNormals,
  }, diorama, effects);

  mat.colorNode = shared.colorNode;
  mat.normalNode = shared.normalNode;
  mat.roughnessNode = shared.roughnessNode;
  mat.metalnessNode = shared.metalnessNode;
  if (mat.lights) {
    // MeshStandardNodeMaterial normally adds geometric roughness a second
    // time. Keep its metalness, F0 and diffuse split with the native floor.
    mat.setupVariants = () => {
      metalness.assign(shared.metalnessNode);
      roughness.assign(shared.roughnessNode);
      mat.setupSpecular();
      diffuseContribution.assign(diffuseColor.rgb.mul(metalness.oneMinus()));
    };
    mat.setupLightingModel = () => new Source2Lighting(shared, surface);
    if (shared.bakedRgb && surface.generic && !surface.specular[1]) mat.setupEnvironment = () => null;
  }
  if (shared.opacityNode) mat.opacityNode = shared.opacityNode;
  mat.maskNode = shared.maskNode;
  mat.maskShadowNode = shared.maskShadowNode;
  return mat;
}

export function attachSource2DetailMaps(
  material: MeshStandardNodeMaterial,
  normalTex: Texture | null,
  aoTex: Texture | null,
) {
  if (material.normalMap) material.normalMap = normalTex ?? NEUTRAL_NORMAL[material.normalMap.channel];
  if (material.aoMap) material.aoMap = aoTex ?? NEUTRAL_AO[material.aoMap.channel];
}

export function detachSource2DetailMaps(material: MeshStandardNodeMaterial) {
  attachSource2DetailMaps(material, null, null);
}
