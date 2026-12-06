import {
  DataTexture, DepthTexture, FloatType, NearestFilter, NoBlending, RenderTarget, RGFormat, UnsignedIntType, Vector2, Vector4,
  type PerspectiveCamera, type Texture,
} from 'three';
import {
  Fn, If, Loop, abs, array, bitAnd, bitOr, bitXor, clamp, cos, cross, dFdx, dFdy, dot, float, floor, fract, int,
  inverseSqrt, ivec2, log2, max, min, pow, screenCoordinate, select, shiftLeft, shiftRight, sin, smoothstep, texture,
  textureLoad, textureSize, trunc, uint, uniform, uv, uvec2, vec2, vec3, vec4,
} from 'three/tsl';
import { NodeMaterial, QuadMesh, type Node, type TextureNode, type UniformNode, type WebGPURenderer } from 'three/webgpu';

import { tslDepthKey, tslViewDepth } from './tslCommon';

const skyDepth = 0.9999;
const radius = 24; // Source units
const bias = 0.55;
const strength = 1;

const placeholderDepth = new DepthTexture(1, 1, UnsignedIntType);
const placeholderVisibility = new DataTexture(new Float32Array([1, 0]), 1, 1, RGFormat, FloatType);
placeholderVisibility.minFilter = NearestFilter;
placeholderVisibility.magFilter = NearestFilter;
placeholderVisibility.generateMipmaps = false;
placeholderVisibility.needsUpdate = true;

const tslDepthWeight = Fn(([tapKey, centerKey]: [Node<'float'>, Node<'float'>]): Node<'float'> => {
  return max(float(0.0), float(1.0).sub(abs(tapKey.sub(centerKey)).mul(2000.0)));
});

const minIvec2 = min as unknown as (a: Node<'ivec2'>, b: Node<'ivec2'>) => Node<'ivec2'>;
const maxIvec2 = max as unknown as (a: Node<'ivec2'>, b: Node<'ivec2'>) => Node<'ivec2'>;
const clampIvec2 = clamp as unknown as (v: Node<'ivec2'>, lo: Node<'ivec2'>, hi: Node<'ivec2'>) => Node<'ivec2'>;
const clampInt = clamp as unknown as (v: Node<'int'>, lo: Node<'int'>, hi: Node<'int'>) => Node<'int'>;
const shiftRightIvec2 = shiftRight as unknown as (a: Node<'ivec2'>, b: Node<'uvec2'>) => Node<'ivec2'>;
const shiftLeftIvec2 = shiftLeft as unknown as (a: Node<'ivec2'>, b: Node<'uvec2'>) => Node<'ivec2'>;
const shiftLeftIntUint = shiftLeft as unknown as (a: Node<'int'>, b: Node<'uint'>) => Node<'int'>;
const bitAndIvec2 = bitAnd as unknown as (a: Node<'ivec2'>, b: Node<'ivec2'>) => Node<'ivec2'>;
const bitOrIvec2 = bitOr as unknown as (a: Node<'ivec2'>, b: Node<'ivec2'>) => Node<'ivec2'>;

// ssao_downsample_depth_pc_50_ps 0-0 selects one texel in each quad.
// Its checkerboard offset alternates every mip, so a single base-depth
// lookup yields the same sample without allocating and drawing the pyramid.
const tslDepthMipTexel = Fn(([tap, level, halfSizeInt]: [Node<'ivec2'>, Node<'int'>, Node<'ivec2'>]): Node<'ivec2'> => {
  const shift = uvec2(uint(level));
  const maxPixel = maxIvec2(shiftRightIvec2(halfSizeInt, shift), ivec2(1)).sub(1);
  const pixel = clampIvec2(shiftRightIvec2(tap, shift), ivec2(0), maxPixel).toConst();
  const parity = bitAndIvec2(pixel, ivec2(1)).toConst();
  const inverted = ivec2(1).sub(parity.yx).toConst();
  const isEvenLevel = bitAnd(level, int(1)).equal(int(0));
  const lowBits = select(
    isEvenLevel,
    parity.mul(21).add(inverted.mul(10)),
    inverted.mul(21).add(parity.mul(10)),
  ).toConst();
  const lowMask = shiftLeftIntUint(int(1), uint(level)).sub(1);
  return minIvec2(bitOrIvec2(shiftLeftIvec2(pixel, shift), bitAndIvec2(lowBits, ivec2(lowMask))), halfSizeInt.sub(1));
});

