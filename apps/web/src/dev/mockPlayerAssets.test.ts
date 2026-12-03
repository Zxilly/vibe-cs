import { expect, it } from 'vitest';

import { readPlayerKit, readSkinnedModel } from '../data/playerAssetBinary';
import { handleCommand } from './mockBackend';
import { mockAgentModel, mockPlayerKit, mockWeaponModel } from './mockPlayerAssets';

it('serves a kit with every stance and gait of every class and the weapons of the mock replays', () => {
  const kit = readPlayerKit(mockPlayerKit());
  for (const poseClass of ['rifle', 'pistol', 'knife'] as const) {
    expect(kit.clips.filter((clip) => clip.poseClass === poseClass && clip.direction === null).map((clip) => clip.motion))
      .toEqual(['idle', 'idleCrouch', 'jump', 'jumpCrouch', 'turnLeft', 'turnRight', 'plant', 'defuse', 'flashed', 'death']);
    for (const motion of ['run', 'walk', 'crouch'] as const) {
      const gaits = kit.clips.filter((clip) => clip.poseClass === poseClass && clip.motion === motion);
      expect(gaits.map((clip) => clip.direction)).toEqual(['n', 'ne', 'e', 'se', 's', 'sw', 'w', 'nw']);
      for (const gait of gaits) {
        // A gait loops: its last frame repeats its first.
        const { frames, rotations } = gait.pose;
        const size = rotations.length / frames;
        expect(rotations.subarray(size * (frames - 1)))
          .toEqual(rotations.subarray(0, size));
        expect(gait.speed).toBeGreaterThan(0);
      }
    }
  }
  expect(kit.weapons.get(7)).toMatchObject({ poseClass: 'rifle', delta: 'ak' });
  expect(kit.weapons.get(45)).toMatchObject({ poseClass: 'knife', delta: 'grenade' });
  expect(kit.skeleton.bones).toContain('wpn');
});

it('serves box agents on the kit skeleton and a box weapon with its attachment', () => {
  const kit = readPlayerKit(mockPlayerKit());
  const tan = readSkinnedModel(mockAgentModel(5037), 'agent');
  const blue = readSkinnedModel(mockAgentModel(5036), 'agent');
  expect(tan.skeleton.bones).toEqual(kit.skeleton.bones);
  expect(tan.textures[0]!.mips[0]!.data.slice(0, 3)).not.toEqual(blue.textures[0]!.mips[0]!.data.slice(0, 3));
  // The feet stand at the origin.
  expect(Math.min(...tan.positions.filter((_, index) => index % 3 === 2))).toBe(0);
  const weapon = readSkinnedModel(mockWeaponModel(), 'weapon');
  expect(weapon.materials[0]!.metal).toBe('alpha');
  expect(weapon.attach).toHaveLength(16);
});

it('answers every player asset path of the bridge', async () => {
  const paths = ['/source-assets/player-kit', '/source-assets/agents/5036', '/source-assets/weapons/7', '/source-assets/weapons/7?kit=44&seed=1&wear=0.2'];
  const [kit, agent, ...weapons] = await Promise.all(paths.map((path) => handleCommand('desktop_binary', { path }) as Promise<ArrayBuffer>));
  expect(readPlayerKit(kit!).weapons.size).toBeGreaterThan(0);
  expect(readSkinnedModel(agent!, 'agent').attach).toBeNull();
  for (const weapon of weapons) expect(readSkinnedModel(weapon, 'weapon').attach).not.toBeNull();
});

it('serves the first-person role for agents and weapons with economy queries', async () => {
  const paths = ['/source-assets/agents/5036?role=firstperson&glove=5030', '/source-assets/weapons/7?role=firstperson&kit=44&seed=1&wear=0.2'];
  const [agent, weapon] = await Promise.all(paths.map((path) => handleCommand('desktop_binary', { path }) as Promise<ArrayBuffer>));
  expect(readSkinnedModel(agent!, 'agent', 'firstperson').rig).toBe(readPlayerKit(mockPlayerKit()).viewmodelSkeleton.path);
  expect(readSkinnedModel(weapon!, 'weapon', 'firstperson').attachments.has('shell_eject')).toBe(true);
});
