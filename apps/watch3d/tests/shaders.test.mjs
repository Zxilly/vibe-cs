import assert from 'node:assert/strict';
import test from 'node:test';
import {
  CustomBlending, DstColorFactor, NoColorSpace, OneFactor, OneMinusSrcAlphaFactor, SrcColorFactor, SRGBColorSpace, ZeroFactor,
  BufferAttribute, DirectionalLight, Group, LinearFilter, Mesh, MeshStandardMaterial,
  NodeMaterial, PerspectiveCamera, PlaneGeometry, Scene, Texture, Vector4,
  WebGPUBackend, WebGPURenderer, WGSLNodeBuilder,
} from 'three/webgpu';
import { lights, pass, renderGroup } from 'three/tsl';
import { bloom } from 'three/addons/tsl/display/BloomNode.js';
import { MapEffects } from '../src/renderer/MapEffects.ts';
import { createDioramaCutUniforms } from '../src/renderer/shaders/dioramaCut.ts';
import {
  attachSource2DetailMaps, createSource2MapMaterial, detachSource2DetailMaps,
} from '../src/renderer/shaders/source2Map.ts';
import { configureMapBloom, createColorLut, createCS2VPost } from '../src/renderer/shaders/vpost.ts';

test('WebGPU executes opaque map bundles before the pass draws decals or copies depth for water', () => {
  const backend = new WebGPUBackend();
  const context = {}, bundle = {};
  const calls = [];
  backend.get(context).currentPass = { executeBundles: draws => calls.push(...draws) };
  backend.get(bundle).bundleGPU = 'opaque map';
  backend.addBundle(context, bundle);
  calls.push('decal', 'depth copy');
  assert.deepEqual(calls, ['opaque map', 'decal', 'depth copy']);
});

// Exercise Three's lazy shader graph without requesting an adapter. Only
// capability queries and shared bind-group interning normally need init().
function build(material, geometry = new PlaneGeometry()) {
  const renderer = new WebGPURenderer({ canvas: { width: 128, height: 128 } });
  renderer.hasFeature = renderer.hasCompatibility = () => false;
  renderer._bindings = { getSharedBindGroup: group => group };
  const builder = new WGSLNodeBuilder(new Mesh(geometry, material), renderer);
  builder.scene = new Scene();
  builder.camera = new PerspectiveCamera();
  builder.context.material = material;
  builder.lightsNode = lights([new DirectionalLight()]);
  return builder.build();
}

test('VPOST removes inactive render passes and reuses each graph across quality changes', () => {
  const camera = new PerspectiveCamera();
  const scene = pass(new Scene(), camera);
  const actors = pass(new Scene(), camera);
  const weapon = pass(new Scene(), new PerspectiveCamera());
  const post = createCS2VPost(scene.getTextureNode(), actors.getTextureNode(), undefined, weapon.getTextureNode());
  const scheduled = () => {
    const material = new NodeMaterial();
    material.fragmentNode = post.outputNode;
    return build(material).updateBeforeNodes;
  };
  const empty = post.outputNode;
  assert.equal(scheduled().length, 2); // Scene and bloom
  assert.equal(post.setActorsVisible(true), true);
  const full = scheduled();
  assert.equal(full.length, 4); // Scene, actors, halo and bloom
  assert.ok(full.includes(actors));
  assert.equal(post.setQuality('low'), true);
  assert.equal(post.setActorsVisible(false), false);
  assert.deepEqual(scheduled(), [scene]);
  assert.equal(post.setActorsVisible(false, true), true);
  assert.deepEqual(scheduled(), [scene, weapon]);
  assert.equal(post.setQuality('medium'), true);
  const armed = scheduled();
  assert.ok(armed.includes(weapon));
  assert.ok(!armed.includes(actors));
  assert.equal(armed.length, 3); // Scene, bloom, viewmodel
  assert.equal(post.setActorsVisible(false), true);
  assert.equal(post.setQuality('high'), false);
  assert.equal(post.outputNode, empty);
  post.dispose();
  scene.dispose();
  actors.dispose();
  weapon.dispose();
});

test('VPOST accepts tightly packed RGBA volumes without decoding or flipping display values', () => {
  const data = Uint8Array.from({ length: 4 ** 3 * 4 }, (_, i) => i);
  const lut = createColorLut(4, data.buffer);
  assert.deepEqual(lut.image, { width: 4, height: 4, depth: 4, data });
  assert.equal(lut.flipY, false);
  assert.equal(lut.colorSpace, NoColorSpace);
  assert.equal(lut.generateMipmaps, false);
  assert.equal(lut.minFilter, LinearFilter);
  assert.equal(lut.magFilter, LinearFilter);
  assert.throws(() => createColorLut(1, new ArrayBuffer(4)), RangeError);
  assert.throws(() => createColorLut(4, new ArrayBuffer(255)), RangeError);
  assert.throws(() => createColorLut(4, new ArrayBuffer(257)), RangeError);
  lut.dispose();
});

test('VPOST binds a late color LUT to the existing shader and resets it between maps', () => {
  const scene = pass(new Scene(), new PerspectiveCamera());
  const post = createCS2VPost(scene.getTextureNode(), scene.getTextureNode());
  const material = new NodeMaterial();
  material.fragmentNode = post.outputNode;
  const shader = build(material);
  const volume = shader.uniforms.fragment.find(u => u.value?.isData3DTexture);
  const params = shader.uniforms.fragment.find(u => u.type === 'vec2' && u.value.y === 0.5);
  const fallback = volume.value;
  assert.equal(fallback.minFilter, LinearFilter);
  assert.equal(params.value.x, 0);
  assert.ok(shader.fragmentShader.includes(`textureSampleLevel( ${volume.name},`));
  const lut = createColorLut(32, new ArrayBuffer(32 ** 3 * 4));
  post.setColorLut(lut);
  assert.equal(post.outputNode, material.fragmentNode);
  assert.equal(volume.value, lut);
  assert.deepEqual(params.value.toArray(), [31 / 32, 0.5 / 32]);
  post.setColorLut(undefined);
  assert.equal(volume.value, fallback);
  assert.equal(params.value.x, 0);
  post.dispose();
  lut.dispose();
  scene.dispose();
  material.dispose();
});