export interface AmbientOcclusionCompositeUniforms {
  readonly aoDepth: TextureNode;
  readonly aoVisibility: TextureNode;
  readonly aoProjection: UniformNode<'vec2', Vector2>;
  readonly aoStrength: UniformNode<'float', number>;
}

export function createAmbientOcclusionCompositeUniforms(): AmbientOcclusionCompositeUniforms {
  return {
    aoDepth: texture(placeholderDepth, uv()),
    aoVisibility: texture(placeholderVisibility, uv()),
    aoProjection: uniform(new Vector2(2, 1 - 2 / 50_000)),
    aoStrength: uniform(0),
  };
}

/**
 * Full-resolution depth-aware bilateral AO upsample and visibility modulation,
 * shared inline by the scene post-process composite pass.
 */
export function tslAmbientOcclusionVisibility(
  uvNode: Node<'vec2'>,
  hdrNode: Node<'vec3'>,
  uniforms: AmbientOcclusionCompositeUniforms,
): Node<'float'> {
  return Fn((): Node<'float'> => {
    const out = float(1.0).toVar();
    const peak = max(max(hdrNode.r, hdrNode.g), hdrNode.b).toConst();
    const raw = texture(uniforms.aoDepth, uvNode).r.toConst();
    If(uniforms.aoStrength.greaterThan(0.0).and(peak.lessThan(2.0)).and(raw.lessThan(skyDepth)), () => {
      const centerKey = tslDepthKey(tslViewDepth(raw, uniforms.aoProjection)).toConst();
      const size = ivec2(textureSize(uniforms.aoVisibility) as unknown as Node<'uvec2'>).toConst();
      const maxCoord = size.sub(1).toConst();
      const coord = uvNode.mul(vec2(size)).sub(0.5).toConst();
      const base = ivec2(floor(coord)).toConst();
      const f = fract(coord).toConst();

      const a = textureLoad(uniforms.aoVisibility, clampIvec2(base, ivec2(0), maxCoord), 0).toConst();
      const b = textureLoad(uniforms.aoVisibility, clampIvec2(base.add(ivec2(1, 0)), ivec2(0), maxCoord), 0).toConst();
      const c = textureLoad(uniforms.aoVisibility, clampIvec2(base.add(ivec2(0, 1)), ivec2(0), maxCoord), 0).toConst();
      const d = textureLoad(uniforms.aoVisibility, clampIvec2(base.add(ivec2(1, 1)), ivec2(0), maxCoord), 0).toConst();

      const bilinear = vec4(
        float(1.0).sub(f.x).mul(float(1.0).sub(f.y)),
        f.x.mul(float(1.0).sub(f.y)),
        float(1.0).sub(f.x).mul(f.y),
        f.x.mul(f.y),
      );
      const weights = bilinear.mul(vec4(
        tslDepthWeight(a.g, centerKey),
        tslDepthWeight(b.g, centerKey),
        tslDepthWeight(c.g, centerKey),
        tslDepthWeight(d.g, centerKey),
      )).toConst();
      const darkness = dot(weights, vec4(1.0).sub(vec4(a.r, b.r, c.r, d.r)))
        .div(max(float(0.03), dot(weights, vec4(1.0))));
      out.assign(float(1.0).sub(darkness.mul(uniforms.aoStrength).mul(float(1.0).sub(smoothstep(1.0, 2.0, peak)))));
    });
    return out;
  })();
}

function createTarget(): RenderTarget {
  return new RenderTarget(1, 1, {
    format: RGFormat,
    type: FloatType,
    minFilter: NearestFilter,
    magFilter: NearestFilter,
    depthBuffer: false,
    generateMipmaps: false,
  });
}

function createFullscreenMaterial(fragmentNode: Node<'vec4'>): NodeMaterial {
  const material = new NodeMaterial();
  material.fragmentNode = fragmentNode;
  material.blending = NoBlending;
  material.depthTest = false;
  material.depthWrite = false;
  material.toneMapped = false;
  return material;
}

export class SourceAmbientOcclusionPass {
  readonly depthProjection = new Vector2();
  private readonly visibility = createTarget();
  private readonly scratch = createTarget();

  private readonly sceneDepthNode = texture(placeholderDepth, uv());
  private readonly depthProjectionUniform = uniform(this.depthProjection);
  private readonly viewRayUniform = uniform(new Vector4());
  private readonly halfSizeUniform = uniform(new Vector2(1, 1));

