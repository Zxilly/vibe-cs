import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { gzipSync } from 'node:zlib';
import {
  BufferAttribute, CustomBlending, DirectionalLight, Group, Mesh, MeshStandardMaterial, OneFactor,
  OneMinusSrcAlphaFactor, PerspectiveCamera, PlaneGeometry, Scene, Texture, WebGPURenderer, WGSLNodeBuilder,
} from 'three/webgpu';
import { lights } from 'three/tsl';
import { MapEffects } from '../src/renderer/MapEffects.ts';
import { decodeProfiles, loadProfiles } from '../src/renderer/surfaceProfiles.ts';
import { createDioramaCutUniforms } from '../src/renderer/shaders/dioramaCut.ts';
import { createSource2MapMaterial, infernoFinish } from '../src/renderer/shaders/source2Map.ts';

function surfaces() {
  const cut = createDioramaCutUniforms();
  const effects = new MapEffects();
  const scene = new Group();
  const textures = [new Texture()];
  return (name, glass = null, roughness = 1) => createSource2MapMaterial(
    new MeshStandardMaterial({ name, roughness, map: new Texture(), transparent: !!glass }),
    {
      mode: glass ? 'glass' : 'base', layer: glass ? 0 : null, third: null, glass,
      generic: name === 'csgo_lightmappedgeneric', specular: [true, true], alpha: glass ? 'Blend' : 'Opaque',
    },
    textures, scene, { sunShadow: { min_roughness: 0.04 } }, cut, effects,
  );
}

