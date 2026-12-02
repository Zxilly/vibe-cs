import { readFileSync } from 'node:fs';

import { describe, expect, it } from 'vitest';

import { readPlayerKit, readSkinnedModel } from './playerAssetBinary';

/* The golden artifacts the Rust encoders write (`crates/source-assets/tests/fixtures/README.md`). */
const fixture = (name: string) => () =>
  Uint8Array.from(readFileSync(new URL(`../../../../crates/source-assets/tests/fixtures/${name}`, import.meta.url))).buffer;
const kitBytes = fixture('player_kit.vpkt');
const agentBytes = fixture('player_agent.vskm');
const weaponBytes = fixture('player_weapon.vskm');

/** The artifact with its manifest edited; the binary section is untouched. */
function edited(source: ArrayBuffer, change: (value: any) => void): ArrayBuffer {
  const bytes = new Uint8Array(source);
  const length = new DataView(source).getUint32(8, true);
  const value = JSON.parse(new TextDecoder().decode(bytes.subarray(16, 16 + length))) as unknown;
  change(value);
  const text = JSON.stringify(value);
  const json = new TextEncoder().encode(text.padEnd(Math.ceil(text.length / 4) * 4, ' '));
  const output = new Uint8Array(bytes.length - length + json.length);
  output.set(bytes.subarray(0, 16));
  output.set(json, 16);
  output.set(bytes.subarray(16 + length), 16 + json.length);
  new DataView(output.buffer).setUint32(8, json.length, true);
  return output.buffer;
}

/** The artifact with one byte of its binary section, counted from the section's start, set. */
function patched(source: ArrayBuffer, offset: number, value: number): ArrayBuffer {
  const output = source.slice(0);
  const base = 16 + new DataView(output).getUint32(8, true);
  new Uint8Array(output)[base + offset] = value;
  return output;
}

