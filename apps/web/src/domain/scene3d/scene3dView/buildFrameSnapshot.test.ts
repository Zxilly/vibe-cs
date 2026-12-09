import { expect, it } from 'vitest';

import { decodeReplayBinary } from '../../../data/replayBinary';
import { lookPaletteOffset, rewrite } from '../../../data/test/replayBinaryHelpers';
import { buildFrameSnapshot } from './buildFrameSnapshot';

it('passes the sampled CT defuse kit from ARPL to the native player snapshot', async () => {
  const inventory = Buffer.from(JSON.stringify({
    weapons: [{ item: 55, active: false, attributes: [], name: null }],
    glove: null,
    mesh_group_mask: null,
  }));
  const binary = rewrite((payload) => {
    const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
    const firstLook = lookPaletteOffset(payload) + 2;
    const firstInventory = firstLook + 6 + (payload[firstLook + 5] === 1 ? 12 : 0);
    const ctLook = firstInventory + 4 + view.getUint32(firstInventory, true);
    expect(payload[ctLook]).toBe(2);
    expect(payload[ctLook + 5]).toBe(0);
    const ctInventory = ctLook + 6;
    const end = ctInventory + 4 + view.getUint32(ctInventory, true);
    const length = Buffer.alloc(4);
    length.writeUInt32LE(inventory.length);
    return Buffer.concat([payload.subarray(0, ctInventory), length, inventory, payload.subarray(end)]);
  });
  const { frames, fidelity } = await decodeReplayBinary(binary);
  const snapshotAt = (tick: number) => buildFrameSnapshot({
    frames,
    tick,
    tickRate: fidelity.tick_rate,
    mode: 'free',
    bulletTraces: [],
    heDetonations: [],
    dynamicProps: undefined,
    replayEvents: undefined,
    rounds: undefined,
    droppedWeaponSchedules: [],
    breakableTransitions: [],
    bombTransitions: [],
    roundDecalBuckets: [],
    roundDecalCache: { roundKey: -2, count: -1, revision: 0, events: [], source: null },
    cameraSamples: null,
    cameraDiagnostics: null,
    cameraPath: [],
    cameraAspectRatio: null,
    selectedPlayerId: null,
    showPlayers: true,
    showUtilities: true,
    showBomb: true,
    cutaway: false,
  });

  const before = snapshotAt(15).players;
  expect(before).toMatchObject([
    { team: 'T', hasDefuser: false },
    { team: 'CT', hasDefuser: true },
  ]);
  expect(before[1]?.inventory).toEqual([]);
  expect(snapshotAt(16).players).toMatchObject([
    { team: 'T', hasDefuser: false },
    { team: 'CT', hasDefuser: false },
  ]);
});
