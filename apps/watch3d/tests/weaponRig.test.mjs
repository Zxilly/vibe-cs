import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import test from 'node:test';
import { Box3, BufferAttribute, BufferGeometry, Group, Mesh, MeshStandardMaterial, Quaternion, Vector3 } from 'three';
import { partition } from '../src/renderer/viewmodel/partition.ts';
import { weaponMicrotexture, WeaponRig } from '../src/renderer/viewmodel/weaponRig.ts';
import { disposeTree } from '../src/renderer/resources.ts';

const weapons = new URL('../public/actors/weapons/', import.meta.url);
const idle = { hideItem: false, bolt: 0, magazine: new Vector3(), magazineTilt: 0, butterfly: 0 };

// Read just the indexed primitives in the shipped GLBs. All have tightly
// packed floats and unsigned short indices. No DOM or texture loader needed.
function template(key) {
  const bytes = readFileSync(new URL(key + '.glb', weapons));
  const end = 20 + bytes.readUInt32LE(12);
  const gltf = JSON.parse(bytes.subarray(20, end).toString());
  const group = new Group();
  function attribute(id, size) {
    const a = gltf.accessors[id], view = gltf.bufferViews[a.bufferView];
    assert.equal(a.componentType, size === 1 ? 5123 : 5126);
    assert.equal(view.byteStride, undefined);
    const ArrayType = size === 1 ? Uint16Array : Float32Array;
    const start = bytes.byteOffset + end + 8 + view.byteOffset + (a.byteOffset ?? 0);
    return new BufferAttribute(new ArrayType(bytes.buffer, start, a.count * size), size);
  }
  for (const mesh of gltf.meshes) for (const { indices, attributes } of mesh.primitives) {
    const geo = new BufferGeometry().setIndex(attribute(indices, 1));
    geo.setAttribute('position', attribute(attributes.POSITION, 3));
    geo.setAttribute('normal', attribute(attributes.NORMAL, 3));
    geo.setAttribute('uv', attribute(attributes.TEXCOORD_0, 2));
    group.add(new Mesh(geo));
  }
  return group;
}

// Parts reuse the complete attribute buffers, so setFromObject would include
// vertices of hidden suppressors, the other pistol, and loose ammunition.
function bounds(group) {
  group.updateWorldMatrix(true, true);
  const box = new Box3(), v = new Vector3();
  group.traverseVisible(mesh => {
    if (!mesh.isMesh) return;
    const { index, attributes: { position } } = mesh.geometry;
    for (const i of index.array) box.expandByPoint(v.fromBufferAttribute(position, i).applyMatrix4(mesh.matrixWorld));
  });
  return box;
}