  private readonly blurInputNode = texture(this.visibility.texture, uv());
  private readonly blurAxisUniform = uniform(new Vector2(1, 0));

  readonly estimateMaterial: NodeMaterial;
  readonly blurMaterial: NodeMaterial;
  private readonly quad: QuadMesh;

  constructor() {
    // CS2 1.42.0.1 ssao_scalable_ambient_obscurance_vulkan_50_ps 0-0.
    const estimateNode = Fn((): Node<'vec4'> => {
      const size = ivec2(textureSize(this.sceneDepthNode) as unknown as Node<'uvec2'>).toConst();
      const halfSize = this.halfSizeUniform;
      const halfSizeInt = ivec2(halfSize).toConst();
      const stride = vec2(size).div(halfSize).toConst();
      const fragCoord = screenCoordinate.toConst();
      const pixel = ivec2(fragCoord).toConst();

      const positionAt = (coord: Node<'vec2'>, z: Node<'float'>): Node<'vec3'> => {
        const uvNorm = coord.div(halfSize);
        const ndc = vec2(uvNorm.x.mul(2.0).sub(1.0), float(1.0).sub(uvNorm.y.mul(2.0)));
        const ray = ndc.mul(this.viewRayUniform.xy).add(this.viewRayUniform.zw);
        return vec3(ray, -1.0).mul(z);
      };

      const fetchDepth = (p: Node<'ivec2'>): Node<'float'> => {
        const clamped = clampIvec2(ivec2(vec2(p).add(0.5).mul(stride)), ivec2(0), size.sub(1));
        return textureLoad(this.sceneDepthNode, clamped, 0).r;
      };

      const raw = fetchDepth(pixel).toConst();
      const z = tslViewDepth(raw, this.depthProjectionUniform).toConst();
      const center = positionAt(fragCoord, z).toConst();
      const normalVector = cross(dFdx(center), dFdy(center)).toConst();
      const normalLength2 = dot(normalVector, normalVector).toConst();
      const pixelRadius = abs(
        float(radius).mul(halfSize.y.mul(0.5).div(this.viewRayUniform.y)).div(z),
      ).toConst();
      const centerKey = tslDepthKey(z).toConst();
      const visibility = float(1.0).toVar();

      If(raw.lessThan(skyDepth).and(pixelRadius.greaterThan(1.0)).and(normalLength2.greaterThan(0.0)), () => {
        const normal = normalVector.mul(inverseSqrt(normalLength2)).toConst();
        // screenCoordinate is already top-left origin (matching Source's pixel space).
        const pixelHash = float(
          bitXor(pixel.x.mul(3), pixel.y.add(pixel.x.mul(pixel.y))),
        ).mul(8.0).toConst();

        const sum = float(0.0).toVar();
        Loop({ start: int(0), end: int(11), type: 'int', condition: '<' }, ({ i }) => {
          const sampleIndex = float(i).add(0.5).toConst();
          const rawAngle = sampleIndex.mul(3.996364116668701).add(pixelHash).toConst();
          const angle = rawAngle.sub(trunc(rawAngle.div(6.2831854820251465)).mul(6.2831854820251465)).toConst();
          const sampleRadius = sampleIndex.mul(0.09090909361839294).mul(pixelRadius).toConst();
          const tap = pixel.add(ivec2(vec2(cos(angle), sin(angle)).mul(sampleRadius))).toConst();
          const level = clampInt(int(floor(log2(sampleRadius))).sub(3), int(0), int(5)).toConst();
          const mipTap = tslDepthMipTexel(tap, level, halfSizeInt).toConst();
          const tapZ = tslViewDepth(fetchDepth(mipTap), this.depthProjectionUniform).toConst();
          const v = positionAt(vec2(tap).add(0.5), tapZ).sub(center).toConst();
          const falloff = max(float(1.0).sub(dot(v, v).mul(1.0 / (radius * radius))), float(0.0));
          const horizon = max(dot(v, normal).sub(bias), float(0.0));
          sum.addAssign(falloff.mul(horizon).mul(4.0));
        });

        visibility.assign(pow(
          clamp(float(1.0).sub(sum.mul(strength).div(11.0 * radius)), 0.0, 1.0),
          1.4,
        ));
      });

      return vec4(visibility, centerKey, 0.0, 1.0);
    })();

    // CS2 1.42.0.1 ssao_bilateral_blur_pc_50_ps 0-0, instructions 0–85.
    const blurWeights = array([float(0.444893), float(0.422649), float(0.392902), float(0.362970)]);
    const blurNode = Fn((): Node<'vec4'> => {
      const pixel = ivec2(screenCoordinate).toConst();
      const size = ivec2(textureSize(this.blurInputNode) as unknown as Node<'uvec2'>).toConst();
      const center = textureLoad(this.blurInputNode, clampIvec2(pixel, ivec2(0), size.sub(1)), 0).rg.toConst();
      const axis = ivec2(this.blurAxisUniform).toConst();
      const total = float(0.153170).toVar();
      const sum = center.r.mul(0.153170).toVar();

      Loop({ start: int(-4), end: int(4), type: 'int', condition: '<=' }, ({ i }) => {
        If(i.notEqual(int(0)), () => {
          const tapPixel = pixel.add(axis.mul(i.mul(2))).toConst();
          const inBounds = tapPixel.x.greaterThanEqual(0)
            .and(tapPixel.y.greaterThanEqual(0))
            .and(tapPixel.x.lessThan(size.x))
            .and(tapPixel.y.lessThan(size.y));
          const tap = select(
            inBounds,
            textureLoad(this.blurInputNode, clampIvec2(tapPixel, ivec2(0), size.sub(1)), 0).rg,
            vec2(0.0),
          ).toConst();
          const weightIndex = abs(i).sub(1);
          const weight = blurWeights.element(weightIndex).mul(tslDepthWeight(tap.g, center.g)).toConst();
          sum.addAssign(weight.mul(tap.r));
          total.addAssign(weight);
        });
      });

      return vec4(sum.div(total.add(0.0001)), center.g, 0.0, 1.0);
    })();

    this.estimateMaterial = createFullscreenMaterial(estimateNode);
    this.blurMaterial = createFullscreenMaterial(blurNode);
    this.quad = new QuadMesh(this.estimateMaterial);
    this.quad.frustumCulled = false;
  }

