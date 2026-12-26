import test from 'node:test';
import assert from 'node:assert/strict';
import { Bone, BufferGeometry, Group, Matrix4, Skeleton, SkinnedMesh } from 'three/webgpu';
import { gloveLook, weaponLook } from '../src/renderer/viewmodel/lookKey.ts';
import { LookSlot } from '../src/renderer/viewmodel/appearance.ts';
import { AppearanceMesh } from '../src/renderer/viewmodel/appearanceMesh.ts';

test('the picked-up weapon and the current wearer have independent cache identities', () => {
  const p = { team: 'CT', weaponDefIndex: 7, paintKit: 282, paintSeed: 583, paintWear: .28, characterDefIndex: 5037,
    gloves: { defIndex: 5034, paintKit: 10063, seed: 587, wear: .139 },
    stickers: [{ id: 60, slot: 2, schemaSlot: 5, scale: 1, offsetX: -.025, offsetY: .04, rotation: 80, wear: .2 }] };
  const dropped = { ...p, team: 'T', characterDefIndex: 5036, gloves: undefined };
  assert.equal(weaponLook(p), weaponLook(dropped));
  assert.equal(gloveLook(dropped), undefined);
  assert.deepEqual(JSON.parse(gloveLook(p)), {kind:'gloves', item:5034, agent:5037, paint:{kit:10063, seed:587, wear:.139}});
  assert.deepEqual(JSON.parse(weaponLook(p)).stickers, p.stickers);
  assert.notEqual(weaponLook(p), weaponLook({ ...p, paintSeed: 130 }));
  assert.notEqual(weaponLook(p), weaponLook({ ...p, stickers: [] }));
  assert.equal(weaponLook({ weaponDefIndex: 7 }), undefined);
  const charm = { id: 37, stickerId: 1771, seed: 3, anchor: [1, 0, -2] };
  assert.deepEqual(JSON.parse(weaponLook({ weaponDefIndex: 7, charm })).charm, charm);
  assert.equal(JSON.parse(weaponLook({ ...p, paintKit: 0 })).paint, undefined);
});

function appearance(bytes = 100) {
  return { bytes, disposed: 0, attached: null,
    attach(root) { this.attached = root; return true; },
    detach() { this.attached = null; },
    dispose() { this.disposed++; } };
}

test('same gloves follow different GLBs without restarting a pending composite', async () => {
  const loads = [];
  const slot = new LookSlot('Arms', (key,signal) => {
    const req = Promise.withResolvers();
    loads.push({ ...req, key, signal });
    return req.promise;
  });
  const first = appearance(), next = appearance();
  slot.update('a', { model: 1 });
  slot.update('a');
  slot.update('a', { model: 2 });
  assert.equal(loads.length, 1);
  assert.equal(loads[0].signal.aborted, false);
  loads[0].resolve(first);
  await Promise.resolve();
  assert.equal(slot.update('a', { model: 2 }), true);
  assert.equal(first.attached, 2);
  assert.equal(slot.update('b', { model: 2 }), false);
  assert.equal(first.attached, null);
  slot.clear();
  assert.equal(loads[1].signal.aborted, true);
  loads[1].resolve(next);
  await Promise.resolve();
  assert.deepEqual([first.disposed,next.disposed], [1,1]);
});

test('weapon cache keeps the two most recent appearances within a 192 MiB budget', async () => {
  const loaded = [];
  const slot = new LookSlot('Weapon', async key => {
    loaded.push(key);
    return appearance(key === 'large' ? 192 * 1024 * 1024 : 10);
  });
  for (const key of ['a','b','a','c','a','large','a']) {
    slot.update(key, { model: key });
    await Promise.resolve();
  }
  assert.deepEqual(loaded, ['a','b','c','large','a']);
  slot.clear();
});

test('preparing a future appearance keeps the active body and reuses the in-flight bake', async () => {
  const gun = appearance(), knife = appearance(), wait = Promise.withResolvers();
  let requests = 0;
  const slot = new LookSlot('Weapon', key => {
    requests++;
    return key === 'gun' ? Promise.resolve(gun) : wait.promise;
  });
  slot.update('gun');
  await Promise.resolve();
  slot.update('gun', { model: 1 });
  slot.prepare('knife');
  assert.equal(gun.attached, 1);
  slot.update('knife', { model: 2 });
  assert.equal(gun.attached, null);
  wait.resolve(knife);
  await Promise.resolve();
  assert.ok(slot.update('knife', { model: 2 }));
  assert.equal(knife.attached, 2);
  assert.equal(requests, 2);
  slot.clear();
});

