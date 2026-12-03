// CS2 port of Renderer/Renderer/PostProcess/BloomRenderer.cs, ValveResourceFormat
// eae48c065659747a133cb01eab331981c9f29894. Copyright (c) 2015 ValveResourceFormat
// Contributors. MIT license distributed in public/licenses/ValveResourceFormat-MIT.txt.
import {
  BufferGeometry, Float32BufferAttribute, GLSL3, HalfFloatType, LinearFilter,
  Mesh, NoBlending, OrthographicCamera, RawShaderMaterial, Scene, Texture,
  Vector2, Vector3, WebGLRenderer, WebGLRenderTarget,
} from 'three';
import type { MapBloom } from '../../data/mapSceneBinary';
import { bloomFilterShader, bloomThresholdShader } from './sourceBloomShader';
import { exposureVertex } from './sourceExposure';

export type SourceBloomSettings = MapBloom;

const white = [1, 1, 1] as const;
export const sourceEffectsOnlyBloom: SourceBloomSettings = {
  addStrength: 1, screenStrength: 0, blurStrength: 0,
  threshold: 1.05, thresholdWidth: 1.661, weights: [0.2, 0.2, 0.2, 0.2, 0.2],
  tints: [white, white, white, white, white],
};

export function sourceBloomStrengths(settings: SourceBloomSettings): readonly [number, number, number] {
  const { addStrength, screenStrength, blurStrength, blendMode } = settings;
  switch (blendMode) {
    case 'add': return [addStrength, 0, 0];
    case 'screen': return [0, screenStrength, 0];
    case 'blur': return [0, 0, blurStrength];
    default: return [addStrength, screenStrength, blurStrength];
  }
}

const vertexShader = `
precision highp float;
in vec3 position;
#ifdef BLOOM_THRESHOLD
${exposureVertex}
flat out float exposure;
#endif
void main() {
  #ifdef BLOOM_THRESHOLD
  exposure = sceneExposure();
  #endif
  gl_Position = vec4(position, 1.0);
}
`;

function target() {
  return new WebGLRenderTarget(1, 1, {
    type: HalfFloatType, minFilter: LinearFilter, magFilter: LinearFilter,
    depthBuffer: false, stencilBuffer: false, generateMipmaps: false,
  });
}

function material(fragment: string, defines = {}) {
  const uniforms = {
    inputTexture: { value: null as Texture | null }, effects: { value: null as Texture | null },
    hasEffects: { value: false }, fixedExposure: { value: 1 }, biasScale: { value: 1 },
    exposureTexture: { value: null as Texture | null }, hasAutoExposure: { value: false },
    sceneStrength: { value: 1 }, threshold: { value: 1 }, thresholdWidth: { value: 1 },
    sceneDepth: { value: null as Texture | null }, skyboxStrength: { value: 1 },
    source: { value: null as Texture | null }, current: { value: null as Texture | null },
    axis: { value: new Vector2() }, outputSize: { value: new Vector2() },
    sourceTint: { value: new Vector3() }, currentTint: { value: new Vector3() },
  };
  return Object.assign(new RawShaderMaterial({
    vertexShader, fragmentShader: 'precision highp float;\nprecision highp int;\n' + fragment,
    defines, glslVersion: GLSL3, depthTest: false, depthWrite: false, blending: NoBlending, uniforms,
  }), { uniforms });
}

export class SourceBloom {
  private readonly mips = Array.from({ length: 4 }, () => ({ image: target(), scratch: target() }));
  private readonly threshold = material(bloomThresholdShader, { BLOOM_THRESHOLD: '' });
  private readonly downsample = material(bloomFilterShader, { BLOOM_PASS: 0 });
  private readonly blur = material(bloomFilterShader, { BLOOM_PASS: 1 });
  private readonly tent = material(bloomFilterShader, { BLOOM_PASS: 2 });
  private readonly final = material(bloomFilterShader, { BLOOM_PASS: 3 });
  private readonly firstTint = new Vector3();
  private readonly geometry = new BufferGeometry().setAttribute('position',
    new Float32BufferAttribute([-1, -1, 0, 3, -1, 0, -1, 3, 0], 3));
  private readonly triangle = new Mesh<BufferGeometry, RawShaderMaterial>(this.geometry, this.threshold);
  private readonly scene = new Scene();
  private readonly camera = new OrthographicCamera();

