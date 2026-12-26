import { Data3DTexture, LinearFilter, MathUtils, type Node, Vector2, Vector4 } from 'three/webgpu';
import {
  Fn, If, clamp, dot, float, min, mix, sRGBTransferOETF, texture3D, uniform, vec3, vec4,
} from 'three/tsl';
import { bloom } from 'three/addons/tsl/display/BloomNode.js';
import { gaussianBlur } from 'three/addons/tsl/display/GaussianBlurNode.js';
import type { MapLighting, RenderQuality } from '../../types/sandbox';

export interface VPostController {
  readonly outputNode: ReturnType<typeof vec4>;
  setLighting(light?: MapLighting): void;
  setColorLut(lut?: Data3DTexture): void;
  setQuality(quality: RenderQuality): boolean;
  setActorsVisible(visible: boolean, armed?: boolean): boolean;
  setFlash(duration: number): void;
  dispose(): void;
}

// NativeColorLut is RGBA8 with X = red, Y = green, Z = blue. Both the
// lattice and its output are already in display space, so skip sRGB decoding.
export function createColorLut(size: number, data: ArrayBuffer): Data3DTexture {
  if (!Number.isInteger(size) || size < 2 || data.byteLength !== size ** 3 * 4 || data.byteLength > 16 * 1024 * 1024) {
    throw new RangeError('Invalid VPOST color correction volume');
  }
  const lut = new Data3DTexture(new Uint8Array(data), size, size, size);
  lut.minFilter = lut.magFilter = LinearFilter;
  lut.needsUpdate = true;
  return lut;
}

// post_gpu/{bloom,composite,exposure}.rs. The exported fixed exposure already
// includes VPOST bias. Only the brightness gate needs the pre-bias value.
export function configureMapBloom(node: ReturnType<typeof bloom>, strengths: Vector4, light?: MapLighting) {
  const b = light?.bloom;
  strengths.set(0, 0, 0, 0);
  node.strength.value = 0;
  if (!light || !b) return;

  const add = b.blend_mode === null || b.blend_mode === 0 ? b.add_strength : 0;
  const screen = b.blend_mode === null || b.blend_mode === 1 ? b.screen_strength : 0;
  const blur = b.blend_mode === null || b.blend_mode === 2 ? b.blur_strength : 0;
  const peak = Math.max(add, screen, blur);
  if (peak < 1e-5) return;
  strengths.set(add / peak, screen / peak, blur / peak, blur);
  node.strength.value = peak;
  const exposure = light.exposure / Math.max(light.exposureParams.bias_scale, 1e-4);
  node.threshold.value = b.threshold / exposure;
  node.smoothWidth.value = b.threshold_width / exposure;

  // At radius 0.5 Three averages each mip's factor with (1.2 - factor).
  // Cancel this common 0.6 so each authored weight and tint is applied once.
  node.radius.value = 0.5;
  node.bloomTintColors.forEach((tint, i) => {
    tint.fromArray(b.tints[i]).multiplyScalar(b.weights[i] / 0.6);
  });
}

