import {
  CustomBlending,
  DoubleSide,
  OneFactor,
  OneMinusSrcAlphaFactor,
  type Vector2,
  type Vector3,
  type Vector4,
} from 'three';
import {
  Discard,
  Fn,
  If,
  abs,
  attribute,
  cameraPosition,
  cameraProjectionMatrix,
  cameraViewMatrix,
  cameraWorldMatrix,
  clamp,
  cos,
  cross,
  dot,
  exp,
  float,
  length,
  mat2,
  max,
  min,
  mix,
  modelWorldMatrix,
  normalize,
  perspectiveDepthToViewZ,
  positionLocal,
  pow,
  select,
  sin,
  smoothstep,
  sqrt,
  varyingProperty,
  vec2,
  vec3,
  vec4,
} from 'three/tsl';
import { NodeMaterial, type Node, type TextureNode, type UniformNode } from 'three/webgpu';

import { tslFireBloomTransmission, type FireBloomSmokeUniforms } from './fireBloomSmoke';
import { buildGroundFireShade } from './groundFireShader';
import { tslLinearToSrgb, tslMapTonemap } from './tslCommon';
import type { GlowKind } from './utilityParticles';

/** Numeric kind codes passed to the utility glow vertex/fragment shader. */
export const UTILITY_GLOW_CODE = {
  proceduralOutline: -3,
  outline: -2,
  incendiaryClimb: -1.75,
  center: -1,
  incendiaryFill: -0.75,
  incendiaryFlame: -0.5,
  molotovWarm: -0.25,
  tongue: 0,
  incendiaryGas: 0.25,
  molotovGas: 0.25,
  ctIgnitionBurst: 0.375,
  ctIgnitionSpray: 0.4375,
  sprite: 1,
  ground: 2,
  groundContact: 2.25,
  heFlare: 3,
  heLens: 4,
  heFireball: 5,
} as const satisfies Record<GlowKind, number>;

const GLOW_KIND_THRESHOLD = {
  proceduralOutlineMax: -2.5,
  outlineMax: -1.5,
  fireMax: 0.5,
  spriteMax: 1.5,
  heFlareMin: 2.5,
  heLensMin: 3.5,
  heFireballMin: 4.5,
} as const;

const UTILITY_SHADER_CONFIG = {
  spritePull: 40,
  heLensDirectSeconds: 0.04,
  rec709Luma: [0.2126, 0.7152, 0.0722] as const,
  puff: {
    uvScale: 0.3,
    seedOffset: [17.0, 31.0] as const,
    fineUvScale: 2.2,
    fineUvOffset: [0.37, 0.61] as const,
    coarseWeight: 0.75,
    fineWeight: 0.25,
    sceneDepthFadeWidth: 22.0,
    groundFadeWidth: 14.0,
    nearFadeRange: [12.0, 72.0] as const,
    discardAlpha: 0.004,
    bumpScale: 0.7,
    sunWrapBias: 0.35,
    sunWrapScale: 1.35,
    skyBase: 0.8,
    skyNormalY: 0.2,
    sunWeight: 0.32,
    noiseModBase: 0.88,
    noiseModAmp: 0.24,
  },
  gasAlphaRef: {
    startAge: 7.0,
    startVal: 0.999,
    midAge: 7.399256,
    midVal: 0.356872,
    endAge: 8.0,
    endVal: -0.01,
    slopeStart: -1.60831,
    slopeMid: -1.009,
    slopeEnd: -0.610697,
    baseline: 0.001,
  },
  he: {
    lensAspectY: 0.07,
    lensProxyRadius: 16.0,
    lensVisibilityDivisor: 6.0,
    lensVisibilityRange: [-8.0, 8.0] as const,
    flareDepthFadeWidth: 40.0,
    flareBloomGain: 16.0,
    flareDirectGain: 4.0,
    lensBloomDirectExposed: 2.35,
    lensBloomDirectCovered: 2.0,
    lensBloomAfter: 2.25,
    fireballEdgeBase: 0.65,
    fireballEdgeExposedBoost: 0.11,
    fireballDepthFeatherBase: 18.0,
    fireballDepthFeatherExposedDrop: 8.0,
    fireballIgnitionRange: [0.04, 0.24] as const,
    heatOrangeRgb: [1.0, 0.066626, 0.008023] as const,
    heatHotRgb: [1.0, 0.171441, 0.051269] as const,
    heatHotThreshold: 0.95,
  },
  fire: {
    angularFadeDefault: [0.45, 0.575] as const,
    angularFadeIgnitionBurst: [0.8, 0.925] as const,
    angularFadeGasEnd: [95.0, 2.0] as const,
    bloomAngularFade: [0.065, 0.11] as const,
    minAlpha: 1.0 / 255.0,
    minAxisLength: 0.001,
    eyeDistanceEpsilon: 0.0001,
    outlineDepthFadeWidth: 3.0,
    molotovOutlineCover: 0.45,
  },
} as const;

const HE_LENS_DIRECT_SECONDS = UTILITY_SHADER_CONFIG.heLensDirectSeconds;

/** The most a sprite moves towards the camera, in world units. */
export const SPRITE_PULL = UTILITY_SHADER_CONFIG.spritePull;

export interface UtilityLightingUniforms {
  readonly mapOutputLinear: UniformNode<'float', number>;
  readonly toneCurve: UniformNode<'vec4', Vector4>;
  readonly toneRange: UniformNode<'vec4', Vector4>;
  readonly sunDirection: UniformNode<'vec3', Vector3>;
  readonly sunColor: UniformNode<'vec3', Vector3>;
  readonly ambientColor: UniformNode<'vec3', Vector3>;
  readonly noiseMap: TextureNode;
  readonly sceneDepth: TextureNode;
  readonly hasSceneDepth: UniformNode<'float', number>;
  readonly depthRange: UniformNode<'vec2', Vector2>;
}