describe('the player kit', () => {
  it('reads the skeleton, clips, deltas and weapons as views on the buffer', () => {
    const buffer = kitBytes();
    const kit = readPlayerKit(buffer);
    expect(kit.skeleton.bones).toEqual(['root_motion', 'pelvis', 'ball_L', 'ball_R', 'wpn']);
    expect(kit.skeleton.parents).toEqual([-1, 0, 1, 1, 1]);
    expect(kit.skeleton.bind.translations).toHaveLength(15);
    expect(kit.skeleton.bind.translations.buffer).toBe(buffer);
    expect(kit.clips.map((clip) => [clip.poseClass, clip.motion])).toEqual([
      ['rifle', 'idle'], ['rifle', 'idleCrouch'], ['pistol', 'idle'], ['pistol', 'idleCrouch'], ['knife', 'idle'], ['knife', 'idleCrouch'],
      ['rifle', 'run'],
    ]);
    const run = kit.clips[6]!;
    expect(run).toMatchObject({ name: 'run_n_rifle', direction: 'n', fps: 30 });
    expect(run.duration).toBeCloseTo(0.1);
    expect(run.speed).toBeCloseTo(60);
    expect(run.pose).toMatchObject({ frames: 4 });
    expect(run.pose.rotations).toHaveLength(4 * 5 * 4);
    expect(run.pose.scales).toHaveLength(4 * 5);
    expect(kit.clips[0]).toMatchObject({ direction: null, speed: null, pose: { frames: 1 } });
    expect([...kit.deltas.keys()]).toEqual(['ak']);
    expect(kit.deltas.get('ak')!.crouch.translations).toHaveLength(15);
    expect(kit.weapons.get(7)).toEqual({ item: 7, name: 'weapon_ak47', poseClass: 'rifle', delta: 'ak',
      fire: 'shoot_ak', reload: { stand: 'reload_ak', crouch: 'reload_crouch_ak' },
      model: 'weapons/models/ak47/weapon_rif_ak47.vmdl' });
    const fire = kit.actionClips.find((clip) => clip.name === 'shoot_ak')!;
    expect(fire).toMatchObject({ frames: 2, duration: 0.25, fps: 4, additive: true });
    expect(fire.pose.rotations.buffer).toBe(buffer);
    expect(kit.weapons.get(1)).toMatchObject({ poseClass: 'pistol', delta: null });
  });

  it.each<[string, (kit: any) => void]>([
    ['a stance with a direction', (kit) => { kit.clips[0].direction = 'n'; }],
    ['a gait without a speed', (kit) => { kit.clips[6].speed = null; }],
    ['a clip without frames', (kit) => { kit.clips[0].frames = 0; }],
    ['frames past the section', (kit) => { kit.clips[6].frames = 400; }],
    ['a negative duration', (kit) => { kit.clips[6].duration = -1; }],
    ['an unknown class', (kit) => { kit.clips[0].class = 'smg'; }],
    ['a delta twice', (kit) => { kit.deltas.push(kit.deltas[0]); }],
    ['an unknown action clip', (kit) => { kit.weapons[0].fire = 'missing'; }],
    ['a full pose referenced as recoil', (kit) => { kit.weapons[0].fire = 'reload_ak'; }],
    ['an additive pose referenced as a reload', (kit) => { kit.weapons[0].reload.stand = 'shoot_ak'; }],
    ['an unknown delta', (kit) => { kit.weapons[0].delta = 'm4'; }],
    ['an item past u16', (kit) => { kit.weapons[0].item = 65_536; }],
    ['a parent after its bone', (kit) => { kit.skeleton.parents[1] = 3; }],
    ['a parent missing', (kit) => { kit.skeleton.parents.pop(); }],
    ['an unaligned view', (kit) => { kit.skeleton.bind.rotations += 2; }],
    ['a member left out', (kit) => { delete kit.deltas; }],
  ])('rejects %s', (_, change) => {
    expect(() => readPlayerKit(edited(kitBytes(), change))).toThrow('玩家模型文件无效');
  });

  it('rejects a weapon class without both stances', () => {
    const kit = edited(kitBytes(), (value) => { value.clips = value.clips.filter((clip: any) => clip.name !== 'idle_crouch_pistol'); });
    expect(() => readPlayerKit(kit)).toThrow();
  });

  it('rejects every truncation, another kind and another version', () => {
    const whole = kitBytes();
    for (let length = 0; length < whole.byteLength; length += 97) expect(() => readPlayerKit(whole.slice(0, length))).toThrow();
    expect(() => readPlayerKit(agentBytes())).toThrow();
    const newer = whole.slice(0);
    new DataView(newer).setUint32(4, 3, true);
    expect(() => readPlayerKit(newer)).toThrow();
  });
});

