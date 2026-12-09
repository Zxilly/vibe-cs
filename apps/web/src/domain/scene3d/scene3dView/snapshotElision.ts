import type { NativeSceneFrameSnapshot } from '../nativeScene3d';
import { roundDecalHistory, type RoundDecalCursor } from './roundEvents';

interface DecalSendState {
  readonly revision: number;
  readonly events: NativeSceneFrameSnapshot['roundDecalEvents'];
  readonly cursor: RoundDecalCursor | undefined;
  acked: boolean;
}

interface SmokeFieldSendState {
  readonly curr: readonly number[] | null | undefined;
  readonly prev: readonly number[] | null | undefined;
  acked: boolean;
}

const ELIDED_DECALS = { roundDecalEvents: [] } as const;
const EMPTY_SMOKE_FIELD = [] as const;

/**
 * Tracks acknowledged round-decal lists and 32³ smoke voxel grids per viewport so unchanged
 * large payloads are elided from JSON IPC until their keyframe/revision actually advances.
 */
export interface SnapshotElisionTracker {
  readonly resetViewport: (viewportId: string) => void;
  readonly resetAll: () => void;
  readonly elideAndTrack: <T>(
    viewportId: string,
    snapshot: NativeSceneFrameSnapshot,
    dispatch: (payload: NativeSceneFrameSnapshot) => Promise<T>,
  ) => Promise<T>;
}

export function createSnapshotElisionTracker(): SnapshotElisionTracker {
  const sentDecalRevision = new Map<string, DecalSendState>();
  const sentSmokeFields = new Map<string, Map<string, SmokeFieldSendState>>();

  return {
    resetViewport: (viewportId) => {
      sentDecalRevision.delete(viewportId);
      sentSmokeFields.delete(viewportId);
    },
    resetAll: () => {
      sentDecalRevision.clear();
      sentSmokeFields.clear();
    },
    elideAndTrack: <T>(
      viewportId: string,
      snapshot: NativeSceneFrameSnapshot,
      dispatch: (payload: NativeSceneFrameSnapshot) => Promise<T>,
    ): Promise<T> => {
      const revision = snapshot.roundDecalRevision;
      const cursor = roundDecalHistory(snapshot);
      const events = cursor === undefined ? snapshot.roundDecalEvents : undefined;
      const prev = sentDecalRevision.get(viewportId);
      const sameList = prev !== undefined && prev.revision === revision
        && prev.cursor === cursor && prev.events === events;
      const elideDecals = revision !== undefined && sameList && prev.acked;
      const base = prev?.cursor;
      const append = prev?.acked === true && cursor !== undefined && base !== undefined
        && base.stream === cursor.stream && base.count < cursor.count;
      const decalFields: Partial<NativeSceneFrameSnapshot> | undefined = append ? {
        roundDecalAppend: cursor.events.slice(base.count, cursor.count),
        roundDecalBaseCount: base.count,
      } : elideDecals ? ELIDED_DECALS
        : cursor !== undefined ? { roundDecalEvents: cursor.fullPrefix }
        : undefined;

      let vpSmokeMap = sentSmokeFields.get(viewportId);
      const pendingSmokeAcks: Array<{ id: string; entry: SmokeFieldSendState }> = [];
      let utilitiesOut: NativeSceneFrameSnapshot['utilities'][number][] | undefined;
      if (snapshot.utilities.length > 0) {
        const activeSmokeIds = new Set<string>();
        for (const [index, util] of snapshot.utilities.entries()) {
          const utilId = util.id;
          const hasSmokeGrid =
            (util.smokeField !== null && util.smokeField !== undefined && util.smokeField.length > 0) ||
            (util.prevSmokeField !== null && util.prevSmokeField !== undefined && util.prevSmokeField.length > 0);
          if (utilId === null || utilId === undefined) continue;
          if (!hasSmokeGrid) {
            if (util.kind.toLowerCase().includes('smoke')) {
              // Null/null carries an acknowledged pair. An explicit empty field clears the cache.
              utilitiesOut ??= snapshot.utilities.slice();
              utilitiesOut[index] = { ...util, smokeField: EMPTY_SMOKE_FIELD };
            }
            continue;
          }
          activeSmokeIds.add(utilId);
          if (vpSmokeMap === undefined) {
            vpSmokeMap = new Map();
            sentSmokeFields.set(viewportId, vpSmokeMap);
          }
          const prevSmoke = vpSmokeMap.get(utilId);
          const sameSmoke =
            prevSmoke !== undefined &&
            prevSmoke.curr === util.smokeField &&
            prevSmoke.prev === util.prevSmokeField;
          if (sameSmoke && prevSmoke.acked) {
            utilitiesOut ??= snapshot.utilities.slice();
            utilitiesOut[index] = { ...util, smokeField: null, prevSmokeField: null };
            continue;
          }
          const entry = sameSmoke ? prevSmoke : { curr: util.smokeField, prev: util.prevSmokeField, acked: false };
          vpSmokeMap.set(utilId, entry);
          pendingSmokeAcks.push({ id: utilId, entry });
        }
        if (vpSmokeMap !== undefined) {
          for (const key of vpSmokeMap.keys()) {
            if (!activeSmokeIds.has(key)) vpSmokeMap.delete(key);
          }
        }
      } else if (vpSmokeMap !== undefined && vpSmokeMap.size > 0) {
        vpSmokeMap.clear();
      }

      const payloadSnapshot =
        decalFields !== undefined || utilitiesOut !== undefined
          ? {
            ...snapshot,
            ...decalFields,
            ...(utilitiesOut !== undefined ? { utilities: utilitiesOut } : {}),
          }
          : snapshot;

      const sent = dispatch(payloadSnapshot);
      if (revision !== undefined && !elideDecals && (cursor !== undefined || events !== undefined)) {
        const entry: DecalSendState = { revision, events, cursor, acked: false };
        sentDecalRevision.set(viewportId, entry);
        void sent.then(
          () => {
            if (sentDecalRevision.get(viewportId) === entry) entry.acked = true;
          },
          () => undefined,
        );
      } else if (!elideDecals) {
        sentDecalRevision.delete(viewportId);
      }
      if (pendingSmokeAcks.length > 0) {
        void sent.then(
          () => {
            const currentMap = sentSmokeFields.get(viewportId);
            if (currentMap === undefined) return;
            for (const { id, entry } of pendingSmokeAcks) {
              if (currentMap.get(id) === entry) entry.acked = true;
            }
          },
          () => undefined,
        );
      }
      return sent;
    },
  };
}