// Generate WGSL on the CPU. A material graph alone cannot tell us if Three
// re-sampled the normal map or inserted its own roughness adjustment.
function shader(material) {
  const geometry = new PlaneGeometry();
  geometry.setAttribute('_paint', new BufferAttribute(new Float32Array(16), 4));
  geometry.setAttribute('_vlight', new BufferAttribute(new Float32Array(16), 4));
  geometry.setAttribute('_layers', new BufferAttribute(new Float32Array(16), 4));
  geometry.setAttribute('color', new BufferAttribute(new Float32Array(16).fill(1), 4));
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

test('finish selection matches shipped Inferno materials and leaves all other maps alone', () => {
  const assets = new URL('../public/', import.meta.url);
  const read = path => JSON.parse(readFileSync(new URL(path, assets)));
  for (const { id, sceneRevision, glbUrl } of read('maps/manifest.json').maps) {
    const selected = {};
    for (const [material, m] of read(glbUrl.slice(1)).materials.entries()) {
      const base = m.pbrMetallicRoughness.baseColorTexture?.index;
      const finish = infernoFinish(id, sceneRevision, { material, base, layer: m.extras.layer });
      if (!finish) continue;
      (selected[finish] ??= []).push(material);
      if (finish === 'flowers') assert.equal(m.alphaMode, 'MASK');
      else if (finish === 'trim') assert.equal(m.alphaMode, 'BLEND');
      else {
        assert.equal(m.alphaMode, 'OPAQUE');
        assert.equal(m.extras.metalAlpha, false);
      }
    }
    assert.deepEqual(selected, id === 'de_inferno' ? {
      trim: [36], masonry: [56, 57, 58, 59, 234, 440], plaster: [74, 75, 76, 77, 78, 79],
      render: [80, 81], stucco: [89, 90], flowers: [401],
    } : {}, id);
  }
});

test('Inferno plaster, exposed mortar and petals only use the measured texture families', () => {
  const wall = { base: 108, layer: 109, material: 75 };
  const finish = slots => infernoFinish('de_inferno', 'ac9390a2', slots);
  assert.equal(finish(wall), 'plaster');
  assert.equal(finish({ ...wall, material: 81 }), 'render');
  assert.equal(finish({ base: 603, material: 401 }), 'flowers');
  assert.equal(finish({ ...wall, layer: 29 }), undefined);
  assert.equal(finish({ ...wall, material: 82 }), undefined);
  assert.equal(infernoFinish('de_mirage', 'ac9390a2', wall), undefined);
  assert.equal(infernoFinish('de_inferno', 'new', wall), undefined);

  const cut = createDioramaCutUniforms();
  const effects = new MapEffects();
  const make = kind => createSource2MapMaterial(
    new MeshStandardMaterial({ map: new Texture() }),
    { mode: 'paint', layer: 0, third: null, tones: [], vertexLight: true, alpha: 'Opaque', specular: [false, false] },
    [new Texture()], new Group(), { sunShadow: { min_roughness: .04 } }, cut, effects, 0, 0, kind,
  );
  const ordinary = make(undefined);
  const painted = make(finish(wall));
  assert.notEqual(painted.colorNode, ordinary.colorNode);
  assert.notEqual(painted.colorNode, make('render').colorNode);
  const fragment = shader(painted).fragmentShader;
  assert.match(fragment, /smoothstep\( 0\.625/);
  const plain = shader(ordinary).fragmentShader;
  assert.doesNotMatch(plain, /indirectSpecular = .*1\.75/);
  const taps = plain.match(/textureSample\(/g).length;
  for (const kind of ['plaster', 'masonry', 'trim', 'stucco']) {
    const code = shader(make(kind)).fragmentShader;
    assert.match(code, /indirectSpecular = .*1\.75.*normalLocal\.z/);
    assert.equal(code.match(/textureSample\(/g).length, taps);
  }
  const flowers = shader(make('flowers')).fragmentShader;
  assert.equal(flowers.match(/directDiffuse = \( directDiffuse \+/g).length, 2);
  assert.equal(flowers.match(/textureSample\(/g).length, taps);
});

test('Source 2 filters normal-map highlights with a single roughness assignment and no extra samples', () => {
  const create = surfaces();
  const filtered = shader(create('csgo_environment')).fragmentShader;
  const foliage = shader(create('csgo_foliage')).fragmentShader;
  const generic = shader(create('csgo_lightmappedgeneric')).fragmentShader;
  const constant = shader(create('csgo_environment', null, 0.75)).fragmentShader;
  assert.match(filtered, /dpdx\( normalView \)/);
  assert.match(filtered, /dpdy\( normalView \)/);
  assert.match(filtered, /Roughness = sqrt\(.*0\.12.*0\.06/);
  for (const other of [foliage, generic, constant]) {
    assert.doesNotMatch(other, /dpd[xy]\( normalView \)/);
    assert.equal(other.match(/textureSample\(/g).length, filtered.match(/textureSample\(/g).length);
  }
  for (const wgsl of [filtered, foliage, generic, constant]) {
    assert.match(wgsl, /Roughness\s*:\s*f32/);
    assert.equal(wgsl.match(/Roughness = /g).length, 1);
    assert.match(wgsl, /dpdx\( normalViewGeometry \)/);
    assert.match(wgsl, /0\.333/);
    assert.match(wgsl, /SpecularColorBlended = mix\(.*Metalness/);
    assert.match(wgsl, /DiffuseContribution = .*1\.0 - Metalness/);
  }
});

test('surface response packs bind only to the map revision and drop malformed rows', async () => {
  const plain = { slope: 1.15, ao: 0, tint: [.5, 0, 0, .3] };
  const bytes = gzipSync(JSON.stringify({ revision: 'abc', materials: [
    plain, null, { slope: 1, ao: 0, tint: [0] }, { slope: 1, ao: 0, layers: [{}], signed: true, amount: 1 },
    { ...plain, blend: { threshold: plain.tint, red: plain.tint, softness: 0 } },
  ] }));
  assert.deepEqual(await decodeProfiles(bytes, 'abc'), [plain, undefined, undefined, undefined, undefined]);
  await assert.rejects(decodeProfiles(bytes, 'def'), /Invalid map/);
});

test('VPK material masks, AO and both height models reuse the exported texture taps', () => {
  const band = { height: [.25, .5, .15, 0], mask: [.1, 0, .1, .8], range: [2, .5, .1, 0],
    levels: [0, 1, 1, 1], color: [1, 0, 1, 1], overlay: [1, 1, 1, 0], correct: null };
  const cut = createDioramaCutUniforms();
  const effects = new MapEffects();
  const make = (count, profile) => createSource2MapMaterial(
    new MeshStandardMaterial({ map: new Texture() }),
    { mode: count ? 'paint' : 'base', layer: count > 1 ? 0 : null, third: count > 2 ? 1 : null,
      tones: [], vertexLight: true, alpha: 'Opaque', specular: [false, false] },
    [new Texture(), new Texture()], new Group(), { sunShadow: { min_roughness: .04 } },
    cut, effects, 0, 0, undefined, profile,
  );
  const taps = mat => shader(mat).fragmentShader.match(/textureSample\(/g).length;
  for (const count of [1, 2, 3]) {
    const profile = { ao: 0, slope: 1.25, signed: false, amount: 1, layers: Array(count).fill(band) };
    const relief = make(count, profile);
    const signed = make(count, { ...profile, signed: true });
    assert.equal(relief.s2Slope, 1.25);
    assert.deepEqual(relief.s2Height0.toArray(), band.height);
    assert.notEqual(relief.colorNode, signed.colorNode);
    assert.equal(relief.colorNode, make(count, { ...profile, slope: 1.75 }).colorNode);
    assert.equal(taps(relief), taps(make(count)));
    assert.equal(taps(signed), taps(relief));
    if (count > 1) assert.match(shader(signed).fragmentShader, /0\.78/);
  }
  const masked = make(0, { tint: [.2, .3, 0, .5], ao: 0, slope: 1 });
  assert.equal(taps(masked), taps(make(0)));
  assert.notEqual(masked.colorNode, make(0).colorNode);
  const blend = make(2, { ao: 0, slope: 1, blend: { threshold: [.3, .4, 0, 0], red: [.9, 0, 0, 0],
    upper: true, softness: -1, border: { tint: [.5, .45, .4], offset: -.1, softness: .3, strength: .7 } } });
  assert.equal(taps(blend), taps(make(2)));
  assert.deepEqual(blend.s2Border.toArray(), [.5, .45, .4, .7]);
  assert.deepEqual(blend.s2Blend.toArray(), [-1, 1, -.1, .3]);
});

test('a stalled surface pack cannot block map loading after timeout', async t => {
  const stop = new AbortController();
  t.mock.method(AbortSignal, 'timeout', () => stop.signal);
  t.mock.method(globalThis, 'fetch', () => {
    queueMicrotask(() => stop.abort());
    return new Promise(() => {});
  });
  const rows = await loadProfiles('https://example.invalid/maps/scene.gltf', 'abc', new AbortController().signal);
  assert.deepEqual(rows, []);
});

test('glass shares a shader across authored opacity ranges and preserves reflection on clean panes', () => {
  const create = surfaces();
  const dusty = create('csgo_glass', [0.07, 0.452]);
  const clear = create('csgo_glass', [0, 0]);
  assert.equal(clear.opacityNode, dusty.opacityNode);
  assert.equal(clear.transparent, true);
  assert.equal(clear.depthWrite, false);
  assert.equal(clear.blending, CustomBlending);
  assert.deepEqual([clear.blendSrc, clear.blendDst], [OneFactor, OneMinusSrcAlphaFactor]);
  assert.deepEqual([clear.blendSrcAlpha, clear.blendDstAlpha], [OneFactor, OneMinusSrcAlphaFactor]);
  const { fragmentShader, uniforms, updateNodes } = shader(dusty);
  assert.match(fragmentShader, /Roughness\s*:\s*f32/);
  const low = uniforms.fragment.find(u => u.value === 0.07);
  const high = uniforms.fragment.find(u => u.value === 0.452);
  assert.ok(low && high);
  assert.match(fragmentShader, /mix\( 0\.04, 1\.0, pow\(/);
  assert.match(fragmentShader, /1\.0 - dot\(.*0\.2125, 0\.7154, 0\.0721/);
  assert.doesNotMatch(fragmentShader, /dpd[xy]\( normalView \)/);
  for (const node of updateNodes) {
    if (node.property === 's2GlassMin' || node.property === 's2GlassMax') {
      node.updateReference({ material: clear });
      node.update();
    }
  }
  assert.deepEqual([low.value, high.value], [0, 0]);
});