describe('a skinned model', () => {
  it('reads the agent: skeleton, vertices, draws, materials and textures', () => {
    const buffer = agentBytes();
    const agent = readSkinnedModel(buffer, 'agent');
    expect(agent.skeleton.bones).toEqual(['weapon', 'weapon_offset']);
    expect(agent.inverseBinds).toHaveLength(32);
    expect(agent.vertexCount).toBe(8);
    expect([agent.positions.length, agent.normals.length, agent.uvs.length, agent.joints.length, agent.weights.length])
      .toEqual([24, 24, 16, 32, 32]);
    expect(agent.positions.buffer).toBe(buffer);
    expect(agent.indices).toBeInstanceOf(Uint16Array);
    expect(agent.indices).toHaveLength(12);
    expect(agent.draws).toEqual([{ first: 0, count: 6, material: 0 }, { first: 6, count: 6, material: 1 }]);
    expect(agent.materials).toEqual([
      { texture: 0, normal: null, normalRoughnessInBlue: false, roughnessMetalness: null, metalnessRange: [0, 0], metalnessTransitionBias: 2, occlusion: null,
        tint: [1, 0.5, 0.25], alpha: 'test', alphaCutoff: 0.25,
        additive: false, twoSided: true, metal: 'none', label: null },
      { texture: 1, normal: null, normalRoughnessInBlue: false, roughnessMetalness: null, metalnessRange: [0, 0], metalnessTransitionBias: 2, occlusion: null,
        tint: [1, 1, 1], alpha: 'opaque', alphaCutoff: 0.5,
        additive: false, twoSided: false, metal: 'alpha', label: null },
    ]);
    expect(agent.textures.map((texture) => [texture.encoding, texture.mips.map((mip) => mip.width)])).toEqual([['bc1', [4]], ['rgba8', [4, 2, 1]]]);
    expect(agent.attach).toBeNull();
  });

  it('reads the weapon with its attachment, and tells the two kinds apart', () => {
    const weapon = readSkinnedModel(weaponBytes(), 'weapon');
    expect(weapon.attach).toEqual([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, -0, -0, -1, 1]);
    expect(() => readSkinnedModel(weaponBytes(), 'agent')).toThrow('玩家模型文件无效');
    expect(() => readSkinnedModel(agentBytes(), 'weapon')).toThrow('玩家模型文件无效');
  });

  it('keeps weapon surface channels separate, including single-channel AO and packed glass roughness', () => {
    const bytes = edited(weaponBytes(), (model) => {
      const { width, height, offset } = model.textures[1].mips[0];
      const occlusion = model.textures.push({ encoding: 'r8', mips: [{ width, height, offset, length: width * height }] }) - 1;
      Object.assign(model.materials[0], { normal: 0, roughnessMetalness: 1, metalnessRange: [0.15, 0.9], occlusion });
      Object.assign(model.materials[1], { normal: 1, normalRoughnessInBlue: true, texture: 0, metal: 'alpha' });
    });
    const { materials, textures } = readSkinnedModel(bytes, 'weapon');
    expect(materials[0]).toMatchObject({ normal: 0, roughnessMetalness: 1, metalnessRange: [0.15, 0.9] });
    expect(textures[materials[0]!.occlusion!]!.encoding).toBe('r8');
    expect(materials[1]).toMatchObject({ normal: 1, normalRoughnessInBlue: true, roughnessMetalness: null, metal: 'alpha' });
  });

  it.each<[string, (model: any) => void]>([
    ['metalness over a compressed texture', (model) => { model.materials[1].texture = 0; }],
    ['a texture that is not there', (model) => { model.materials[0].texture = model.textures.length; }],
    ['an absent normal texture', (model) => { model.materials[0].normal = model.textures.length; }],
    ['an absent roughness/metalness texture', (model) => { model.materials[0].roughnessMetalness = model.textures.length; }],
    ['an incomplete metalness range', (model) => { model.materials[0].metalnessRange = [0]; }],
    ['metalness beyond one', (model) => { model.materials[0].metalnessRange = [0, 1.2]; }],
    ['a negative metalness transition exponent', (model) => { model.materials[0].metalnessTransitionBias = -1; }],
    ['an absent AO texture', (model) => { model.materials[0].occlusion = model.textures.length; }],
    ['a missing AO field', (model) => { delete model.materials[0].occlusion; }],
    ['a missing liquid normal with packed roughness', (model) => { model.materials[0].normalRoughnessInBlue = true; }],
    ['additive without blending', (model) => { model.materials[0].additive = true; }],
    ['a negative tint', (model) => { model.materials[0].tint[1] = -1; }],
    ['a cutoff past one', (model) => { model.materials[0].alphaCutoff = 1.5; }],
    ['a draw past the indices', (model) => { model.draws[1].count = 9; }],
    ['a draw off a triangle', (model) => { model.draws[1].first = 5; }],
    ['a draw of no material', (model) => { model.draws[0].material = 2; }],
    ['no draws', (model) => { model.draws = []; }],
    ['an index width of three', (model) => { model.indices.width = 3; }],
    ['indices off a triangle', (model) => { model.indices.count = 11; }],
    ['no vertices', (model) => { model.vertexCount = 0; }],
    ['a mask texture', (model) => { model.textures[0].encoding = 'r8'; }],
    ['a short mip', (model) => { model.textures[1].mips[0].length = 60; }],
  ])('rejects %s', (_, change) => {
    expect(() => readSkinnedModel(edited(agentBytes(), change), 'agent')).toThrow('玩家模型文件无效');
  });

  it('rejects a joint outside the skeleton and an index past the vertices', () => {
    const joints = 448;
    const indices = 512;
    expect(() => readSkinnedModel(patched(agentBytes(), joints, 2), 'agent')).toThrow();
    expect(() => readSkinnedModel(patched(agentBytes(), indices, 8), 'agent')).toThrow();
    expect(() => readSkinnedModel(patched(agentBytes(), joints, 1), 'agent')).not.toThrow();
  });
});