function cameraRight(): Node<'vec3'> {
  return cameraWorldMatrix.mul(vec4(1.0, 0.0, 0.0, 0.0)).xyz;
}

function cameraUp(): Node<'vec3'> {
  return cameraWorldMatrix.mul(vec4(0.0, 1.0, 0.0, 0.0)).xyz;
}

function cameraBack(): Node<'vec3'> {
  return cameraWorldMatrix.mul(vec4(0.0, 0.0, 1.0, 0.0)).xyz;
}

function clipToTopDownUv(clip: Node<'vec4'>): Node<'vec2'> {
  const ndc = clip.xy.div(clip.w);
  return vec2(ndc.x.mul(0.5).add(0.5), float(0.5).sub(ndc.y.mul(0.5)));
}

/** Instanced camera-facing or ground-disc smoke/scorch puff material. */
export function createPuffMaterial(lighting: UtilityLightingUniforms): NodeMaterial {
  const material = new NodeMaterial();
  material.transparent = true;
  material.depthWrite = false;
  material.side = DoubleSide;

  const vCorner = varyingProperty('vec2', 'vPuffCorner');
  const vWorld = varyingProperty('vec3', 'vPuffWorld');
  const vShape = varyingProperty('vec4', 'vPuffShape');
  const vMotion = varyingProperty('vec4', 'vPuffMotion');
  const vTint = varyingProperty('vec3', 'vPuffTint');
  const vDepth = varyingProperty('float', 'vPuffDepth');
  const vClip = varyingProperty('vec4', 'vPuffClip');

  material.vertexNode = Fn(() => {
    const puffCentre = attribute('puffCentre', 'vec3');
    const puffShape = attribute('puffShape', 'vec4');
    const puffMotion = attribute('puffMotion', 'vec4');
    const puffTint = attribute('puffTint', 'vec3');

    const centre = modelWorldMatrix.mul(vec4(puffCentre, 1.0)).xyz;
    const corner = positionLocal.xy.mul(2.0);
    const billboardOffset = cameraRight().mul(corner.x).add(cameraUp().mul(corner.y)).mul(puffShape.x);
    const discOffset = vec3(corner.x, 0.0, corner.y.negate()).mul(puffShape.x);
    const offset = select(puffShape.w.lessThan(0.5), billboardOffset, discOffset);
    const worldPos = centre.add(offset);

    const viewPos = cameraViewMatrix.mul(vec4(worldPos, 1.0));
    const clipPos = cameraProjectionMatrix.mul(viewPos);

    vCorner.assign(corner);
    vWorld.assign(worldPos);
    vShape.assign(puffShape);
    vMotion.assign(puffMotion);
    vTint.assign(puffTint);
    vDepth.assign(viewPos.z.negate());
    vClip.assign(clipPos);
    return clipPos;
  })();

  material.outputNode = Fn(() => {
    const pf = UTILITY_SHADER_CONFIG.puff;
    const r2 = dot(vCorner, vCorner);
    If(r2.greaterThanEqual(1.0), () => {
      Discard();
    });
    const spin = vMotion.y;
    const cs = cos(spin);
    const sn = sin(spin);
    const turned = mat2(cs, sn, sn.negate(), cs).mul(vCorner);
    const uv = turned.mul(pf.uvScale).add(vec2(...pf.seedOffset).mul(vMotion.x));
    const coarse = lighting.noiseMap.sample(uv).r;
    const fine = lighting.noiseMap.sample(uv.mul(pf.fineUvScale).add(vec2(...pf.fineUvOffset))).g;
    const noise = coarse.mul(pf.coarseWeight).add(fine.mul(pf.fineWeight));
    const density = float(1.0).sub(r2).mul(float(0.5).add(noise)).sub(vMotion.z.mul(float(pf.fineWeight).add(noise.mul(pf.coarseWeight))));
    const alpha = smoothstep(0.0, 0.5, density).mul(vShape.y).toVar();

    If(lighting.hasSceneDepth.greaterThan(0.5), () => {
      const uvDepth = clipToTopDownUv(vClip);
      const surface = lighting.sceneDepth.sample(uvDepth).r;
      const surfaceZ = perspectiveDepthToViewZ(surface, lighting.depthRange.x, lighting.depthRange.y).negate();
      alpha.mulAssign(smoothstep(0.0, pf.sceneDepthFadeWidth, surfaceZ.sub(vDepth)));
    }).Else(() => {
      alpha.mulAssign(smoothstep(vMotion.w, vMotion.w.add(pf.groundFadeWidth), vWorld.y));
    });
    alpha.mulAssign(smoothstep(pf.nearFadeRange[0], pf.nearFadeRange[1], vDepth));
    If(alpha.lessThan(pf.discardAlpha), () => {
      Discard();
    });

    const colour = vec3(vShape.z).toVar();
    If(vShape.w.lessThan(0.5), () => {
      const bump = vec2(coarse, fine).sub(0.5).mul(pf.bumpScale);
      const normal = normalize(
        cameraRight().mul(vCorner.x.add(bump.x))
          .add(cameraUp().mul(vCorner.y.add(bump.y)))
          .add(cameraBack().mul(sqrt(max(float(1.0).sub(r2), float(0.0))))),
      );
      const sun = clamp(dot(normal, lighting.sunDirection).add(pf.sunWrapBias).div(pf.sunWrapScale), 0.0, 1.0);
      const sky = float(pf.skyBase).add(normal.y.mul(pf.skyNormalY));
      const light = lighting.ambientColor.mul(sky).add(lighting.sunColor.mul(sun.mul(pf.sunWeight)));
      const hdr = vTint.mul(vShape.z).mul(light).mul(float(pf.noiseModBase).add(noise.mul(pf.noiseModAmp)));
      colour.assign(tslMapTonemap(hdr, lighting.toneCurve, lighting.toneRange));
    });

    const encoded = select(lighting.mapOutputLinear.greaterThan(0.5), colour, tslLinearToSrgb(colour));
    return vec4(encoded, alpha);
  })();

  return material;
}

