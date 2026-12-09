import { expect, it, vi } from 'vitest';

import type { NativeCombatEvent, NativeSceneFrameSnapshot } from '../nativeScene3d';
import { attachRoundDecalHistory, queryRoundDecalHistory, type RoundDecalCache } from './roundEvents';
import { createSnapshotElisionTracker } from './snapshotElision';

function decalFixture() {
  const impact = (tick: number): NativeCombatEvent => ({ kind: 'impact', tick, start: [0, 0, 0], end: [1, 0, 0] });
  const events = [impact(10), impact(20), impact(30), impact(40)];
  const buckets = [{ roundKey: 0, events }, { roundKey: 1, events: [impact(60), impact(70)] }];
  const cache: RoundDecalCache = {};
  const snapshotAt = (tick: number, seekRevision = 0, roundIndex = 0) => {
    const cursor = queryRoundDecalHistory(buckets, roundIndex, tick, cache, seekRevision);
    const snapshot = attachRoundDecalHistory({
      tick, tickRate: 64, mode: 'free', selectedPlayerId: null, showPlayers: true, showUtilities: true,
      showBomb: true, cutaway: false, cameraAspectRatio: null, cameraPose: null, cameraPath: [], players: [],
      utilities: [], tracers: [], bomb: null, dynamicProps: [], roundDecalRevision: cursor.revision,
    }, cursor);
    return { snapshot, cursor };
  };
  return { events, buckets, snapshotAt };
}

it('keeps one bucket array and serializes only the newly visible events', async () => {
  const { events, snapshotAt } = decalFixture();
  const tracker = createSnapshotElisionTracker();
  const dispatch = vi.fn(async (payload: NativeSceneFrameSnapshot) => JSON.parse(JSON.stringify(payload)));
  const at10 = snapshotAt(10);
  const at15 = snapshotAt(15);
  expect(at15.cursor).toBe(at10.cursor);
  expect(at10.cursor.events).toBe(events);
  const send = (snapshot: NativeSceneFrameSnapshot) => tracker.elideAndTrack('viewport', snapshot, dispatch);
  expect(await send(at10.snapshot)).toMatchObject({ roundDecalEvents: [events[0]] });
  expect(await send(at15.snapshot)).toMatchObject({ roundDecalEvents: [] });
  const at30 = snapshotAt(30);
  expect(at30.cursor.events).toBe(events);
  expect(at30.cursor.count).toBe(3);
  const appended = await send(at30.snapshot);
  expect(appended.roundDecalAppend).toEqual(events.slice(1, 3));
  expect(appended.roundDecalBaseCount).toBe(1);
  expect(appended).not.toHaveProperty('roundDecalEvents');
  expect(await send(snapshotAt(0, 1).snapshot)).toMatchObject({ roundDecalEvents: [] });
});

it('appends from an acknowledged cursor and replaces history after seeks or round changes', async () => {
  const { events, buckets, snapshotAt } = decalFixture();
  const tracker = createSnapshotElisionTracker();
  const dispatch = vi.fn(async (payload: NativeSceneFrameSnapshot) => payload);
  const send = (snapshot: NativeSceneFrameSnapshot) => tracker.elideAndTrack('viewport', snapshot, dispatch);
  await send(snapshotAt(10).snapshot);

  const at30 = snapshotAt(30);
  const prefix = vi.spyOn(at30.cursor, 'fullPrefix', 'get');
  const appended = await send(at30.snapshot);
  expect(appended).toMatchObject({
    roundDecalAppend: events.slice(1, 3), roundDecalBaseCount: 1, roundDecalRevision: at30.cursor.revision,
  });
  expect(appended).not.toHaveProperty('roundDecalEvents');
  expect(prefix).not.toHaveBeenCalled();
  expect(await send(snapshotAt(31).snapshot)).toMatchObject({ roundDecalEvents: [] });
  expect(await send(snapshotAt(31, 1).snapshot)).toMatchObject({ roundDecalEvents: events.slice(0, 3) });
  expect(await send(snapshotAt(20, 1).snapshot)).toMatchObject({ roundDecalEvents: events.slice(0, 2) });
  expect(await send(snapshotAt(60, 1, 1).snapshot)).toMatchObject({ roundDecalEvents: [buckets[1]!.events[0]] });
});

it('sends a full prefix when a preceding payload has not been acknowledged or failed', async () => {
  const { events, snapshotAt } = decalFixture();
  const tracker = createSnapshotElisionTracker();
  const failed = tracker.elideAndTrack('viewport', snapshotAt(10).snapshot, async () => { throw Error('IPC failed'); });
  // Dispatch before the outstanding promise settles.
  const next = await tracker.elideAndTrack('viewport', snapshotAt(20).snapshot, async (payload) => payload);
  await expect(failed).rejects.toThrow('IPC failed');
  expect(next.roundDecalEvents).toEqual(events.slice(0, 2));
  expect(next).not.toHaveProperty('roundDecalAppend');

  await expect(tracker.elideAndTrack('viewport', snapshotAt(30).snapshot, async () => { throw Error('IPC failed'); }))
    .rejects.toThrow('IPC failed');
  const recovered = await tracker.elideAndTrack('viewport', snapshotAt(40).snapshot, async (payload) => payload);
  expect(recovered.roundDecalEvents).toEqual(events);
});

it('distinguishes an elided smoke pair from a field that has been removed', async () => {
  const { snapshotAt } = decalFixture();
  const tracker = createSnapshotElisionTracker();
  const smoke = { id: 'smoke-1', kind: 'smoke', position: [0, 0, 0] as const, radius: 144, alpha: 1, flying: false };
  const grid = [1, 2, 3, 4];
  const send = (smokeField: readonly number[] | null) => tracker.elideAndTrack('viewport', {
    ...snapshotAt(10).snapshot,
    utilities: [{ ...smoke, smokeField }],
  }, async (payload) => payload);

  expect((await send(grid)).utilities[0]?.smokeField).toBe(grid);
  expect((await send(grid)).utilities[0]?.smokeField).toBeNull();
  expect((await send(null)).utilities[0]?.smokeField).toEqual([]);
  expect((await send(grid)).utilities[0]?.smokeField).toBe(grid);
});
