import type { NativeSceneFrameSnapshot } from '../nativeScene3d';

interface DecalSendState {
  readonly revision: number;
  readonly events: unknown;
  acked: boolean;
}

interface SmokeFieldSendState {
  readonly curr: readonly number[] | null | undefined;
  readonly prev: readonly number[] | null | undefined;
  acked: boolean;
}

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
  let generation = 0;

  return {
    resetViewport: (viewportId) => {
      generation += 1;
      sentDecalRevision.delete(viewportId);
      sentSmokeFields.delete(viewportId);
    },
    resetAll: () => {
      generation += 1;
      sentDecalRevision.clear();
      sentSmokeFields.clear();
    },
    elideAndTrack: <T>(
      viewportId: string,
      snapshot: NativeSceneFrameSnapshot,
      dispatch: (payload: NativeSceneFrameSnapshot) => Promise<T>,
    ): Promise<T> => {
      const revision = snapshot.roundDecalRevision;
      const events = snapshot.roundDecalEvents;
      const hasEvents = (events?.length ?? 0) > 0;
      const prev = sentDecalRevision.get(viewportId);
      const sameList = prev !== undefined && prev.revision === revision && prev.events === events;
      const elideDecals = revision !== undefined && hasEvents && sameList && prev.acked;

      let vpSmokeMap = sentSmokeFields.get(viewportId);
      const pendingSmokeAcks: Array<{ id: string; entry: SmokeFieldSendState }> = [];
      let utilitiesOut = snapshot.utilities;
      let smokeElided = false;
      if (snapshot.utilities.length > 0) {
        const activeSmokeIds = new Set<string>();
        const mappedUtilities = snapshot.utilities.map((util) => {
          const utilId = util.id;
          const hasSmokeGrid =
            (util.smokeField !== null && util.smokeField !== undefined && util.smokeField.length > 0) ||
            (util.prevSmokeField !== null && util.prevSmokeField !== undefined && util.prevSmokeField.length > 0);
          if (!hasSmokeGrid || utilId === null || utilId === undefined) return util;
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
            smokeElided = true;
            return { ...util, smokeField: null, prevSmokeField: null };
          }
          if (!sameSmoke) {
            const entry: SmokeFieldSendState = { curr: util.smokeField, prev: util.prevSmokeField, acked: false };
            vpSmokeMap.set(utilId, entry);
            pendingSmokeAcks.push({ id: utilId, entry });
          }
          return util;
        });
        if (smokeElided) utilitiesOut = mappedUtilities;
        if (vpSmokeMap !== undefined) {
          for (const key of vpSmokeMap.keys()) {
            if (!activeSmokeIds.has(key)) vpSmokeMap.delete(key);
          }
        }
      } else if (vpSmokeMap !== undefined && vpSmokeMap.size > 0) {
        vpSmokeMap.clear();
      }

      const payloadSnapshot =
        elideDecals || smokeElided
          ? {
            ...snapshot,
            ...(elideDecals ? { roundDecalEvents: [] } : {}),
            ...(smokeElided ? { utilities: utilitiesOut } : {}),
          }
          : snapshot;

      const sent = dispatch(payloadSnapshot);
      const gen = generation;
      if (revision !== undefined && hasEvents && !elideDecals) {
        if (!sameList) {
          const entry: DecalSendState = { revision, events, acked: false };
          sentDecalRevision.set(viewportId, entry);
          void sent.then(
            () => {
              if (gen === generation && sentDecalRevision.get(viewportId) === entry) {
                entry.acked = true;
              }
            },
            () => undefined,
          );
        }
      } else if (hasEvents && !elideDecals) {
        sentDecalRevision.delete(viewportId);
      }
      if (pendingSmokeAcks.length > 0) {
        void sent.then(
          () => {
            if (gen !== generation) return;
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