test('all 66 actor weapons fit a hand in metres and keep third-person primitives intact', () => {
  const files = readdirSync(weapons).filter(f => f.endsWith('.glb'));
  assert.equal(files.length, 66);
  const extents = { rifle: [.30, 1.40], pistol: [.17, .45], knife: [.14, .48], grenade: [.11, .39], bomb: [.25, .30] };
  for (const file of files) {
    const key = file.slice(0, -4);
    const source = template(key);
    const before = source.children.map(m => m.geometry.clone());
    const rig = new WeaponRig(key, source);
    const box = bounds(rig.model);
    assert.ok(box.containsPoint(new Vector3()), key + ' grip');
    const length = Math.max(...box.getSize(new Vector3()).toArray());
    const [min, max] = extents[rig.kind];
    assert.ok(length >= min && length <= max, key + ' length ' + length);
    if (rig.kind === 'rifle' || rig.kind === 'pistol') {
      assert.ok(rig.muzzle.y > .04 && rig.muzzle.z < -.14, key);
      assert.ok(Math.abs(box.min.z - rig.muzzle.z) < .001, key + ' muzzle');
    }

    const sourceCount = before.reduce((sum, geo) => sum + geo.index.count, 0);
    let count = 0;
    rig.model.traverse(node => {
      if (!node.isMesh) return;
      const original = source.children.find(m => m.material === node.material);
      assert.ok(original && original !== node, key);
      for (const name of ['position', 'normal', 'uv']) {
        assert.equal(node.geometry.attributes[name], original.geometry.attributes[name], key);
      }
      count += node.geometry.index.count;
    });
    if (key === 'elite' || key === 'knife_push') {
      assert.equal(count, sourceCount / 2, key + ' must contain one weapon per wrist');
      assert.ok(box.max.x - box.min.x < .05, key);
    } else if (key === 'revolver' || key === 'xm1014') {
      assert.ok(count < sourceCount && count > .85 * sourceCount, key + ' loose rounds');
    } else assert.equal(count, sourceCount, key);

    rig.pose({ ...idle, hideItem: true, bolt: .04, magazineTilt: .38, butterfly: .25 }, false);
    assert.equal(rig.model.visible, false);
    assert.equal(source.children.length, before.length);
    source.children.forEach((mesh, i) => {
      assert.equal(mesh.parent, source);
      assert.equal(mesh.visible, true);
      assert.deepEqual(mesh.geometry.index.array, before[i].index.array, key);
      for (const name in before[i].attributes) {
        assert.deepEqual(mesh.geometry.attributes[name].array, before[i].attributes[name].array, key);
      }
    });
  }
});

test('the close-up finish is shared by moving parts without changing actor or glass materials', t => {
  if (!('ImageBitmap' in globalThis)) {
    globalThis.ImageBitmap = class {};
    t.after(() => { delete globalThis.ImageBitmap; });
  }
  const source = template('ak47');
  const base = source.children[0].material = new MeshStandardMaterial({ roughness: .65 });
  const glass = source.children[1].material = new MeshStandardMaterial({ transparent: true });
  const finish = weaponMicrotexture();
  assert.ok(finish.generateMipmaps && finish.anisotropy > 1);
  assert.deepEqual(finish.image.data, weaponMicrotexture().image.data);
  const rig = new WeaponRig('ak47', source, finish);
  const surfaces = new Set();
  rig.model.traverse(node => { if (node.isMesh) surfaces.add(node.material); });
  assert.ok(surfaces.delete(glass));
  assert.equal(surfaces.size, 1);
  const [coating] = surfaces;
  assert.notEqual(coating, base);
  assert.equal(coating.roughnessMap, finish);
  assert.equal(coating.bumpMap, finish);
  assert.equal(base.bumpMap, null);
  assert.equal(base.roughnessMap, null);
  assert.equal(base.metalness, 0);
  const other = new WeaponRig('ak47', source, finish);
  let textures = 0, materials = 0;
  finish.addEventListener('dispose', () => textures++);
  coating.addEventListener('dispose', () => materials++);
  disposeTree(rig.model, other.model, source);
  assert.equal(textures, 1);
  assert.equal(materials, 1);
});

test('AK support grip lines up with the carrier knob through its full stroke', () => {
  const rig = new WeaponRig('ak47', template('ak47'));
  for (const travel of [0, .02, .067, .035, 0]) {
    rig.pose({ ...idle, bolt: travel }, true);
    const target = rig.boltTarget.clone();
    target.z += travel;
    const box = bounds(rig.bolt);
    assert.ok(box.containsPoint(target));
    assert.ok(box.max.x - target.x < .005);
    assert.ok(Math.abs(target.z + .223 - travel) < 1e-6);
  }
});