  /** Expose uniform references for inspection and testing. */
  get uniforms() {
    return {
      sceneDepth: this.sceneDepthNode,
      depthProjection: this.depthProjectionUniform,
      viewRay: this.viewRayUniform,
      halfSize: this.halfSizeUniform,
      inputTexture: this.blurInputNode,
      axis: this.blurAxisUniform,
    };
  }

  /** The input is a resolved hardware depth texture from the scene camera. */
  render(renderer: WebGPURenderer, depthTexture: DepthTexture, camera: PerspectiveCamera): Texture {
    const { width, height } = depthTexture.image as { width: number; height: number };
    if (!width || !height) throw new RangeError('Ambient occlusion requires a sized depth texture');
    const w = Math.max(1, Math.ceil(width / 2));
    const h = Math.max(1, Math.ceil(height / 2));
    this.visibility.setSize(w, h);
    this.scratch.setSize(w, h);
    this.sceneDepthNode.value = depthTexture;
    this.halfSizeUniform.value.set(w, h);
    const p = camera.projectionMatrix.elements;
    this.viewRayUniform.value.set(1 / p[0], 1 / p[5], p[8] / p[0], p[9] / p[5]);
    this.depthProjection.set(camera.near, 1 - camera.near / camera.far);

    const previous = renderer.getRenderTarget();
    const face = renderer.getActiveCubeFace();
    const mip = renderer.getActiveMipmapLevel();
    const autoClear = renderer.autoClear;
    renderer.autoClear = false;
    try {
      this.draw(renderer, this.estimateMaterial, this.visibility);
      this.blurInputNode.value = this.visibility.texture;
      this.blurAxisUniform.value.set(1, 0);
      this.draw(renderer, this.blurMaterial, this.scratch);
      this.blurInputNode.value = this.scratch.texture;
      this.blurAxisUniform.value.set(0, 1);
      this.draw(renderer, this.blurMaterial, this.visibility);
    } finally {
      this.sceneDepthNode.value = placeholderDepth;
      renderer.setRenderTarget(previous, face, mip);
      renderer.autoClear = autoClear;
    }
    return this.visibility.texture;
  }

  private draw(renderer: WebGPURenderer, material: NodeMaterial, destination: RenderTarget): void {
    this.quad.material = material;
    renderer.setRenderTarget(destination);
    this.quad.render(renderer);
  }

  dispose(): void {
    this.visibility.dispose();
    this.scratch.dispose();
    this.estimateMaterial.dispose();
    this.blurMaterial.dispose();
  }
}
