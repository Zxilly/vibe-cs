import { BackSide, type Matrix4, type Vector3, type Vector4 } from 'three';
import {
  Continue,
  Discard,
  Fn,
  If,
  Loop,
  clamp,
  dot,
  float,
  int,
  length,
  max,
  min,
  mix,
  sRGBTransferEOTF,
  sRGBTransferOETF,
  screenUV,
  select,
  type texture3D,
  vec2,
  vec3,
  vec4,
} from 'three/tsl';
import {
  NodeMaterial,
  type Node,
  type TextureNode,
  type UniformArrayNode,
  type UniformNode,
} from 'three/webgpu';

export const INFERNO_MAX_SITES = 64;

const GROUND_FIRE_SHADER_CONFIG = {
  luma: [0.2125, 0.7154, 0.0721] as const,
  rgbAlphaLuma: [0.299, 0.587, 0.114] as const,
  rgbScale: 255.0,
  kindCode: {
    ctIgnitionBurst: 0.375,
    ctIgnitionSpray: 0.4375,
    gas: 0.25,
    molotovWarm: -0.25,
    incendiaryFlame: -0.5,
    centerThreshold: -0.5,
    outlineThreshold: -1.5,
  },
  depthFadeWidth: {
    ignitionBurst: 22.0,
    ignitionSpray: 15.0,
    gas: 20.0,
    molotovWarm: 30.0,
    outline: 3.0,
    incendiaryFlame: 30.0,
    base: 10.0,
  },
  ignitionBurst: {
    bloomTintRgb: [248.0, 135.0, 109.0] as const,
    bloomGain: 16.0,
    directGain: 2.0,
  },
  ignitionSprayGain: 8.0,
  gas: {
    desaturation: 0.15,
    incendiaryBloomGain: 4.0,
    incendiaryDirectGain: 3.0,
  },
  outline: {
    molotovBloomGain: 4.0,
    molotovDirectGain: 6.0,
    molotovDirectAlphaScale: 2.0,
  },
  incendiaryFlame: {
    bloomDesaturation: 0.2,
    directDesaturation: 0.3,
    bloomGain: 2.0,
    directGain: 3.0,
  },
  base: {
    incendiaryEmission: 3.0,
    molotovCenterBloomEmission: 4.25,
    molotovCenterDirectEmission: 3.4,
    molotovFireEmission: 0.6,
    incendiaryCenterBloomDesat: 0.15,
    defaultDesat: 0.1,
  },
} as const;

const INFERNO_FIELD_SHADER_CONFIG = {
  maxSiteDistance: 100.0,
  distanceFadeStart: 50.0,
  siteBirthFade: [6.5, 5.5] as const,
  ageFadeInEnd: 0.5,
  noiseRiseEndAge: 7.0,
  noiseRiseScale: 100.0,
  noiseUvScale: 0.007,
  noiseAlphaBase: 0.85,
  noiseAlphaGain: 0.1,
  ageFadeOut: [20.0, 6.0] as const,
  discardAlphaThreshold: 0.0001,
} as const;

const LUMA = vec3(...GROUND_FIRE_SHADER_CONFIG.luma);
const RGB_ALPHA_LUMA = vec3(...GROUND_FIRE_SHADER_CONFIG.rgbAlphaLuma);
const toLinear = (color: Node<'vec3'>): Node<'vec3'> => sRGBTransferEOTF(color) as Node<'vec3'>;
const toSrgb = (color: Node<'vec3'>): Node<'vec3'> => sRGBTransferOETF(color) as Node<'vec3'>;

