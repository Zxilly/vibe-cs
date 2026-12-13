import {
  HalfFloatType, MathUtils, NearestFilter, ShaderMaterial, Texture, UnsignedByteType, Vector2, Vector3, Vector4,
  type Scene,
  WebGLRenderer, WebGLRenderTarget,
} from 'three';
import { ShaderPass } from 'postprocessing';
import type { MapLighting, RenderQuality, SandboxFrame } from '../types/sandbox';
import type { CameraRig } from './CameraRig';
import type { MapSandbox } from './MapSandbox';
import { MapResolve, resolveShader, glowBlur } from './MapResolve';
import { TIERS } from './quality';
import { TABLE_WIDTH } from './coords';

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

// dof2.wgsl: two affine CoC ramps, capped gather and running-mean rejection.
// The spectator lens focuses on the orbit pivot, not a player POV lens.
const dof = `
  varying vec2 vUv;
  uniform highp sampler2D inputBuffer, depth;
  uniform vec4 lens;
  uniform int count;
  uniform vec4 taps[16];
  float coc(vec2 uv) {
    float z = texture2D(depth, uv).r;
    float distance = lens.x * lens.y / mix(lens.y, lens.x, z);
    return clamp((abs(distance / lens.z - 1.) - .1) / .5, 0., 1.);
  }
  void main() {
    vec4 center = texture2D(inputBuffer, vUv);
    float cap = 2. * coc(vUv);
    vec3 sum = center.rgb;
    if (cap > 0. && center.a > 0.) {
      vec2 pixel = lens.w / vec2(textureSize(inputBuffer, 0));
      for (int i = 0; i < count; i++) {
        vec4 tap = taps[i];
        vec2 uv = vUv + tap.xy * pixel;
        vec4 color = textureLod(inputBuffer, uv, 0.);
        float w = smoothstep(tap.z, tap.w, min(cap, coc(uv))) * color.a;
        sum += mix(sum / float(i + 1), color.rgb, w);
      }
      center.rgb = sum / float(count + 1);
    }
    gl_FragColor = center;
  }`;