test('box magazines include enclosed parts and move with the grip, independently of the bolt', () => {
  // Real cartridge/follower islands inside the box, separate from the shell.
  const inserts = { ak47: [3492, 3639, 3719], m4a1: [9625, 9633, 9641], m4a1_silencer: [4693, 4794],
    usp_silencer: [3005, 3156], hkp2000: [3613], p250: [2714] };
  for (const key of [...Object.keys(inserts), 'awp', 'ssg08', 'glock', 'elite']) {
    const source = template(key);
    const parts = partition(key, source.children[0].geometry);
    for (const part of ['body', 'magazine', 'bolt']) assert.ok(parts.get(part)?.index.count > 600, key + ' ' + part);
    for (const i of inserts[key] ?? []) assert.ok(parts.get('magazine').index.array.includes(i), key + ' ' + i);
    const rig = new WeaponRig(key, source);
    const initial = [];
    rig.model.traverse(m => { if (m.isMesh) initial.push([m, bounds(m)]); });
    const magazine = new Vector3(-.055, -.31, .085);
    const bolt = new Vector3(0, 0, .045);
    rig.pose({ ...idle, magazine, bolt: bolt.z }, true);
    const deltas = initial.map(([m, b]) => bounds(m).min.sub(b.min));
    const moved = delta => initial.filter((_, i) => deltas[i].distanceTo(delta) < 1e-7);
    const boxes = moved(magazine);
    // AWP and Scout also roll the handle to clear the locking lugs.
    const slides = initial.filter((_, i) => Math.abs(deltas[i].z - bolt.z) < 1e-7);
    assert.equal(boxes.length, 1, key);
    assert.equal(slides.length, 1, key);
    assert.ok(boxes[0][1].distanceToPoint(rig.magazineGrip) < .02, key);
    assert.ok(bounds(slides[0][0]).distanceToPoint(rig.boltTarget.clone().add(bolt)) < .03, key);
    if (key === 'awp' || key === 'ssg08') assert.ok(slides[0][0].parent.rotation.z > .8);
    if (key === 'ak47') {
      const box = boxes[0][0];
      const grip = box.worldToLocal(rig.magazineGrip.clone().add(magazine));
      rig.pose({ ...idle, magazine, magazineTilt: .38 }, true);
      assert.ok(box.localToWorld(grip).distanceTo(rig.magazineGrip.clone().add(magazine)) < 1e-7);
    }
    rig.pose({ ...idle, bolt: bolt.z }, true, false);
    for (const [mesh, b] of initial) assert.ok(bounds(mesh).equals(b), key + ' inactive wrist');
  }
});

test('removing and refitting a suppressor also moves its muzzle to the exposed barrel', () => {
  for (const key of ['usp_silencer', 'm4a1_silencer']) {
    const rig = new WeaponRig(key, template(key));
    const fitted = bounds(rig.model);
    rig.pose(idle, false);
    const bare = bounds(rig.model);
    assert.ok(bare.min.z - fitted.min.z > .18, key);
    assert.ok(Math.abs(bare.min.z - rig.muzzle.z) < .001, key);
    rig.pose(idle, true);
    assert.ok(bounds(rig.model).equals(fitted));
    assert.ok(Math.abs(fitted.min.z - rig.muzzle.z) < .001);
  }
});

test('butterfly knife pivots its blade and free handle while the grip stays fixed', () => {
  const source = template('knife_butterfly');
  const parts = partition('knife_butterfly', source.children[0].geometry);
  const rig = new WeaponRig('knife_butterfly', source);
  const meshes = [];
  rig.model.traverse(m => { if (m.isMesh) meshes.push(m); });
  const fixed = new Quaternion(), turned = new Quaternion();
  for (const [name, angle] of [['blade', Math.PI / 2], ['handle', Math.PI], ['body', 0]]) {
    const indices = parts.get(name).index.array;
    const mesh = meshes.find(m => m.geometry.index.array[0] === indices[0]);
    rig.pose(idle, true);
    mesh.getWorldQuaternion(fixed);
    rig.pose({ ...idle, butterfly: .25 }, true);
    mesh.getWorldQuaternion(turned);
    assert.ok(Math.abs(fixed.angleTo(turned) - angle) < 1e-6, name);
  }
});