function fireGradient(x: Node<'float'>, incendiaryFlame: boolean): Node<'vec3'> {
  const s0 = incendiaryFlame ? 0.330749 : 0.064599;
  const s1 = incendiaryFlame ? 0.509044 : 0.170543;
  const s2 = incendiaryFlame ? 0.669251 : 0.258398;
  const white = incendiaryFlame ? 0.97416 : 1.0;

  let color = mix(vec3(0.0), vec3(128.0, 10.0, 10.0), clamp(x.div(s0), 0.0, 1.0));
  color = mix(color, vec3(167.0, 55.0, 46.0), clamp(x.sub(s0).div(s1 - s0), 0.0, 1.0));
  color = mix(color, vec3(210.0, 92.0, 29.0), clamp(x.sub(s1).div(s2 - s1), 0.0, 1.0));
  color = mix(color, vec3(210.0, 146.0, 97.0), clamp(x.sub(s2).div(0.839793 - s2), 0.0, 1.0));
  color = mix(color, vec3(255.0, 235.0, 201.0), clamp(x.sub(0.839793).div(0.945736 - 0.839793), 0.0, 1.0));
  color = mix(color, vec3(255.0, 241.0, 218.0), clamp(x.sub(0.945736).div(0.953488 - 0.945736), 0.0, 1.0));
  color = mix(color, vec3(255.0), clamp(x.sub(0.953488).div(white - 0.953488), 0.0, 1.0));
  if (incendiaryFlame) {
    color = mix(color, vec3(9.0, 0.0, 0.0), clamp(x.sub(0.97416).div(1.0 - 0.97416), 0.0, 1.0));
  }
  return toLinear(color.div(255.0));
}

function outlineGradient(x: Node<'float'>, incendiary: boolean): Node<'vec3'> {
  if (incendiary) {
    let color = mix(vec3(0.0), vec3(0.0, 255.0, 255.0), clamp(x.div(0.400517), 0.0, 1.0));
    color = mix(color, vec3(222.0, 199.0, 109.0), clamp(x.sub(0.400517).div(0.751938 - 0.400517), 0.0, 1.0));
    color = mix(color, vec3(255.0, 255.0, 189.0), clamp(x.sub(0.751938).div(1.0 - 0.751938), 0.0, 1.0));
    return toLinear(color.div(255.0));
  }
  let color = mix(vec3(0.0), vec3(21.0, 21.0, 199.0), clamp(x.sub(0.038760).div(0.395349 - 0.038760), 0.0, 1.0));
  color = mix(color, vec3(108.0, 10.0, 128.0), clamp(x.sub(0.395349).div(0.496124 - 0.395349), 0.0, 1.0));
  color = mix(color, vec3(167.0, 55.0, 46.0), clamp(x.sub(0.496124).div(0.635659 - 0.496124), 0.0, 1.0));
  color = mix(color, vec3(210.0, 92.0, 29.0), clamp(x.sub(0.635659).div(0.702842 - 0.635659), 0.0, 1.0));
  color = mix(color, vec3(210.0, 146.0, 97.0), clamp(x.sub(0.702842).div(0.803618 - 0.702842), 0.0, 1.0));
  color = mix(color, vec3(255.0, 235.0, 201.0), clamp(x.sub(0.803618).div(0.927649 - 0.803618), 0.0, 1.0));
  color = mix(color, vec3(255.0, 241.0, 218.0), clamp(x.sub(0.927649).div(0.950904 - 0.927649), 0.0, 1.0));
  color = mix(color, vec3(255.0), clamp(x.sub(0.950904).div(1.0 - 0.950904), 0.0, 1.0));
  return toLinear(color.div(255.0));
}

export interface GroundFireShadeInputs {
  readonly incendiary: boolean;
  readonly bloom: boolean;
  readonly fireAtlas: TextureNode;
  readonly outlineAtlas: TextureNode;
  readonly centerAtlas: TextureNode;
  readonly ignitionAtlas?: TextureNode | undefined;
  readonly gasAtlas?: TextureNode | undefined;
  readonly molotovRadiance?: UniformNode<'vec4', Vector4> | undefined;
  readonly fireUv: Node<'vec2'>;
  readonly kind: Node<'float'>;
  readonly particleTint: Node<'vec3'>;
  readonly motionY: Node<'float'>;
  readonly spriteDepthFade: (width: number) => Node<'float'>;
}

/**
 * Ground-fire sprite shading matching Source 2 Viewer `particle_spritecard.frag.slang`
 * for Molotov and Incendiary direct and effects-bloom passes.
 */