const composite = `
  varying vec2 vUv;
  uniform sampler2D inputBuffer, stage, levels[5];
  uniform vec3 tints[5];
  uniform vec4 strengths;
  uniform vec4 curve, ramp;
  uniform float exposure;
  uniform bool bloomEnabled, capturing;
  uniform sampler2D captured;
  uniform vec2 flash;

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
      vec3 bloom = vec3(0.);
      if (bloomEnabled) bloom = texture2D(levels[0], vUv).rgb * tints[0]
                 + texture2D(levels[1], vUv).rgb * tints[1]
                 + texture2D(levels[2], vUv).rgb * tints[2]
                 + texture2D(levels[3], vUv).rgb * tints[3]
                 + texture2D(levels[4], vUv).rgb * tints[4];
      vec3 exposed = (scene.rgb * (bloomEnabled ? 1. - strengths.w : 1.) + bloom * strengths.z) * exposure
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
    if (capturing) {
      gl_FragColor = sRGBTransferOETF(gl_FragColor);
      return;
    }
    // csgo_flashbang_overlay.wgsl: point-clamped LDR afterimage, additive in linear space.
    if (flash.x > 0.) {
      vec2 a = sRGBTransferEOTF(vec4(flash, 0., 1.)).xy;
      vec3 shot = texture2D(captured, vUv).rgb;
      gl_FragColor = vec4(gl_FragColor.rgb + pow(shot, vec3(2.2)) * a.y * 4. + a.x, 1.);
    }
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
  private readonly resolve: MapResolve;
  private readonly atmosphere: ShaderPass;
  private readonly glow = new ShaderPass(shader(glowBlur, { axis: { value: this.axis } }));
  private readonly resolved: WebGLRenderTarget;
  private readonly focused: WebGLRenderTarget;
  private readonly capture = new WebGLRenderTarget(1, 1, {
    depthBuffer: false, minFilter: NearestFilter, magFilter: NearestFilter,
  });
  private readonly lens = new Vector4();
  private readonly gather: ShaderPass;
  private readonly tapCount = { value: 0 };
  private readonly taps = Array.from({ length: 16 }, () => new Vector4());
  private quality: RenderQuality = 'high';
  private players = false;
  private flashKey?: string;
  private capturePending = false;

  constructor(stage: Texture, hdr: boolean, private rig: CameraRig, private map: MapSandbox, actors: Scene) {
    const targets = () => Array.from({ length: 5 }, () => new WebGLRenderTarget(1, 1, {
      type: hdr ? HalfFloatType : UnsignedByteType, depthBuffer: false,
    }));
    const pyramid = targets();
    const params = {
      stage: { value: stage }, levels: { value: pyramid.map(() => null) },
      bloomEnabled: { value: false }, flash: { value: new Vector2() },
      captured: { value: null }, capturing: { value: false },
      tints: { value: pyramid.map(() => new Vector3()) }, strengths: { value: new Vector4() },
      curve: { value: new Vector4() }, ramp: { value: new Vector4() }, exposure: { value: 0 },
    };
    super(shader(composite, params));
    this.params = params;
    this.pyramid = pyramid;
    this.scratch = targets();
    this.needsDepthTexture = true;
    this.resolve = new MapResolve(rig, map, actors);
    this.atmosphere = new ShaderPass(shader(resolveShader, this.resolve.uniforms));
    this.resolved = pyramid[0].clone();
    this.focused = pyramid[0].clone();
    this.gather = new ShaderPass(shader(dof, {
      lens: { value: this.lens }, taps: { value: this.taps }, count: this.tapCount,
      depth: this.resolve.uniforms.depth,
    }));
  }

  override setDepthTexture(texture: Texture) {
    this.resolve.uniforms.depth.value = this.map.effects.uniforms.uDepth.value = texture;
  }

  setQuality(quality: RenderQuality) {
    this.quality = quality;
    const n = this.tapCount.value = TIERS[quality].dof;
    for (let i = 0; i < n; i++) {
      const r = Math.sqrt((i + .5) / n);
      const theta = i * Math.PI * (3 - Math.sqrt(5));
      this.taps[i].set(r * Math.cos(theta), r * Math.sin(theta), r - .15, r + .15);
    }
    if (!n) this.focused.setSize(1, 1);
    if (quality === 'low') {
      this.resolve.dispose();
      this.resolved.setSize(1, 1);
    }
  }

  pushFrame(frame: SandboxFrame | null) {
    this.players = !!frame?.players.some(player => player.alive);
    const flash = this.params.flash.value as Vector2;
    flash.set(0, 0);
    let peak = 0;
    let key: string | undefined;
    if (frame) for (const player of frame.players) {
      const remaining = player.flashDuration;
      if (!player.alive || remaining <= 0) continue;
      // viewmodel_gpu/optics.rs: Observer mode, default observer opacity and full peak.
      const onset = player.flashOnsetTick;
      const duration = onset == null ? Math.max(remaining, 2) : remaining + (frame.tick - onset) / frame.tickRate;
      const alpha = .12 * .6 * Math.min(1, remaining / Math.max(.0001, Math.min(2, duration))) ** 3;
      if (alpha <= peak) continue;
      peak = alpha;
      key = `${player.id}:${onset ?? Math.round(frame.tick + remaining * frame.tickRate)}`;
      flash.set(alpha, .12 * .6 * MathUtils.smoothstep(remaining, 0, duration));
    }
    if (key !== this.flashKey) this.capturePending = !!key;
    this.flashKey = key;
  }

  setLighting(light?: MapLighting) {
    this.resolve.setLighting();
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
    if (this.flashKey && (width !== this.capture.width || height !== this.capture.height)) this.capturePending = true;
    this.pyramid.forEach((level, i) => {
      const w = Math.max(1, width >> (i + 2)), h = Math.max(1, height >> (i + 2));
      level.setSize(w, h);
      this.scratch[i].setSize(w, h);
    });
  }

  override render(renderer: WebGLRenderer, input: WebGLRenderTarget, output: WebGLRenderTarget) {
    const { width, height } = input;
    const u = this.params;
    if (this.map.effects.sky) {
      const resolve = this.resolve;
      resolve.prepare(renderer, this.players, width, height);
      if (this.players) {
        this.axis.set(2, 0);
        this.glow.render(renderer, resolve.mask, resolve.temp);
        this.axis.set(0, 1);
        this.glow.render(renderer, resolve.temp, resolve.glow);
      }
      this.resolved.setSize(width, height);
      this.atmosphere.render(renderer, input, this.resolved);
      input = this.resolved;
      const { camera, focusDistance } = this.rig;
      const zoom = 1 - MathUtils.smoothstep(focusDistance, TABLE_WIDTH / 6, TABLE_WIDTH / 2);
      if (zoom > 0 && this.tapCount.value) {
        this.lens.set(camera.near, camera.far, focusDistance, zoom * 2 * renderer.getPixelRatio());
        this.focused.setSize(width, height);
        this.gather.render(renderer, input, this.focused);
        input = this.focused;
      }
    }
    const b = this.bloom;
    const levels = b ? TIERS[this.quality].bloom : 0;
    u.bloomEnabled.value = levels > 0;
    for (let i = 0; i < 5; i++) u.levels.value[i] = i < levels ? this.pyramid[i].texture : null;
    if (b && levels) {
      this.pyramid.forEach((level, i) => {
        if (i >= levels) return;
        this.threshold.y = i === 0 ? b.threshold_width : 0;
        this.down.render(renderer, this.pyramid[i - 1] ?? input, level);
        this.axis.set(1, 0);
        this.filter.render(renderer, level, this.scratch[i]);
        this.axis.set(0, 1);
        this.filter.render(renderer, this.scratch[i], level);
      });
    }
    if (this.capturePending) {
      this.capture.setSize(width, height);
      u.capturing.value = true;
      u.captured.value = null;
      this.renderToScreen = false;
      super.render(renderer, input, this.capture);
      this.renderToScreen = true;
      u.capturing.value = this.capturePending = false;
    }
    u.captured.value = this.flashKey ? this.capture.texture : null;
    super.render(renderer, input, output);
  }

  override dispose() {
    this.resolve.dispose();
    for (const target of [...this.pyramid, ...this.scratch]) target.dispose();
    super.dispose();
  }
}
