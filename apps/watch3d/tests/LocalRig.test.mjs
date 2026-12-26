import assert from 'node:assert/strict';
import test from 'node:test';
import { Group, Vector3 } from 'three';
import { loadLocalRig, LocalRigError } from '../src/renderer/viewmodel/LocalRig.ts';

// One hand joint carrying a triangle. Each authored take translates that
// joint by a different number of centimetres over one second.
function fixture(names = ['Armature|idle', 'custom_shoot01', 'reload', 'Draw', 'lookat02'], edit = () => {}) {
  const bin = [], views = [], accessors = [];
  let offset = 0;
  function attribute(array, count, type, bounds) {
    const bytes = Buffer.from(array.buffer);
    const bufferView = views.push({ buffer: 0, byteLength: bytes.length, byteOffset: offset }) - 1;
    bin.push(bytes);
    offset += bytes.length;
    return accessors.push({ bufferView, type, count, componentType: array instanceof Uint8Array ? 5121 : 5126,
      ...bounds }) - 1;
  }
  const attributes = {
    POSITION: attribute(new Float32Array([0, 0, -.4, .01, 0, -.4, .01, .01, -.4]), 3, 'VEC3',
      { min: [0, 0, -.4], max: [.01, .01, -.4] }),
    JOINTS_0: attribute(new Uint8Array(12), 3, 'VEC4'),
    WEIGHTS_0: attribute(new Float32Array([1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]), 3, 'VEC4'),
  };
  const input = attribute(new Float32Array([0, 1]), 2, 'SCALAR', { min: [0], max: [1] });
  const animations = names.map((name, i) => ({
    name,
    samplers: [{ input, output: attribute(new Float32Array([0, 0, 0, .01 * (i + 1), 0, 0]), 2, 'VEC3') }],
    channels: [{ sampler: 0, target: { node: 0, path: 'translation' } }],
  }));
  const doc = {
    asset: { version: '2.0' }, scene: 0, scenes: [{ nodes: [0, 1] }],
    nodes: [{ name: 'Hand' }, { name: 'Sleeve', mesh: 0, skin: 0 }],
    skins: [{ joints: [0] }], meshes: [{ primitives: [{ attributes }] }],
    buffers: [{ byteLength: offset }], accessors, bufferViews: views, animations,
  };
  edit(doc);
  const json = Buffer.from(JSON.stringify(doc));
  const pad = Buffer.alloc((4 - json.length % 4) % 4, 32);
  const size = json.length + pad.length;
  return new File([
    new Uint32Array([0x46546c67, 2, 28 + size + offset, size, 0x4e4f534a]),
    json, pad, new Uint32Array([offset, 0x004e4942]), ...bin,
  ], 'sample.glb');
}

function x(rig, tick, weaponAction) {
  rig.pose({ tick: Math.floor(tick), tickRate: 64, matchTimeSec: tick / 64 }, { weaponAction });
  rig.model.updateMatrixWorld();
  const mesh = rig.model.getObjectByName('Sleeve');
  return mesh.applyBoneTransform(0, new Vector3(0, 0, -.4)).x;
}

const near = (actual, expected) => assert.ok(Math.abs(actual - expected) < 1e-6, actual + ' vs ' + expected);

test('a self-contained local GLB deforms real skin vertices on exact demo time', async () => {
  const rig = await loadLocalRig(fixture());
  assert.deepEqual(rig.clips, ['idle', 'fire', 'reload', 'draw', 'inspect']);
  near(x(rig, 96), .005);
  const shot = { kind: 'fire', startTick: 64 };
  near(x(rig, 96, shot), .01);
  near(x(rig, 96, { ...shot, startTick: 80 }), .005);
  near(x(rig, 128, shot), 0);
  near(x(rig, 96, { kind: 'draw', startTick: 64 }), .02);
  near(x(rig, 96, { kind: 'inspect', startTick: 64 }), .025);
  const reload = { kind: 'reload', startTick: 64, endTick: 192 };
  near(x(rig, 128, reload), .015);
  near(x(rig, 128, { ...reload, cancelTick: 96 }), 0);
  near(x(rig, 192, reload), 0);
  near(x(rig, 96.5, shot), .02 * 32.5 / 64);
  assert.equal(x(rig, 96, shot), x(rig, 96, shot));
  rig.dispose();
});

test('rig disposal detaches the model and releases skin palettes, meshes and materials exactly once', async () => {
  const rig = await loadLocalRig(fixture());
  const scene = new Group();
  scene.add(rig.model);
  const mesh = rig.model.getObjectByName('Sleeve');
  mesh.skeleton.computeBoneTexture();
  const resources = [mesh.geometry, mesh.material, mesh.skeleton.boneTexture];
  const released = resources.map(() => 0);
  resources.forEach((resource, index) => resource.addEventListener('dispose', () => { released[index]++; }));
  rig.dispose();
  rig.dispose();
  assert.equal(scene.children.length, 0);
  assert.equal(mesh.skeleton.boneTexture, null);
  assert.deepEqual(released, [1, 1, 1]);
});

test('custom take names map explicitly and a missing take falls back to idle', async () => {
  const rig = await loadLocalRig(fixture(['wait', 'reach']), { idle: 'wait', draw: 'reach' });
  assert.deepEqual(rig.clips, ['idle', 'draw']);
  near(x(rig, 96, { kind: 'draw', startTick: 64 }), .01);
  near(x(rig, 96, { kind: 'inspect', startTick: 64 }), .005);
  rig.dispose();
});

async function fails(file, code) {
  await assert.rejects(loadLocalRig(file), error => error instanceof LocalRigError && error.code === code);
}

test('refuse external resources before parsing the scene, including unused image URLs', async () => {
  for (const uri of ['https://example.invalid/texture', 'texture.png', 'blob:somewhere']) {
    await fails(fixture(['idle'], d => { d.images = [{ uri }]; }), 'external');
  }
  await fails(fixture(['idle'], d => { d.buffers[0].uri = 'data.bin'; }), 'external');
});

test('reject an oversized, malformed, animation-free or unskinned file with a specific reason', async () => {
  await fails({ size: 129 * 1024 * 1024 }, 'size');
  await fails(new File(['not GLB'], 'bad.glb'), 'format');
  await fails(fixture(['fire']), 'clips');
  await fails(fixture(['idle'], d => { delete d.nodes[1].skin; }), 'skin');
});