export interface GlowMaterialOptions {
  readonly lighting: UtilityLightingUniforms;
  readonly flashSprite?: boolean;
  readonly flashMap?: TextureNode;
  readonly fireAtlas?: boolean;
  readonly incendiaryFire?: boolean;
  readonly heFlare?: boolean;
  readonly effectsBloom?: boolean;
  readonly bloomSmoke?: FireBloomSmokeUniforms;
  readonly fireTex?: TextureNode;
  readonly centerTex?: TextureNode;
  readonly outlineTex?: TextureNode;
  readonly gasTex?: TextureNode;
  readonly ignitionTex?: TextureNode;
  readonly molotovRadiance?: UniformNode<'vec4', Vector4>;
  readonly heFlareTex?: TextureNode;
  readonly heLensTex?: TextureNode;
  readonly heHeatTex?: TextureNode;
  readonly heFlameTex?: TextureNode;
  readonly heSmokeTex?: TextureNode;
}

function alphaReferenceCurve(
  age: Node<'float'>,
  startX: number,
  startY: number,
  endX: number,
  endY: number,
  slopeStart: number,
  slopeEnd: number,
): Node<'float'> {
  const duration = endX - startX;
  const t = clamp(age.sub(startX).div(duration), 0.0, 1.0);
  const hermite = t.mul(t).mul(float(3.0).sub(t.mul(2.0)));
  return mix(startY, endY, hermite).add(t.mul(float(1.0).sub(t)).mul(mix(slopeStart, -slopeEnd, t)).mul(duration));
}

function gasAlphaReference(age: Node<'float'>): Node<'float'> {
  const g = UTILITY_SHADER_CONFIG.gasAlphaRef;
  const firstHalf = alphaReferenceCurve(age, g.startAge, g.startVal, g.midAge, g.midVal, g.slopeStart, g.slopeMid);
  const secondHalf = alphaReferenceCurve(age, g.midAge, g.midVal, g.endAge, g.endVal, g.slopeMid, g.slopeEnd);
  const extra = select(age.lessThan(g.midAge), firstHalf, secondHalf);
  return select(age.lessThan(g.startAge), float(g.baseline), float(1.0).sub(extra));
}

function flameRamp(heat: Node<'float'>): Node<'vec3'> {
  return vec3(0.9, 0.2, 0.03).mul(smoothstep(0.0, 0.45, heat))
    .add(vec3(0.1, 0.36, 0.07).mul(smoothstep(0.4, 0.95, heat)))
    .add(vec3(0.0, 0.2, 0.3).mul(smoothstep(1.0, 1.3, heat)));
}

function heHeatRamp(heat: Node<'float'>): Node<'vec3'> {
  const he = UTILITY_SHADER_CONFIG.he;
  const orange = vec3(...he.heatOrangeRgb);
  const hot = vec3(...he.heatHotRgb);
  return mix(orange.mul(min(heat.div(he.heatHotThreshold), float(1.0))), hot, smoothstep(he.heatHotThreshold, 1.0, heat));
}