export function buildGroundFireShade(
  inputs: GroundFireShadeInputs,
  outColour: Node<'vec3'>,
  outStrength: Node<'float'>,
): void {
  const cfg = GROUND_FIRE_SHADER_CONFIG;
  const { incendiary, bloom, fireAtlas, outlineAtlas, centerAtlas, fireUv, kind, particleTint, motionY, spriteDepthFade } = inputs;
  const handled = float(0.0).equal(1.0).toVar();

  if (incendiary && inputs.ignitionAtlas) {
    const ignitionAtlas = inputs.ignitionAtlas;
    If(kind.equal(cfg.kindCode.ctIgnitionBurst), () => {
      const texel = ignitionAtlas.sample(fireUv);
      const alpha = bloom
        ? dot(texel.rgb, RGB_ALPHA_LUMA)
        : texel.a;
      if (bloom) {
        const tint = toLinear(vec3(...cfg.ignitionBurst.bloomTintRgb).div(cfg.rgbScale));
        outColour.assign(texel.rgb.mul(tint).mul(particleTint).mul(cfg.ignitionBurst.bloomGain));
      } else {
        outColour.assign(texel.rgb.mul(particleTint).mul(cfg.ignitionBurst.directGain));
      }
      If(alpha.lessThanEqual(0.0), () => { Discard(); });
      const str = alpha.mul(spriteDepthFade(cfg.depthFadeWidth.ignitionBurst));
      If(str.lessThanEqual(0.0), () => { Discard(); });
      outStrength.assign(str);
      handled.assign(true);
    }).ElseIf(kind.equal(cfg.kindCode.ctIgnitionSpray), () => {
      const spray = fireAtlas.sample(fireUv);
      outColour.assign(spray.rgb.mul(particleTint).mul(cfg.ignitionSprayGain));
      outStrength.assign(spray.a.mul(spriteDepthFade(cfg.depthFadeWidth.ignitionSpray)));
      handled.assign(true);
    });
  }

  if (!incendiary && inputs.gasAtlas && inputs.molotovRadiance) {
    const gasAtlas = inputs.gasAtlas;
    const rad = inputs.molotovRadiance;
    If(kind.equal(cfg.kindCode.gas), () => {
      const gas = gasAtlas.sample(fireUv);
      const hot = gas.rgb.mul(particleTint);
      if (bloom) {
        outColour.assign(hot.mul(rad.w));
      } else {
        outColour.assign(mix(hot, vec3(dot(hot, LUMA)), cfg.gas.desaturation).mul(rad.z));
      }
      outStrength.assign(gas.a.mul(spriteDepthFade(cfg.depthFadeWidth.gas)));
      handled.assign(true);
    }).ElseIf(kind.equal(cfg.kindCode.molotovWarm), () => {
      const texel = fireAtlas.sample(fireUv);
      const gain = bloom ? rad.y : rad.x;
      outColour.assign(texel.rgb.mul(particleTint).mul(gain));
      outStrength.assign(texel.a.mul(spriteDepthFade(cfg.depthFadeWidth.molotovWarm)));
      handled.assign(true);
    });
  }

  If(handled.not(), () => {
    If(kind.lessThan(cfg.kindCode.outlineThreshold), () => {
      const texel = outlineAtlas.sample(fireUv);
      const texAlpha = incendiary
        ? clamp(dot(texel.rgb, RGB_ALPHA_LUMA), 0.0, 1.0)
        : texel.a;
      const ramp = dot(toSrgb(max(texel.rgb.mul(texAlpha), vec3(0.0))), LUMA);
      if (incendiary) {
        outColour.assign(outlineGradient(ramp, true).mul(particleTint));
        outStrength.assign(texAlpha.mul(spriteDepthFade(cfg.depthFadeWidth.outline)));
      } else {
        const mapped = texel.rgb.mul(outlineGradient(ramp, false)).mul(particleTint);
        if (bloom) {
          outColour.assign(mapped.mul(cfg.outline.molotovBloomGain));
          outStrength.assign(texAlpha.mul(spriteDepthFade(cfg.depthFadeWidth.outline)));
        } else {
          outColour.assign(mapped.mul(cfg.outline.molotovDirectGain));
          outStrength.assign(min(float(1.0), texAlpha.mul(texAlpha).mul(cfg.outline.molotovDirectAlphaScale)).mul(spriteDepthFade(cfg.depthFadeWidth.outline)));
        }
      }
    }).Else(() => {
      const subHandled = float(0.0).equal(1.0).toVar();
      if (incendiary) {
        If(kind.equal(cfg.kindCode.gas), () => {
          const gas = fireAtlas.sample(fireUv);
          const hot = gas.rgb.mul(particleTint);
          outColour.assign(mix(hot, vec3(dot(hot, LUMA)), cfg.gas.desaturation).mul(bloom ? cfg.gas.incendiaryBloomGain : cfg.gas.incendiaryDirectGain));
          outStrength.assign(select(gas.a.greaterThan(motionY), gas.a, float(0.0)).mul(spriteDepthFade(cfg.depthFadeWidth.gas)));
          subHandled.assign(true);
        }).ElseIf(kind.equal(cfg.kindCode.incendiaryFlame), () => {
          const texel = centerAtlas.sample(fireUv).rgb;
          const alpha = clamp(dot(texel, RGB_ALPHA_LUMA), 0.0, 1.0);
          const ramp = dot(toSrgb(max(texel.mul(alpha), vec3(0.0))), LUMA);
          const hot = texel.mul(particleTint).mul(mix(vec3(1.0), fireGradient(ramp, true), 0.5));
          outColour.assign(
            mix(hot, vec3(dot(hot, LUMA)), bloom ? cfg.incendiaryFlame.bloomDesaturation : cfg.incendiaryFlame.directDesaturation)
              .mul(bloom ? cfg.incendiaryFlame.bloomGain : cfg.incendiaryFlame.directGain),
          );
          outStrength.assign(alpha.mul(spriteDepthFade(cfg.depthFadeWidth.incendiaryFlame)));
          subHandled.assign(true);
        });
      }
      If(subHandled.not(), () => {
        const isCenter = kind.lessThan(cfg.kindCode.centerThreshold);
        const centerSample = centerAtlas.sample(fireUv);
        const fireSample = fireAtlas.sample(fireUv);
        const texel = select<'vec4'>(isCenter, centerSample, fireSample);
        const lum = dot(toSrgb(max(texel.rgb.mul(texel.a), vec3(0.0))), LUMA);
        const tint = fireGradient(lum, false).toVar();
        if (incendiary) {
          If(isCenter, () => {
            let ramp = mix(vec3(0.0), vec3(32.0, 203.0, 183.0), clamp(lum.div(0.400517), 0.0, 1.0));
            ramp = mix(ramp, vec3(222.0, 199.0, 109.0), clamp(lum.sub(0.400517).div(0.751938 - 0.400517), 0.0, 1.0));
            ramp = mix(ramp, vec3(255.0, 255.0, 189.0), clamp(lum.sub(0.751938).div(1.0 - 0.751938), 0.0, 1.0));
            tint.assign(toLinear(ramp.div(cfg.rgbScale)));
          });
        }
        const fire = particleTint.mul(texel.rgb).mul(mix(vec3(1.0), tint, 0.5));
        const emission = incendiary
          ? float(cfg.base.incendiaryEmission)
          : select(isCenter, float(bloom ? cfg.base.molotovCenterBloomEmission : cfg.base.molotovCenterDirectEmission), float(cfg.base.molotovFireEmission));
        const desaturation = incendiary && bloom
          ? select(isCenter, float(cfg.base.incendiaryCenterBloomDesat), float(cfg.base.defaultDesat))
          : float(cfg.base.defaultDesat);
        outColour.assign(mix(fire, vec3(dot(fire, LUMA)), desaturation).mul(emission));
        if (incendiary) {
          outStrength.assign(clamp(dot(texel.rgb, RGB_ALPHA_LUMA), 0.0, 1.0).mul(spriteDepthFade(cfg.depthFadeWidth.base)));
        } else {
          outStrength.assign(texel.a.mul(mix(1.0, texel.a, 0.5)).mul(spriteDepthFade(cfg.depthFadeWidth.base)));
        }
      });
    });
  });
}