  constructor() {
    this.triangle.frustumCulled = false;
    this.scene.add(this.triangle);
  }

  // The input is the resolved linear scene. The optional effects texture contains
  // linear particle colors. The accumulated texture is consumed by the final VRF composite.
  render(renderer: WebGLRenderer, sceneColor: Texture, effectsBloom: Texture | null,
    width: number, height: number, exposure: number, mapBloom: SourceBloomSettings | null,
    biasScale: number, exposureTexture: Texture | null, sceneDepth: Texture | null): Texture {
    const settings = mapBloom ?? sourceEffectsOnlyBloom;
    const previous = renderer.getRenderTarget();
    const autoClear = renderer.autoClear;
    const draw = (shader: RawShaderMaterial, destination: WebGLRenderTarget) => {
      this.triangle.material = shader;
      renderer.setRenderTarget(destination);
      renderer.render(this.scene, this.camera);
    };
    const tint = (value: Vector3, index: number) =>
      value.fromArray(settings.tints[index]!).multiplyScalar(settings.weights[index]!);
    renderer.autoClear = false;
    try {
      for (const [index, mip] of this.mips.entries()) {
        const divisor = 4 * 2 ** index;
        const w = Math.max(1, Math.floor(width / divisor));
        const h = Math.max(1, Math.floor(height / divisor));
        mip.image.setSize(w, h);
        mip.scratch.setSize(w, h);
      }
      const first = this.mips[0]!;
      if (first.image.width < 16 || first.image.height < 16) {
        renderer.setRenderTarget(first.scratch);
        const gl = renderer.getContext() as WebGL2RenderingContext;
        gl.clearBufferfv(gl.COLOR, 0, [0, 0, 0, 0]);
        return first.scratch.texture;
      }
      const u = this.threshold.uniforms;
      u.inputTexture.value = sceneColor;
      u.effects.value = effectsBloom;
      u.hasEffects.value = effectsBloom !== null;
      u.fixedExposure.value = exposure;
      u.exposureTexture.value = exposureTexture;
      u.hasAutoExposure.value = exposureTexture !== null;
      u.biasScale.value = biasScale;
      u.sceneStrength.value = mapBloom ? Math.max(...sourceBloomStrengths(settings)) : 0;
      u.sceneDepth.value = sceneDepth;
      u.skyboxStrength.value = sceneDepth === null ? 1 : Math.max(0, settings.skyboxStrength ?? 1);
      u.threshold.value = settings.threshold;
      u.thresholdWidth.value = Math.max(0.0001, settings.thresholdWidth);
      draw(this.threshold, first.image);

      const { downsample, blur, tent, final } = this;
      for (const [level, mip] of this.mips.entries()) {
        if (level > 0) {
          downsample.uniforms.source.value = this.mips[level - 1]!.image.texture;
          draw(downsample, mip.image);
        }
        blur.uniforms.source.value = mip.image.texture;
        blur.uniforms.axis.value.set(1, 0);
        draw(blur, mip.scratch);
        blur.uniforms.source.value = mip.scratch.texture;
        blur.uniforms.axis.value.set(0, 1);
        draw(blur, mip.image);
      }

      let accumulated = this.mips[3]!.image.texture;
      for (let level = 2; level >= 0; --level) {
        const mip = this.mips[level]!;
        const shader = level === 0 ? final : tent;
        const uniforms = shader.uniforms;
        uniforms.source.value = accumulated;
        uniforms.current.value = mip.image.texture;
        uniforms.outputSize.value.set(mip.image.width, mip.image.height);
        if (level === 2) tint(uniforms.sourceTint.value, 4);
        else uniforms.sourceTint.value.setScalar(1);
        tint(uniforms.currentTint.value, level + 1);
        if (level === 0) uniforms.currentTint.value.add(tint(this.firstTint, 0));
        draw(shader, mip.scratch);
        accumulated = mip.scratch.texture;
      }
      return accumulated;
    } finally {
      renderer.setRenderTarget(previous);
      renderer.autoClear = autoClear;
    }
  }

  dispose() {
    this.geometry.dispose();
    this.threshold.dispose();
    for (const shader of [this.downsample, this.blur, this.tent, this.final]) shader.dispose();
    for (const mip of this.mips) {
      mip.image.dispose();
      mip.scratch.dispose();
    }
  }
}
