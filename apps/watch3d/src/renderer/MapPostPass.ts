import {
  HalfFloatType, ShaderMaterial, Texture, UnsignedByteType, Vector2, Vector3, Vector4,
  WebGLRenderer, WebGLRenderTarget,
} from 'three';
import { ShaderPass } from 'postprocessing';
import type { MapLighting } from '../types/sandbox';

const vertexShader = `
  varying vec2 vUv;
  void main() {
    vUv = uv;
    gl_Position = vec4(position.xy, 0., 1.);
  }`;

// post_gpu/bloom.rs and shaders/bloom.wgsl. Threshold raw HDR before averaging;
// the meter here excludes the VPOST bias used by the final composite.
const downsample = `
  varying vec2 vUv;
  uniform sampler2D inputBuffer;
  uniform vec4 threshold;
  vec3 tap(vec2 delta) {
    vec3 rgb = texture2D(inputBuffer, vUv + delta / vec2(textureSize(inputBuffer, 0))).rgb;
    float luma = threshold.z * dot(rgb, vec3(.3, .59, .11));
    return rgb * clamp((luma - threshold.x) / threshold.y, 0., 1.);
  }
  void main() {
    vec3 rgb = texture2D(inputBuffer, vUv).rgb;
    if (threshold.y > 0.) {
      rgb = (tap(vec2(-1,-1)) + tap(vec2(1,-1)) + tap(vec2(-1,1)) + tap(vec2(1,1))
           + tap(vec2(0))) * .125
          + (tap(vec2(0,-2)) + tap(vec2(0,2)) + tap(vec2(-2,0)) + tap(vec2(2,0))) * .0625
          + (tap(vec2(-2,-2)) + tap(vec2(2,-2)) + tap(vec2(-2,2)) + tap(vec2(2,2))) * .03125;
      rgb *= threshold.w;
    }
    gl_FragColor = vec4(rgb, 1.);
  }`;

const blur = `
  varying vec2 vUv;
  uniform sampler2D inputBuffer;
  uniform vec2 axis;
  void main() {
    vec2 d = axis / vec2(textureSize(inputBuffer, 0));
    gl_FragColor = (texture2D(inputBuffer, vUv - d * 2.196197)
                  + texture2D(inputBuffer, vUv + d * 2.196197)) * .121597
                  + texture2D(inputBuffer, vUv - d * .43006313) * .529213
                  + texture2D(inputBuffer, vUv + d) * .227595;
  }`;

const composite = `
  varying vec2 vUv;
  uniform sampler2D inputBuffer, stage, levels[5];
  uniform vec3 tints[5];
  uniform vec4 strengths;
  uniform vec4 curve, ramp;
  uniform float exposure;

  // post.wgsl: keep signed gain. Factoring out the toe offset avoids cancellation
  // on near-linear curves (Dust II, Mirage, Nuke) with gain around -355.
  vec3 filmic(vec3 hdr) {
    vec3 x = min(hdr * 2.8, vec3(ramp.z));
    float toe = ramp.x / ramp.y;
    vec3 num = x * (x * curve.x * (1. - toe) + curve.y * (curve.z - toe));
    vec3 den = x * (x * curve.x + curve.y) + curve.w * ramp.y;
    return clamp(num * ramp.w / den, 0., 1.);
  }
  void main() {
    vec4 back = texture2D(stage, vUv);
    vec4 scene = texture2D(inputBuffer, vUv);
    if (exposure > 0.) {
      vec3 bloom = texture2D(levels[0], vUv).rgb * tints[0]
                 + texture2D(levels[1], vUv).rgb * tints[1]
                 + texture2D(levels[2], vUv).rgb * tints[2]
                 + texture2D(levels[3], vUv).rgb * tints[3]
                 + texture2D(levels[4], vUv).rgb * tints[4];
      vec3 exposed = (scene.rgb * (1. - strengths.w) + bloom * strengths.z) * exposure
                   + bloom * strengths.x;
      vec3 mapped = filmic(exposed);
      if (strengths.y > 0.) {
        vec3 b = bloom * exposure;
        vec3 screen = clamp(b / (b + .187) * 1.035, 0., 1.) * strengths.y;
        vec3 display = sRGBTransferOETF(vec4(mapped, 1.)).rgb;
        mapped = sRGBTransferEOTF(vec4(display + (1. - display) * screen, 1.)).rgb;
      }
      scene.rgb = mapped;
    }
    gl_FragColor = scene + back * (1. - scene.a);
    #include <colorspace_fragment>
  }`;