/** Instanced premultiplied glow/flame/explosion/flash sprite material. */
export function createGlowMaterial(options: GlowMaterialOptions): NodeMaterial {
  const { lighting, flashSprite = false, fireAtlas = false, incendiaryFire = false, heFlare = false, effectsBloom = false } = options;
  const hasSpriteDepth = fireAtlas || heFlare;

  const material = new NodeMaterial();
  material.transparent = true;
  material.depthWrite = false;
  material.side = DoubleSide;
  material.depthTest = !heFlare;
  material.forceSinglePass = incendiaryFire || heFlare;
  material.blending = CustomBlending;
  material.blendSrc = OneFactor;
  material.blendDst = OneMinusSrcAlphaFactor;

  const vCorner = varyingProperty('vec2', 'vGlowCorner');
  const vShape = varyingProperty('vec4', 'vGlowShape');
  const vMotion = varyingProperty('vec3', 'vGlowMotion');
  const vColor = varyingProperty('vec3', 'vGlowColor');
  const vFireUv = fireAtlas ? varyingProperty('vec2', 'vGlowFireUv') : null;
  const vSpriteClip = hasSpriteDepth ? varyingProperty('vec4', 'vGlowSpriteClip') : null;
  const vSpriteDepth = hasSpriteDepth ? varyingProperty('float', 'vGlowSpriteDepth') : null;
  const vBloomPosition = effectsBloom ? varyingProperty('vec3', 'vGlowBloomPos') : null;
  const vHeHeatUv = heFlare && !effectsBloom ? varyingProperty('vec2', 'vGlowHeHeatUv') : null;
  const vHeFlameUv = heFlare && !effectsBloom ? varyingProperty('vec2', 'vGlowHeFlameUv') : null;
  const vHeSmokeUv = heFlare && !effectsBloom ? varyingProperty('vec2', 'vGlowHeSmokeUv') : null;
  const vHeSmokeCrop = heFlare && !effectsBloom ? varyingProperty('vec4', 'vGlowHeSmokeCrop') : null;

  const lensVisibility = (uv: Node<'vec2'>, depth: Node<'float'>): Node<'float'> => {
    const inBounds = uv.x.greaterThanEqual(0.0)
      .and(uv.y.greaterThanEqual(0.0))
      .and(uv.x.lessThanEqual(1.0))
      .and(uv.y.lessThanEqual(1.0));
    const sampleUv = clamp(uv, 0.0, 1.0);
    const raw = lighting.sceneDepth.sample(sampleUv).level(float(0)).r;
    const surface = perspectiveDepthToViewZ(raw, lighting.depthRange.x, lighting.depthRange.y).negate();
    const [visMin, visMax] = UTILITY_SHADER_CONFIG.he.lensVisibilityRange;
    return select(inBounds, smoothstep(visMin, visMax, surface.sub(depth)), float(0.0));
  };

  material.vertexNode = Fn(() => {
    const code = UTILITY_GLOW_CODE;
    const thr = GLOW_KIND_THRESHOLD;
    const fc = UTILITY_SHADER_CONFIG.fire;
    const heCfg = UTILITY_SHADER_CONFIG.he;
    const glowCentre = attribute('glowCentre', 'vec3');
    const glowShape = attribute('glowShape', 'vec4');
    const glowMotion = attribute('glowMotion', 'vec3');
    const glowColor = attribute('glowColor', 'vec3');

    const culled = float(0.0).equal(1.0).toVar();
    if (effectsBloom) {
      const authored = heFlare
        ? glowShape.z.greaterThan(thr.heFlareMin).and(glowShape.z.lessThan(thr.heFireballMin))
        : glowShape.z.greaterThanEqual(thr.proceduralOutlineMax).and(glowShape.z.lessThanEqual(thr.fireMax));
      If(authored.not().or(glowShape.w.lessThanEqual(0.0)), () => {
        culled.assign(true);
      });
    }

    const centre = modelWorldMatrix.mul(vec4(glowCentre, 1.0)).xyz.toVar();
    const corner = positionLocal.xy.mul(2.0).toVar();
    const offset = vec3(0.0).toVar();
    const outShape = glowShape.toVar();
    const outMotion = glowMotion.toVar();
    const outColor = glowColor.toVar();
    const outClip = vec4(2.0, 2.0, 2.0, 1.0).toVar();

    If(culled.not(), () => {
      If(glowShape.z.lessThan(thr.fireMax), () => {
        if (fireAtlas && vFireUv) {
          const fireCropped = attribute('fireCropped', 'vec4');
          const fireUncropped = attribute('fireUncropped', 'vec4');
          If(glowShape.z.greaterThan(thr.proceduralOutlineMax), () => {
            const topDown = vec2(corner.x, corner.y.negate()).mul(0.5).add(0.5);
            const fuv = mix(fireCropped.xy, fireCropped.zw, topDown);
            vFireUv.assign(fuv);
            const span = max(fireUncropped.zw.sub(fireUncropped.xy), vec2(1e-6));
            const local = fuv.sub(fireUncropped.xy).div(span);
            corner.assign(vec2(local.x, float(1.0).sub(local.y)).mul(2.0).sub(1.0));
          });
        }
        const toCamera = normalize(cameraPosition.sub(centre));
        If(glowShape.z.lessThan(thr.outlineMax), () => {
          const trailHandled = float(0.0).equal(1.0).toVar();
          if (incendiaryFire) {
            If(glowShape.z.greaterThanEqual(code.outline), () => {
              const lift = glowMotion.y;
              const horizontal = sqrt(max(float(0.0), float(1.0).sub(lift.mul(lift))));
              const axis = vec3(cos(glowMotion.x).mul(horizontal), lift.negate(), sin(glowMotion.x).negate().mul(horizontal));
              const rawAcross = cross(axis, toCamera);
              const across = select(length(rawAcross).greaterThan(fc.minAxisLength), normalize(rawAcross), cameraRight());
              const along = corner.y.mul(0.5).add(0.5);
              const head = select(glowShape.z.equal(code.incendiaryClimb), float(0.2), float(0.8));
              offset.assign(
                across.mul(corner.x.mul(glowShape.x).mul(mix(0.25, 1.0, along)))
                  .add(axis.mul(head.sub(along).mul(glowShape.y))),
              );
              trailHandled.assign(true);
            });
          } else if (fireAtlas) {
            If(glowShape.z.equal(code.outline), () => {
              const lift = glowMotion.y;
              const horizontal = sqrt(max(float(0.0), float(1.0).sub(lift.mul(lift))));
              const axis = vec3(cos(glowMotion.x).negate().mul(horizontal), lift, sin(glowMotion.x).mul(horizontal));
              const rawAcross = cross(axis, toCamera);
              const across = select(length(rawAcross).greaterThan(fc.minAxisLength), normalize(rawAcross), cameraRight());
              const along = corner.y.mul(0.5).add(0.5);
              offset.assign(
                across.mul(corner.x.mul(glowShape.x).mul(mix(1.0, 0.25, along)))
                  .add(axis.mul(along.mul(glowShape.y))),
              );
              trailHandled.assign(true);
            });
          }
          If(trailHandled.not(), () => {
            const trail = normalize(vec3(cos(glowMotion.x).negate(), float(0.68), sin(glowMotion.x)));
            const rawAcross = cross(trail, toCamera);
            const across = select(length(rawAcross).greaterThan(fc.minAxisLength), normalize(rawAcross), cameraRight());
            offset.assign(across.mul(corner.x.mul(glowShape.x)).add(trail.mul(corner.y.mul(0.5).add(0.5).mul(glowShape.y))));
          });
        }).Else(() => {
          if (fireAtlas) {
            const roll = glowMotion.x;
            const cr = cos(roll);
            const sr = sin(roll);
            const card = mat2(cr, sr, sr.negate(), cr).mul(corner).toVar();
            if (incendiaryFire) {
              If(glowShape.z.equal(code.ctIgnitionBurst), () => {
                card.assign(vec2(corner.x.mul(glowMotion.x), corner.y));
              });
              If(glowShape.z.equal(code.ctIgnitionSpray), () => {
                const lift = glowMotion.y;
                const horizontal = sqrt(max(float(0.0), float(1.0).sub(lift.mul(lift))));
                const axis = vec3(cos(roll).mul(horizontal), lift, sin(roll).negate().mul(horizontal));
                const rawAlong = axis.sub(toCamera.mul(dot(axis, toCamera)));
                const along = select(length(rawAlong).greaterThan(fc.minAxisLength), normalize(rawAlong), cameraUp());
                const across = normalize(cross(along, toCamera));
                offset.assign(across.mul(corner.x.mul(glowShape.x)).add(along.mul(corner.y.mul(glowShape.y))));
              }).ElseIf(glowShape.z.equal(code.incendiaryFill), () => {
                offset.assign(vec3(card.x, 0.0, card.y.negate()).mul(glowShape.x));
              }).Else(() => {
                offset.assign(cameraRight().mul(card.x).add(cameraUp().mul(card.y)).mul(glowShape.x));
              });
            } else {
              offset.assign(cameraRight().mul(card.x).add(cameraUp().mul(card.y)).mul(glowShape.x));
            }
          } else {
            const steep = smoothstep(0.55, 0.95, abs(toCamera.y));
            const up = normalize(mix(vec3(0.0, 1.0, 0.0), cameraUp(), steep));
            centre.addAssign(toCamera.mul(glowShape.y.mul(0.6).mul(steep)));
            offset.assign(cameraRight().mul(corner.x.mul(glowShape.x)).add(up.mul(corner.y.mul(0.5).add(0.5).mul(glowShape.y))));
          }
        });
      }).ElseIf(glowShape.z.lessThan(thr.spriteMax), () => {
        centre.addAssign(normalize(cameraPosition.sub(centre)).mul(min(glowShape.x, float(SPRITE_PULL))));
        offset.assign(cameraRight().mul(corner.x).add(cameraUp().mul(corner.y)).mul(glowShape.x));
      }).ElseIf(glowShape.z.equal(code.heLens), () => {
        corner.assign(vec2(corner.x, corner.y.mul(heCfg.lensAspectY)));
        offset.assign(cameraRight().mul(corner.x.mul(glowShape.x)).add(cameraUp().mul(corner.y.mul(glowShape.y))));
      }).ElseIf(glowShape.z.greaterThan(thr.heFlareMin), () => {
        const angle = glowMotion.x;
        const ca = cos(angle);
        const sa = sin(angle);
        const rotated = mat2(ca, sa, sa.negate(), ca).mul(corner);
        offset.assign(cameraRight().mul(rotated.x).add(cameraUp().mul(rotated.y)).mul(glowShape.x));
      }).Else(() => {
        offset.assign(vec3(corner.x, 0.0, corner.y.negate()).mul(glowShape.x));
      });

      if (heFlare) {
        if (!effectsBloom && vHeHeatUv && vHeFlameUv && vHeSmokeUv && vHeSmokeCrop) {
          const heHeatRect = attribute('heHeatRect', 'vec4');
          const heFlameRect = attribute('heFlameRect', 'vec4');
          const heSmokeRect = attribute('heSmokeRect', 'vec4');
          const heSmokeCrop = attribute('heSmokeCrop', 'vec4');
          If(glowShape.z.equal(code.heLens).and(glowMotion.x.equal(1.0).or(glowMotion.y.greaterThanEqual(HE_LENS_DIRECT_SECONDS))), () => {
            culled.assign(true);
          });
          const sheetUv = vec2(corner.x, corner.y.negate()).mul(0.5).add(0.5);
          vHeHeatUv.assign(mix(heHeatRect.xy, heHeatRect.zw, sheetUv));
          vHeFlameUv.assign(mix(heFlameRect.xy, heFlameRect.zw, sheetUv));
          vHeSmokeUv.assign(mix(heSmokeRect.xy, heSmokeRect.zw, sheetUv));
          vHeSmokeCrop.assign(heSmokeCrop);
        }
        If(culled.not().and(glowShape.z.equal(code.heLens)).and(lighting.hasSceneDepth.greaterThan(0.5)), () => {
          const clip = cameraProjectionMatrix.mul(cameraViewMatrix.mul(vec4(centre, 1.0)));
          If(clip.w.lessThanEqual(lighting.depthRange.x), () => {
            culled.assign(true);
          }).Else(() => {
            const uv = clipToTopDownUv(clip);
            const projX = cameraProjectionMatrix.mul(vec4(1.0, 0.0, 0.0, 0.0)).x;
            const projY = cameraProjectionMatrix.mul(vec4(0.0, 1.0, 0.0, 0.0)).y;
            const proxy = vec2(projX, projY).mul(heCfg.lensProxyRadius).div(clip.w);
            const vis = lensVisibility(uv, clip.w).mul(2.0)
              .add(lensVisibility(uv.add(vec2(proxy.x, 0.0)), clip.w))
              .add(lensVisibility(uv.sub(vec2(proxy.x, 0.0)), clip.w))
              .add(lensVisibility(uv.add(vec2(0.0, proxy.y)), clip.w))
              .add(lensVisibility(uv.sub(vec2(0.0, proxy.y)), clip.w));
            If(vis.lessThanEqual(0.0), () => {
              culled.assign(true);
            }).Else(() => {
              outShape.assign(vec4(outShape.x, outShape.y, outShape.z, outShape.w.mul(vis.div(heCfg.lensVisibilityDivisor))));
            });
          });
        });
      }

      if (fireAtlas) {
        If(culled.not().and(glowShape.z.greaterThanEqual(code.center)).and(glowShape.z.lessThan(thr.fireMax)), () => {
          const distanceToEye = max(length(cameraPosition.sub(centre)), float(fc.eyeDistanceEpsilon));
          const bounds = vec2(...fc.angularFadeDefault).toVar();
          if (incendiaryFire) {
            If(glowShape.z.equal(code.ctIgnitionBurst), () => {
              bounds.assign(vec2(...fc.angularFadeIgnitionBurst));
            });
            If(glowShape.z.equal(code.incendiaryGas), () => {
              bounds.assign(mix(bounds, vec2(...fc.angularFadeGasEnd), clamp(glowMotion.y.sub(0.5), 0.0, 1.0)));
            });
          }
          const ratio = glowShape.x.div(distanceToEye);
          const denom = select(abs(bounds.y.sub(bounds.x)).greaterThan(1e-6), bounds.y.sub(bounds.x), float(1.0));
          const fade = select(
            ratio.lessThanEqual(bounds.x),
            float(1.0),
            select(
              incendiaryFire ? ratio.greaterThan(bounds.y) : ratio.greaterThanEqual(bounds.y),
              float(0.0),
              bounds.y.sub(ratio).div(denom),
            ),
          );
          outColor.mulAssign(fade);
          outShape.assign(vec4(outShape.x, outShape.y, outShape.z, outShape.w.mul(fade)));
          If(outShape.w.lessThan(fc.minAlpha), () => {
            culled.assign(true);
          });
        });
      }

      if (incendiaryFire) {
        If(glowShape.z.equal(code.incendiaryGas), () => {
          outMotion.assign(vec3(outMotion.x, gasAlphaReference(glowMotion.y), outMotion.z));
        });
      }

      if (effectsBloom && incendiaryFire) {
        If(culled.not().and(glowShape.z.lessThan(code.incendiaryFlame)), () => {
          const angularRadius = glowShape.x.div(max(length(cameraPosition.sub(centre)), float(fc.eyeDistanceEpsilon)));
          const newW = outShape.w.mul(smoothstep(fc.bloomAngularFade[0], fc.bloomAngularFade[1], angularRadius));
          outShape.assign(vec4(outShape.x, outShape.y, outShape.z, newW));
          If(newW.lessThanEqual(0.0), () => {
            culled.assign(true);
          });
        });
      }

      If(culled.not(), () => {
        const worldPos = centre.add(offset);
        if (vBloomPosition) vBloomPosition.assign(worldPos);
        const view = cameraViewMatrix.mul(vec4(worldPos, 1.0));
        const clip = cameraProjectionMatrix.mul(view);
        outClip.assign(clip);
        if (vSpriteClip && vSpriteDepth) {
          vSpriteClip.assign(clip);
          vSpriteDepth.assign(view.z.negate());
        }
      });
    });

    vCorner.assign(corner);
    vShape.assign(outShape);
    vMotion.assign(outMotion);
    vColor.assign(outColor);
    return outClip;
  })();

  const spriteDepthFade = (width: number): Node<'float'> => {
    if (!hasSpriteDepth || !vSpriteClip || !vSpriteDepth) return float(1.0);
    const uv = clipToTopDownUv(vSpriteClip);
    const raw = lighting.sceneDepth.sample(uv).r;
    const surfaceZ = perspectiveDepthToViewZ(raw, lighting.depthRange.x, lighting.depthRange.y).negate();
    const gap = surfaceZ.sub(vSpriteDepth);
    return select(lighting.hasSceneDepth.greaterThan(0.5), smoothstep(0.0, width, gap), float(1.0));
  };

  material.outputNode = Fn(() => {
    const code = UTILITY_GLOW_CODE;
    const thr = GLOW_KIND_THRESHOLD;
    const heCfg = UTILITY_SHADER_CONFIG.he;
    const fc = UTILITY_SHADER_CONFIG.fire;
    const lumaVec = vec3(...UTILITY_SHADER_CONFIG.rec709Luma);
    if (flashSprite && options.flashMap) {
      const uv = vec2(vCorner.x.mul(0.5).add(0.5), vCorner.y.mul(-0.5).add(0.5));
      const luma = dot(options.flashMap.sample(uv).rgb, lumaVec);
      const encoded = select(lighting.mapOutputLinear.greaterThan(0.5), vColor, tslLinearToSrgb(vColor));
      return vec4(encoded.mul(luma.mul(vShape.w)), 0.0);
    }

    const kind = vShape.z;
    const sampleHeFlare = (): Node<'vec4'> => {
      const uv = vec2(vCorner.x, vCorner.y.negate()).mul(0.5).add(0.5);
      const flare = options.heFlareTex!.sample(uv);
      return vec4(flare.rgb.mul(vColor), flare.a.mul(spriteDepthFade(heCfg.flareDepthFadeWidth)));
    };
    const sampleHeLens = (): Node<'vec4'> => {
      const uv = vec2(vCorner.x, vCorner.y.negate()).mul(0.5).add(0.5);
      const lens = options.heLensTex!.sample(uv);
      return vec4(lens.rgb.mul(vColor), lens.a);
    };

    if (effectsBloom) {
      If(lighting.hasSceneDepth.lessThan(0.5), () => {
        Discard();
      });
      const colour = vec3(0.0).toVar();
      const strength = float(0.0).toVar();
      if (heFlare) {
        const isLens = kind.greaterThan(thr.heLensMin);
        const flare = select(isLens, sampleHeLens(), sampleHeFlare());
        const lensGain = select(
          vMotion.y.lessThan(HE_LENS_DIRECT_SECONDS),
          select(vMotion.x.equal(1.0), float(heCfg.lensBloomDirectExposed), float(heCfg.lensBloomDirectCovered)),
          float(heCfg.lensBloomAfter),
        );
        colour.assign(flare.rgb.mul(select(isLens, lensGain, float(heCfg.flareBloomGain))));
        strength.assign(flare.a);
      } else if (fireAtlas && vFireUv) {
        buildGroundFireShade(
          {
            incendiary: incendiaryFire,
            bloom: true,
            fireAtlas: options.fireTex!,
            outlineAtlas: options.outlineTex!,
            centerAtlas: options.centerTex!,
            ignitionAtlas: options.ignitionTex,
            gasAtlas: options.gasTex,
            molotovRadiance: options.molotovRadiance,
            fireUv: vFireUv,
            kind,
            particleTint: vColor,
            motionY: vMotion.y,
            spriteDepthFade,
          },
          colour,
          strength,
        );
      }
      const rawAlpha = strength.mul(vShape.w);
      const alpha = (incendiaryFire ? clamp(rawAlpha, 0.0, 1.0) : rawAlpha).toVar();
      If(alpha.lessThanEqual(0.0), () => {
        Discard();
      });
      if (options.bloomSmoke && vBloomPosition) {
        alpha.mulAssign(tslFireBloomTransmission(vBloomPosition, options.bloomSmoke));
      }
      const cover = heFlare
        ? vMotion.z
        : incendiaryFire
          ? select(kind.lessThan(thr.outlineMax), float(0.5), vMotion.z)
          : float(0.0);
      return vec4(colour.mul(alpha), clamp(alpha.mul(cover), 0.0, 1.0));
    }

    if (heFlare) {
      const result = vec4(0.0).toVar();
      If(kind.greaterThan(thr.heFireballMin), () => {
        const exposed = vShape.y;
        const cardEdge = float(1.0).sub(
          smoothstep(float(heCfg.fireballEdgeBase).add(exposed.mul(heCfg.fireballEdgeExposedBoost)), float(1.0), length(vCorner)),
        );
        If(cardEdge.lessThanEqual(0.0), () => { Discard(); });
        const envelope = vShape.w.mul(spriteDepthFade(heCfg.fireballDepthFeatherBase).add(float(0.0))).toVar();
        // Exposed fireball uses a tighter depth feather (18 - 8 * exposed).
        const uvDepth = clipToTopDownUv(vSpriteClip!);
        const rawDepth = lighting.sceneDepth.sample(uvDepth).r;
        const surfaceZ = perspectiveDepthToViewZ(rawDepth, lighting.depthRange.x, lighting.depthRange.y).negate();
        const featherWidth = float(heCfg.fireballDepthFeatherBase).sub(exposed.mul(heCfg.fireballDepthFeatherExposedDrop));
        const depthFade = select(
          lighting.hasSceneDepth.greaterThan(0.5),
          smoothstep(float(0.0), featherWidth, surfaceZ.sub(vSpriteDepth!)),
          float(1.0),
        );
        envelope.assign(vShape.w.mul(depthFade).mul(cardEdge));
        If(envelope.lessThanEqual(0.0), () => { Discard(); });

        const heat = cardEdge.mul(options.heHeatTex!.sample(vHeHeatUv!).r);
        const flame = select(vMotion.z.greaterThan(0.5), cardEdge.mul(options.heFlameTex!.sample(vHeFlameUv!).r), float(0.0));
        const insideSmoke = vHeSmokeUv!.x.greaterThanEqual(vHeSmokeCrop!.x)
          .and(vHeSmokeUv!.y.greaterThanEqual(vHeSmokeCrop!.y))
          .and(vHeSmokeUv!.x.lessThanEqual(vHeSmokeCrop!.z))
          .and(vHeSmokeUv!.y.lessThanEqual(vHeSmokeCrop!.w));
        const smoke = select(insideSmoke, options.heSmokeTex!.sample(vHeSmokeUv!), vec4(0.0));
        If(smoke.a.add(heat).add(flame).lessThanEqual(0.0), () => { Discard(); });

        const ignition = float(1.0).sub(smoothstep(heCfg.fireballIgnitionRange[0], heCfg.fireballIgnitionRange[1], vMotion.y));
        const emissive = heHeatRamp(heat.mul(float(1.0).sub(exposed.mul(0.233))))
          .mul(mix(0.40, 2.2, ignition).mul(float(1.0).add(exposed.mul(0.7))))
          .add(
            heHeatRamp(flame.mul(float(1.0).sub(exposed.mul(0.402))))
              .mul(mix(0.16, 4.0, ignition).mul(float(1.0).add(exposed.mul(1.8)))),
          );
        const relief = clamp(float(0.85).add(smoke.r.sub(0.34).mul(5.0)), 0.28, 2.0);
        const smoky = smoke.rgb
          .mul(relief)
          .mul(float(1.0).add(exposed.mul(1.25)))
          .mul(mix(vec3(0.92, 0.22, 0.065), vec3(0.43, 0.26, 0.13), ignition));
        const cover = smoke.a;
        const linearRgb = smoky.mul(cover).add(emissive);
        const encoded = select(lighting.mapOutputLinear.greaterThan(0.5), linearRgb, tslLinearToSrgb(linearRgb));
        result.assign(vec4(encoded.mul(envelope), cover.mul(envelope)));
      }).Else(() => {
        const isLens = kind.greaterThan(thr.heLensMin);
        const flare = select(isLens, sampleHeLens(), sampleHeFlare());
        const linearRgb = flare.rgb.mul(select(isLens, float(1.0), float(heCfg.flareDirectGain)));
        const encoded = select(lighting.mapOutputLinear.greaterThan(0.5), linearRgb, tslLinearToSrgb(linearRgb));
        const alpha = flare.a.mul(vShape.w);
        result.assign(vec4(encoded.mul(alpha), alpha.mul(vMotion.z)));
      });
      return result;
    }

    const colour = vec3(0.0).toVar();
    const strength = float(0.0).toVar();

    If(kind.lessThan(thr.proceduralOutlineMax), () => {
      const t = vCorner.y.mul(0.5).add(0.5);
      const uv = vec2(vCorner.x.mul(0.28).add(vMotion.x), t.mul(0.65).sub(vMotion.y));
      const noise = lighting.noiseMap.sample(uv).g;
      const detail = lighting.noiseMap.sample(uv.mul(3.7).add(vec2(0.17, t.mul(0.3)))).r;
      const x = abs(vCorner.x.add(noise.sub(0.5).mul(t)));
      const violet = smoothstep(0.25, 0.7, vColor.b.sub(vColor.g));
      const width = float(0.23).add(noise.mul(0.39)).mul(float(1.0).add(violet.mul(0.22))).mul(float(1.0).sub(t.mul(0.8)));
      const body = float(1.0).sub(smoothstep(float(0.0), width, x));
      const flicker = smoothstep(float(0.23).sub(violet.mul(0.1)), float(0.65), noise.mul(0.35).add(detail.mul(0.65)));
      const str = body.mul(flicker).mul(smoothstep(0.0, 0.2, t)).mul(float(1.0).sub(smoothstep(0.45, 0.95, t)));
      strength.assign(fireAtlas ? str.mul(spriteDepthFade(fc.outlineDepthFadeWidth)) : str);
      colour.assign(mix(vColor, vec3(0.98, 0.72, 0.4), mix(0.5, 0.08, violet).mul(body).mul(flicker)));
    }).ElseIf(kind.lessThan(thr.fireMax), () => {
      if (fireAtlas && vFireUv) {
        buildGroundFireShade(
          {
            incendiary: incendiaryFire,
            bloom: false,
            fireAtlas: options.fireTex!,
            outlineAtlas: options.outlineTex!,
            centerAtlas: options.centerTex!,
            ignitionAtlas: options.ignitionTex,
            gasAtlas: options.gasTex,
            molotovRadiance: options.molotovRadiance,
            fireUv: vFireUv,
            kind,
            particleTint: vColor,
            motionY: vMotion.y,
            spriteDepthFade,
          },
          colour,
          strength,
        );
      } else {
        const height = vCorner.y.mul(0.5).add(0.5);
        const time = vMotion.y;
        const uv = vec2(vCorner.x.mul(0.25).add(vMotion.x.mul(7.0)), height.mul(0.5).sub(time.mul(1.3)));
        const coarse = lighting.noiseMap.sample(uv).r;
        const fine = lighting.noiseMap.sample(uv.mul(2.4).add(vec2(0.31, time.mul(-0.7)))).g;
        const x = vCorner.x.add(coarse.sub(0.5).mul(1.2).mul(height));
        const width = sqrt(max(float(1.0).sub(height), float(0.0))).mul(0.95).mul(smoothstep(-0.1, 0.12, height));
        const body = float(1.0).sub(abs(x).div(max(width, float(1e-3))));
        const heat = clamp(body.mul(1.3).sub(height.mul(0.6)).add(fine.sub(0.5).mul(float(0.4).add(height.mul(0.9)))), 0.0, 1.3);
        const baseCol = flameRamp(heat);
        const coolHeat = smoothstep(0.045, 0.14, heat).mul(float(1.0).sub(smoothstep(0.26, 0.54, heat)));
        const coolHeight = float(1.0).sub(smoothstep(0.16, 0.45, height));
        const coolSide = smoothstep(0.28, 0.62, abs(x));
        const mottling = smoothstep(0.22, 0.50, fine.mul(0.65).add(coarse.mul(0.35)));
        const rawViolet = mix(vec3(0.035, 0.009, 0.32), vec3(0.35, 0.022, 0.25), smoothstep(0.085, 0.30, heat));
        const violet = rawViolet.mul(dot(lumaVec, baseCol).div(max(dot(lumaVec, rawViolet), float(1e-6))));
        colour.assign(mix(baseCol, violet, coolHeat.mul(coolHeight).mul(coolSide).mul(mottling).mul(0.65)));
        strength.assign(smoothstep(0.02, 0.3, heat).mul(smoothstep(0.0, 0.12, height)));
      }
    }).ElseIf(kind.lessThan(thr.spriteMax), () => {
      const r2 = dot(vCorner, vCorner);
      const core = exp(r2.mul(-10.0));
      strength.assign(core.add(exp(r2.mul(-3.2)).mul(0.55)).mul(float(1.0).sub(smoothstep(0.8, 1.0, r2))));
      colour.assign(mix(vColor, vec3(1.0), core.mul(0.45)));
    }).Else(() => {
      if (fireAtlas && !incendiaryFire) {
        If(kind.equal(code.groundContact), () => {
          const tile = vCorner.mul(0.5).add(0.5);
          strength.assign(mix(mix(vMotion.x, vMotion.y, tile.x), mix(vMotion.z, vShape.y, tile.x), tile.y));
          colour.assign(vColor);
        }).Else(() => {
          const r = length(vCorner);
          const n = lighting.noiseMap.sample(vCorner.mul(0.3).add(vMotion.x.mul(5.0)).add(vec2(vMotion.y.mul(0.05)))).r;
          strength.assign(pow(max(float(1.0).sub(r), float(0.0)), float(2.0)).mul(float(0.7).add(n.mul(0.6))));
          colour.assign(vColor);
        });
      } else {
        const r = length(vCorner);
        const n = lighting.noiseMap.sample(vCorner.mul(0.3).add(vMotion.x.mul(5.0)).add(vec2(vMotion.y.mul(0.05)))).r;
        strength.assign(pow(max(float(1.0).sub(r), float(0.0)), float(2.0)).mul(float(0.7).add(n.mul(0.6))));
        colour.assign(vColor);
      }
    });

    const encoded = select(lighting.mapOutputLinear.greaterThan(0.5), colour, tslLinearToSrgb(colour));
    if (incendiaryFire) {
      const alpha = clamp(strength.mul(vShape.w), 0.0, 1.0);
      return vec4(encoded.mul(alpha), alpha.mul(vMotion.z));
    }
    const cover = fireAtlas
      ? select(kind.equal(code.outline), float(fc.molotovOutlineCover), select(kind.equal(code.groundContact), float(0.0), vMotion.z))
      : vMotion.z;
    const weighted = strength.mul(vShape.w);
    return vec4(encoded.mul(weighted), clamp(weighted.mul(cover), 0.0, 1.0));
  })();

  return material;
}