/** Produces display sRGB. The owning RenderPipeline disables outputColorTransform. */
export function createCS2VPost(
  sceneColor: any,
  actorColor: any,
  contact?: Node<'float'>,
  weaponColor?: Node<'vec4'>,
): VPostController {
  const uCurve = uniform(new Vector4(0.22, 0.3, 0.1, 0.2));
  const uRamp = uniform(new Vector4(0.01, 0.3, 11.2, 1.0));
  const uExposure = uniform(1.0);
  const uStrengths = uniform(new Vector4(0, 0, 0, 0)); // add, screen, blur, blurMix
  const uFlash = uniform(0);
  // The initial binding determines the sample type when Three builds WGSL.
  // Keep it filterable even when the sidecar has not arrived yet.
  const fallback = createColorLut(2, new ArrayBuffer(32));
  const colorLut = texture3D(fallback);
  const uLut = uniform(new Vector2(0, 0.5));

  const bloomNode = bloom(sceneColor, 0).setResolutionScale(0.25);
  // bloom.wgsl::threshold_sample uses a linear ramp, not a smoothstep.
  bloomNode.highPassFn = ({ input, threshold, smoothWidth }) => {
    const luma = dot(input.rgb, vec3(0.3, 0.59, 0.11));
    return input.mul(clamp(luma.sub(threshold).div(smoothWidth), 0, 1));
  };
  const actorHalo = gaussianBlur(actorColor, undefined, 3);

  const filmic = Fn(([hdrIn]: [any]) => {
    const hdr = vec3(hdrIn);
    const x = min(hdr.mul(2.8), vec3(uRamp.z));
    const toe = uRamp.x.div(uRamp.y);
    const num = x.mul(x.mul(uCurve.x).mul(float(1).sub(toe)).add(uCurve.y.mul(uCurve.z.sub(toe))));
    const den = x.mul(x.mul(uCurve.x).add(uCurve.y)).add(uCurve.w.mul(uRamp.y));
    return clamp(num.mul(uRamp.w).div(den), vec3(0), vec3(1));
  });

  const composite = (withBloom: boolean, withActors: boolean, withWeapon = false) => Fn(() => {
    const baseRgb = sceneColor.rgb.toVar();
    if (withBloom && contact) baseRgb.mulAssign(contact);
    if (withActors) {
      const haloMask = clamp(actorHalo.a.sub(actorColor.a), 0, 1);
      baseRgb.addAssign(actorHalo.rgb.mul(haloMask).mul(0.85));
    }
    // post.wgsl::fs_composite adds linear bloom before filmic, then screens
    // the exposed bloom and applies the view fade in display space.
    const exposed = baseRgb.mul(uExposure).toVar();
    if (withBloom) {
      exposed.mulAssign(float(1).sub(uStrengths.w));
      exposed.addAssign(bloomNode.rgb.mul(uStrengths.z.mul(uExposure).add(uStrengths.x)));
    }
    // The viewmodel has its own lights and depth buffer but shares the map
    // tonemap, display LUT and flashbang fade. The pass is premultiplied.
    if (withWeapon && weaponColor) {
      exposed.mulAssign(float(1).sub(weaponColor.a));
      exposed.addAssign(weaponColor.rgb);
    }
    const display = (sRGBTransferOETF(filmic(exposed)) as Node<'vec3'>).toVar();
    if (withBloom) {
      const bl = bloomNode.rgb.mul(uExposure);
      const screen = clamp(bl.div(bl.add(0.187)).mul(1.035), 0, 1).mul(uStrengths.y);
      display.addAssign(screen.mul(vec3(1).sub(display)));
    }
    // post.wgsl grades the master volume after screen bloom, before the
    // flash fade. Map RGB endpoints to the centres of the outermost texels.
    If(uLut.x.greaterThan(0), () => {
      const uvw = clamp(display, 0, 1).mul(uLut.x).add(uLut.y);
      display.assign(colorLut.sample(uvw).level(float(0)).rgb);
    });
    return vec4(mix(display, vec3(1), uFlash), sceneColor.a);
  })();

  // A shader select still schedules all referenced passes in Three. Keep
  // absent passes out of the graph and switch only on visibility changes.
  const basic = composite(false, false);
  const lit = composite(true, false);
  const outlined = composite(true, true);
  const armedBasic = composite(false, false, true);
  const armedLit = composite(true, false, true);
  let low = false;
  let actors = false;
  let armed = false;
  let outputNode = lit;
  function syncOutput() {
    const next = armed ? (low ? armedBasic : armedLit) : low ? basic : actors ? outlined : lit;
    if (next === outputNode) return false;
    outputNode = next;
    return true;
  }

  return {
    get outputNode() { return outputNode; },
    setColorLut(lut) {
      colorLut.value = lut ?? fallback;
      const size = lut?.image.width ?? 1;
      uLut.value.set((size - 1) / size, 0.5 / size);
    },
    setLighting(light) {
      configureMapBloom(bloomNode, uStrengths.value, light);
      if (!light) {
        uCurve.value.set(0.22, 0.3, 0.1, 0.2);
        uRamp.value.set(0.01, 0.3, 11.2, 1.0);
        uExposure.value = 1.0;
        return;
      }
      const t = light.tonemap;
      uCurve.value.set(t.shoulder, t.linear_strength, t.linear_angle, t.toe_strength);
      uRamp.value.set(t.toe_num, t.toe_den, t.white, t.gain);
      uExposure.value = light.exposure;
    },
    setQuality(quality) {
      low = quality === 'low';
      return syncOutput();
    },
    setActorsVisible(visible, weapon = false) {
      actors = visible;
      armed = weapon;
      return syncOutput();
    },
    dispose() {
      fallback.dispose();
      bloomNode.dispose();
      actorHalo.dispose();
    },
    setFlash(duration) {
      uFlash.value = MathUtils.clamp(duration / 2.5, 0, 0.9);
    },
  };
}