test('large future skins stay compressed until the selected receiver changes', async () => {
  const look = appearance(110 * 1024 * 1024);
  const waiting = Promise.withResolvers();
  let fits;
  const slot = new LookSlot('Weapon', (key, _, canDecode) => {
    if (key === 'a') return Promise.resolve(look);
    fits = canDecode;
    return waiting.promise;
  });
  slot.update('a');
  await Promise.resolve();
  slot.prepare('b');
  assert.equal(fits(look.bytes), false);
  assert.equal(fits(30 * 1024 * 1024), true);
  slot.update('b');
  assert.equal(fits(look.bytes), true);
  waiting.resolve(appearance(look.bytes));
  await Promise.resolve();
  assert.equal(look.disposed, 1);
  slot.clear();
});

function fixture(charm = null) {
  const header = JSON.stringify({
    vertices:3, indices:3, bones:charm ? ['grip', 'vibe_charm_swing'] : ['ignored', 'grip'], charm, tangents:false,
    draws:[{first_index:0,index_count:3,material:0}],
    materials:[{color:[1,1],normal:[1,1],orm:[1,1],tint:[1,1,1],opacity:1,cutoff:0,metal:0,
      metalFromAlpha:true,transparent:false,twoSided:false}],
  });
  const size = (header.length + 3) & ~3;
  const packet = new ArrayBuffer(4 + size + 40 * 3 + 12 + 12);
  new DataView(packet).setUint32(0,size,true);
  new Uint8Array(packet,4,size).set(new TextEncoder().encode(header.padEnd(size)));
  const joints = 4 + size + 32 * 3;
  new Uint8Array(packet,joints,12).set([1,0,0,0,1,0,0,0,1,0,0,0]);
  new Uint8Array(packet,joints+12,12).set([255,0,0,0,255,0,0,0,255,0,0,0]);
  new Uint32Array(packet,joints+24,3).set([0,1,2]);
  return packet;
}

function animatedRig(name) {
  const root = new Group(), base = new SkinnedMesh(new BufferGeometry()), bone = new Bone();
  base.name = 'Weapon';
  bone.name = name;
  base.bind(new Skeleton([bone]), new Matrix4());
  root.add(base);
  return { root, base, bone };
}

test('a cached charm binds to the receiver even when the receiver has no weighted vertices', () => {
  const mount = { index: 1, parent: 0, bind: { translation: [3, 1, -2], rotation: [0, 0, 0, 1], scale: 1 } };
  const look = new AppearanceMesh(fixture(mount));
  const first = animatedRig('wpn_grip'), next = animatedRig('wpn_grip');
  assert.ok(look.attach(first.root, 'Weapon'));
  const pivot = look.charm.bone;
  assert.equal(pivot.parent, first.bone);
  assert.equal(look.mesh.skeleton.bones[1], pivot);
  assert.deepEqual(pivot.position.toArray(), mount.bind.translation);
  assert.ok(look.attach(next.root, 'Weapon'));
  assert.equal(pivot.parent, null);
  assert.equal(look.charm.bone.parent, next.bone);
  look.dispose();
  assert.equal(next.bone.children.length, 0);
  assert.throws(() => new AppearanceMesh(fixture({ ...mount, parent: 1 })), /Invalid charm mount/);
});

test('a legacy body binds only to compatible GLB joints and owns its own resources', () => {
  const look = new AppearanceMesh(fixture());
  const a = animatedRig('wpn_grip'), b = animatedRig('wpn_grip'), c = animatedRig('wpn_other');
  assert.equal(look.attach(a.root, 'Weapon'), true);
  assert.equal(a.base.visible, false);
  assert.equal(look.mesh.skeleton.bones[1], a.bone);
  assert.equal(look.attach(c.root, 'Weapon'), false);
  assert.ok(a.base.visible && c.base.visible);
  assert.equal(look.attach(b.root, 'Weapon'), true);
  assert.equal(look.mesh.skeleton.bones[1], b.bone);
  const m = look.mesh.material[0];
  assert.ok(m.metalnessNode);
  assert.equal(m.map.colorSpace, 'srgb');
  assert.equal(m.normalMap.colorSpace, '');
  let released = 0;
  for (const resource of [look.mesh.geometry, m, m.map, m.normalMap, m.aoMap]) {
    resource.addEventListener('dispose', () => released++);
  }
  look.dispose();
  assert.ok(b.base.visible);
  assert.equal(b.base.skeleton.bones[0], b.bone);
  assert.equal(released, 5);
  assert.throws(() => new AppearanceMesh(fixture().slice(0,-1)));
});