test('bloom uses pre-bias threshold, per-mip tint and normalized VPOST blend strengths', () => {
  const node = bloom(pass(new Scene(), new PerspectiveCamera()).getTextureNode());
  const strengths = new Vector4();
  const light = {
    exposure: 0.4, exposureParams: { bias_scale: 0.8 },
    bloom: {
      threshold: 1, threshold_width: 2, weights: [0.1, 0.1, 0.1, 0.1, 0.6],
      tints: Array(5).fill([1, 0.5, 0.25]),
      blend_mode: 1, add_strength: 0.25, screen_strength: 0.125, blur_strength: 0.5,
    },
  };
  configureMapBloom(node, strengths, light);
  assert.equal(node.threshold.value, 2);
  assert.equal(node.smoothWidth.value, 4);
  assert.equal(node.strength.value, 0.125);
  assert.deepEqual(strengths.toArray(), [0, 1, 0, 0]);
  assert.deepEqual(node.bloomTintColors[4].toArray(), [1, 0.5, 0.25]);
  light.bloom.blend_mode = null;
  configureMapBloom(node, strengths, light);
  assert.deepEqual(strengths.toArray(), [0.5, 0.25, 1, 0.5]);
  configureMapBloom(node, strengths);
  assert.equal(node.strength.value, 0);
  assert.deepEqual(strengths.toArray(), [0, 0, 0, 0]);
  node.dispose();
});

test('map draws share the changing smoke buffers and floor uniforms within each render pass', () => {
  const fx = new MapEffects();
  const cut = createDioramaCutUniforms();
  assert.equal(cut.uRoofCut.value, 0);
  assert.equal(cut.uRevealLower.value, 0);
  assert.equal(cut.uFocus.value.w, 0);
  for (const node of [fx.uSmokeCloud, fx.uSmokeMeta, fx.uSmokeCount, fx.uSun, cut.uFloorRange, cut.uFocus]) {
    assert.equal(node.groupNode, renderGroup);
  }
  assert.equal(fx.uDirectionTex.updateMatrix, false);
});

test('packed lighting stays separate from Three lightMap and detail UVs survive a quality cycle', () => {
  const scene = new Group();
  scene.userData.lightMap = 0;
  const atlas = new Texture();
  atlas.channel = 1;
  const effects = new MapEffects();
  const surface = {
    mode: 'base', layer: null, third: null, lightmap: true, generic: true,
    specular: [true, true], alpha: 'Cutout',
  };
  const material = createSource2MapMaterial(
    new MeshStandardMaterial({ map: new Texture(), alphaTest: 0.5 }), surface,
    [atlas], scene, { sunShadow: { min_roughness: 0.04 } },
    createDioramaCutUniforms(), effects, 3, 2,
  );
  assert.ok(material.maskShadowNode);
  assert.notEqual(material.maskNode, material.maskShadowNode);
  assert.equal(material.lightMap, null);
  assert.equal(material.s2LightMap, atlas);
  assert.equal(material.normalMap.magFilter, LinearFilter);
  assert.equal(effects.uDirectionTex.value.magFilter, LinearFilter);
  const geometry = new PlaneGeometry();
  for (const name of ['uv1', 'uv2', 'uv3']) geometry.setAttribute(name, geometry.getAttribute('uv').clone());
  geometry.setAttribute('color', new BufferAttribute(new Float32Array(16).fill(1), 4));
  const shader = build(material, geometry);
  const attributes = shader.getAttributesArray().map(a => a.name);
  for (const name of ['color', 'uv1', 'uv2', 'uv3']) assert.ok(attributes.includes(name), name);
  const version = material.version;
  attachSource2DetailMaps(material, Object.assign(new Texture(), { channel: 2 }), Object.assign(new Texture(), { channel: 3 }));
  detachSource2DetailMaps(material);
  assert.equal(material.normalMap.channel, 2);
  assert.equal(material.aoMap.channel, 3);
  assert.equal(material.version, version);
});

test('Ancient multiply and Mod2x use linear RGB with independent alpha blending', () => {
  const image = new Texture();
  image.colorSpace = SRGBColorSpace;
  for (const [alpha, dst] of [['Multiply', ZeroFactor], ['Mod2x', SrcColorFactor]]) {
    const mat = createSource2MapMaterial(
      new MeshStandardMaterial({ transparent: true, map: image }),
      { mode: 'base', layer: null, third: null, alpha, specular: [false, false] },
      [], new Group(), { sunShadow: { min_roughness: 0.04 } }, createDioramaCutUniforms(), new MapEffects(),
    );
    assert.equal(mat.blending, CustomBlending);
    assert.deepEqual([mat.blendSrc, mat.blendDst], [DstColorFactor, dst]);
    assert.deepEqual([mat.blendSrcAlpha, mat.blendDstAlpha], [OneFactor, OneMinusSrcAlphaFactor]);
    assert.equal(mat.map.colorSpace, NoColorSpace);
    assert.equal(image.colorSpace, SRGBColorSpace);
  }
});
