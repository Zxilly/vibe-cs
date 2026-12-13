import { Color, MathUtils, Vector3, Vector4 } from 'three/webgpu';
import {
  Fn, clamp, float, min, mix, select, uniform, vec3, vec4,
} from 'three/tsl';
import { bloom } from 'three/addons/tsl/display/BloomNode.js';
import { gaussianBlur } from 'three/addons/tsl/display/GaussianBlurNode.js';
import type { MapLighting, RenderQuality, SandboxFrame } from '../../types/sandbox';

export interface VPostController {
  readonly outputNode: ReturnType<typeof vec4>;
  setLighting(light?: MapLighting): void;
  setQuality(quality: RenderQuality): void;
  pushFrame(frame: SandboxFrame | null): void;
}

/**
 * Pure TSL implementation of CS2 VPOST:
 * - Exact per-map CS2 Filmic tonemap curve (`shoulder`, `linear_strength`, `linear_angle`,
 *   `toe_strength`, `toe_num`, `toe_den`, `white`, `gain`)
 * - Map-calibrated tinted Bloom (`add_strength`, `screen_strength`, `blur_strength`, weighted `tints`)
 * - Spectator team outline halo (`outline_glows` via TSL `gaussianBlur` over the actor pass)
 * - Observer flashbang whiteout
 */
export function createCS2VPost(
  sceneColor: any,
  actorColor: any,
): VPostController {
  const uCurve = uniform(new Vector4(0.22, 0.3, 0.1, 0.2));
  const uRamp = uniform(new Vector4(0.01, 0.3, 11.2, 1.0));
  const uExposure = uniform(1.0);
  const uBloomTint = uniform(new Vector3(1, 1, 1));
  const uStrengths = uniform(new Vector4(0.16, 0, 0, 0)); // add, screen, blur, blurMix
  const uBloomEnabled = uniform(1);
  const uOutlineEnabled = uniform(1);
  const uFlash = uniform(0);

  const bloomNode = bloom(sceneColor, 1.0, 0.42, 1.05);
  const actorHalo = gaussianBlur(actorColor, undefined, 3);

  const filmic = Fn(([hdrIn]: [any]) => {
    const hdr = vec3(hdrIn);
    const x = min(hdr.mul(2.8), vec3(uRamp.z));
    const toe = uRamp.x.div(uRamp.y);
    const num = x.mul(x.mul(uCurve.x).mul(float(1).sub(toe)).add(uCurve.y.mul(uCurve.z.sub(toe))));
    const den = x.mul(x.mul(uCurve.x).add(uCurve.y)).add(uCurve.w.mul(uRamp.y));
    return clamp(num.mul(uRamp.w).div(den), vec3(0), vec3(1));
  });

  const outputNode = Fn(() => {
    const baseRgb = sceneColor.rgb.toVar();

    // Spectator team outline halo (`outline_glows`): soft rim strictly outside actor silhouettes
    const haloMask = clamp(actorHalo.a.sub(actorColor.a), 0, 1);
    const haloCol = actorHalo.rgb.mul(haloMask).mul(0.85);
    baseRgb.addAssign(select(uOutlineEnabled.greaterThan(0.5), haloCol, vec3(0)));

    // CS2 VPOST bloom + exposure + Filmic tonemap
    const bloomRgb = select(
      uBloomEnabled.greaterThan(0.5),
      bloomNode.rgb.mul(uBloomTint),
      vec3(0),
    );
    const blurMix = select(uBloomEnabled.greaterThan(0.5), uStrengths.w, float(0));
    const exposed = baseRgb.mul(float(1).sub(blurMix))
      .add(bloomRgb.mul(uStrengths.z))
      .mul(uExposure)
      .add(bloomRgb.mul(uStrengths.x));

    const mapped = filmic(exposed).toVar();
    // Screen blend mode for maps with screen_strength > 0
    const screenBloom = filmic(bloomRgb.mul(uExposure).mul(uStrengths.y));
    mapped.assign(select(
      uStrengths.y.greaterThan(0.001),
      mapped.add(screenBloom).sub(mapped.mul(screenBloom)),
      mapped,
    ));

    // Return linear HDR-mapped output; WebGPURenderer applies final sRGB conversion.
    const flashed = mix(clamp(mapped, vec3(0), vec3(1)), vec3(1, 1, 1), uFlash);
    return vec4(flashed, sceneColor.a);
  })();

  let currentLight: MapLighting | undefined;
  let currentQuality: RenderQuality = 'medium';

  function syncBloom() {
    const b = currentLight?.bloom;
    const active = currentQuality !== 'low' && Boolean(b);
    uBloomEnabled.value = active ? 1 : 0;
    uOutlineEnabled.value = currentQuality !== 'low' ? 1 : 0;
    if (!b) {
      uStrengths.value.set(0, 0, 0, 0);
      return;
    }
    bloomNode.threshold.value = Math.max(0.5, b.threshold || 1.05);
    // Weighted average of CS2's 5 bloom level tints
    const tint = new Color(0, 0, 0);
    let wSum = 0;
    for (let i = 0; i < Math.min(b.weights.length, b.tints.length); i++) {
      const w = b.weights[i] ?? 0;
      const [r, g, bl] = b.tints[i] ?? [1, 1, 1];
      tint.r += r * w;
      tint.g += g * w;
      tint.b += bl * w;
      wSum += w;
    }
    if (wSum > 0) uBloomTint.value.set(tint.r / wSum, tint.g / wSum, tint.b / wSum);
    else uBloomTint.value.set(1, 1, 1);

    const add = b.add_strength || 0;
    const scr = b.screen_strength || 0;
    const blur = b.blur_strength || 0;
    const qualityScale = currentQuality === 'medium' ? 0.85 : 1.0;
    uStrengths.value.set(add * qualityScale, scr * qualityScale, blur * qualityScale, Math.min(0.5, blur));
  }

  return {
    outputNode,
    setLighting(light) {
      currentLight = light;
      if (!light) {
        uCurve.value.set(0.22, 0.3, 0.1, 0.2);
        uRamp.value.set(0.01, 0.3, 11.2, 1.0);
        uExposure.value = 1.0;
        syncBloom();
        return;
      }
      const t = light.tonemap;
      uCurve.value.set(t.shoulder, t.linear_strength, t.linear_angle, t.toe_strength);
      uRamp.value.set(t.toe_num, t.toe_den, t.white, t.gain);
      const baseExp = (light.exposure || 1) * (light.exposureParams?.bias_scale || 1);
      uExposure.value = MathUtils.clamp(baseExp, 0.55, 1.65);
      syncBloom();
    },
    setQuality(quality) {
      currentQuality = quality;
      syncBloom();
    },
    pushFrame(frame) {
      const targetId = frame?.observer?.targetPlayerId;
      const obs = targetId ? frame?.players.find((p) => p.id === targetId) : undefined;
      uFlash.value = obs && obs.flashDuration > 0
        ? MathUtils.clamp(obs.flashDuration / 2.5, 0, 0.9)
        : 0;
    },
  };
}