function shader(fragmentShader: string, uniforms: ShaderMaterial['uniforms']) {
  return new ShaderMaterial({ vertexShader, fragmentShader, depthTest: false, depthWrite: false,
    uniforms: { inputBuffer: { value: null }, ...uniforms } });
}

export class MapPostPass extends ShaderPass {
  private readonly threshold = new Vector4();
  private readonly axis = new Vector2();
  private readonly down = new ShaderPass(shader(downsample, { threshold: { value: this.threshold } }));
  private readonly filter = new ShaderPass(shader(blur, { axis: { value: this.axis } }));
  private readonly pyramid: WebGLRenderTarget[];
  private readonly scratch: WebGLRenderTarget[];
  private readonly params: ShaderMaterial['uniforms'];
  private bloom: MapLighting['bloom'] = null;

  constructor(stage: Texture, hdr: boolean) {
    const targets = () => Array.from({ length: 5 }, () => new WebGLRenderTarget(1, 1, {
      type: hdr ? HalfFloatType : UnsignedByteType, depthBuffer: false,
    }));
    const pyramid = targets();
    const params = {
      stage: { value: stage }, levels: { value: pyramid.map((level) => level.texture) },
      tints: { value: pyramid.map(() => new Vector3()) }, strengths: { value: new Vector4() },
      curve: { value: new Vector4() }, ramp: { value: new Vector4() }, exposure: { value: 0 },
    };
    super(shader(composite, params));
    this.params = params;
    this.pyramid = pyramid;
    this.scratch = targets();
  }

  setLighting(light?: MapLighting) {
    const u = this.params;
    u.exposure.value = light?.exposure ?? 0;
    this.bloom = light?.bloom ?? null;
    if (!light) return;
    const { tonemap: t, bloom: b } = light;
    u.curve.value.set(t.shoulder, t.linear_strength, t.linear_angle, t.toe_strength);
    u.ramp.value.set(t.toe_num, t.toe_den, t.white, t.gain);
    u.strengths.value.setScalar(0);
    if (!b) return;
    const mode = b.blend_mode;
    const add = mode == null || mode === 0 ? b.add_strength : 0;
    const screen = mode == null || mode === 1 ? b.screen_strength : 0;
    const blur = mode == null || mode === 2 ? b.blur_strength : 0;
    // composite.rs normalizes strengths against the pre-scaled bloom pyramid.
    const peak = Math.max(add, screen, blur);
    if (peak < .00001) {
      this.bloom = null;
      return;
    }
    u.strengths.value.set(add / peak, screen / peak, blur / peak, blur);
    this.threshold.set(b.threshold, b.threshold_width, light.exposure / light.exposureParams.bias_scale, peak);
    b.weights.forEach((w, i) => u.tints.value[i].fromArray(b.tints[i]).multiplyScalar(w));
  }

  override setSize(width: number, height: number) {
    this.pyramid.forEach((level, i) => {
      const w = Math.max(1, width >> (i + 2)), h = Math.max(1, height >> (i + 2));
      level.setSize(w, h);
      this.scratch[i].setSize(w, h);
    });
  }

  override render(renderer: WebGLRenderer, input: WebGLRenderTarget, output: WebGLRenderTarget) {
    const b = this.bloom;
    if (b) {
      this.pyramid.forEach((level, i) => {
        this.threshold.y = i === 0 ? b.threshold_width : 0;
        this.down.render(renderer, this.pyramid[i - 1] ?? input, level);
        this.axis.set(1, 0);
        this.filter.render(renderer, level, this.scratch[i]);
        this.axis.set(0, 1);
        this.filter.render(renderer, this.scratch[i], level);
      });
    }
    super.render(renderer, input, output);
  }

  override dispose() {
    for (const target of [...this.pyramid, ...this.scratch]) target.dispose();
    super.dispose();
  }
}