export interface InfernoFieldUniforms {
  readonly sceneDepth: TextureNode;
  readonly noiseVolume: ReturnType<typeof texture3D>;
  readonly inverseViewProjection: UniformNode<'mat4', Matrix4>;
  readonly sites: UniformArrayNode<'vec4'>;
  readonly siteCount: UniformNode<'float', number>;
  readonly fireAge: UniformNode<'float', number>;
  readonly tint: UniformNode<'vec3', Vector3>;
  readonly strength: UniformNode<'float', number>;
}

const tslSmoothRange = Fn(([lo, hi, x]: [Node<'float'>, Node<'float'>, Node<'float'>]): Node<'float'> => {
  const t = clamp(x.sub(lo).div(hi.sub(lo)), 0.0, 1.0);
  return t.mul(t).mul(float(3.0).sub(t.mul(2.0)));
});

/**
 * Projected ground-fire field material (`inferno_pc_50_ps`). Reconstructs the
 * opaque world receiver from `sceneDepth` and blends 3D noise-modulated heat.
 */
export function createInfernoFieldMaterial(uniforms: InfernoFieldUniforms): NodeMaterial {
  const material = new NodeMaterial();
  material.side = BackSide;
  material.transparent = true;
  material.depthWrite = false;
  material.depthTest = false;
  material.toneMapped = false;

  material.outputNode = Fn(() => {
    const f = INFERNO_FIELD_SHADER_CONFIG;
    const uv = screenUV;
    const depth = uniforms.sceneDepth.sample(uv).r;
    If(depth.greaterThanEqual(1.0), () => {
      Discard();
    });
    const ndc = vec2(uv.x.mul(2.0).sub(1.0), float(1.0).sub(uv.y.mul(2.0)));
    const world = uniforms.inverseViewProjection.mul(vec4(ndc.x, ndc.y, depth, 1.0));
    const receiver = world.xyz.div(world.w);

    const fieldAlpha = float(0.0).toVar();
    Loop({ start: int(0), end: int(INFERNO_MAX_SITES), type: 'int', condition: '<' }, ({ i }) => {
      If(i.greaterThanEqual(uniforms.siteCount.toInt()), () => {
        Continue();
      });
      const site = uniforms.sites.element(i);
      const rawDelta = receiver.sub(site.xyz);
      const delta = vec3(rawDelta.x, rawDelta.y.mul(2.0), rawDelta.z);
      const siteAge = uniforms.fireAge.sub(site.w);
      const distanceToField = length(delta).sub(siteAge);
      If(distanceToField.greaterThanEqual(f.maxSiteDistance), () => {
        Continue();
      });
      const weight = tslSmoothRange(float(f.maxSiteDistance), float(f.distanceFadeStart), distanceToField)
        .mul(tslSmoothRange(float(0.0), float(1.0), siteAge))
        .mul(tslSmoothRange(float(f.siteBirthFade[0]), float(f.siteBirthFade[1]), site.w));
      fieldAlpha.assign(max(fieldAlpha, weight));
    });

    fieldAlpha.mulAssign(tslSmoothRange(float(0.0), float(f.ageFadeInEnd), uniforms.fireAge));
    If(fieldAlpha.greaterThan(0.0), () => {
      const noiseZ = receiver.y.add(tslSmoothRange(float(f.noiseRiseEndAge), float(0.0), uniforms.fireAge).mul(f.noiseRiseScale));
      const noisePosition = vec3(receiver.x, receiver.z.negate(), noiseZ);
      const noise = uniforms.noiseVolume.sample(noisePosition.mul(f.noiseUvScale)).level(float(0)).rg;
      fieldAlpha.assign(
        clamp(noise.y.add(fieldAlpha).mul(fieldAlpha), 0.0, 1.0)
          .mul(float(f.noiseAlphaBase).add(noise.x.mul(f.noiseAlphaGain))),
      );
    });
    fieldAlpha.mulAssign(tslSmoothRange(float(f.ageFadeOut[0]), float(f.ageFadeOut[1]), uniforms.fireAge));
    If(fieldAlpha.lessThan(f.discardAlphaThreshold), () => {
      Discard();
    });
    return vec4(uniforms.tint, fieldAlpha).mul(uniforms.strength);
  })();

  return material;
}
