import type {
  PendingExportChain,
  Project,
  ProjectDeliveryGate,
} from '../../../../shared/desktop/dto';
import type { ProjectExportDraft } from './workspaceHelpers';

/*
 * One-click export: when the only thing between the Timeline and a final
 * export is Demo footage that is missing or stale, the export confirmation
 * passes `auto_export` to `POST /api/projects/{project_id}/recording-plans/{id}/execute`.
 * The backend persists a `PendingExportChain` and settles it automatically when
 * the recording finishes (including across desktop restarts).
 */

export type ExportRange = { readonly start: number; readonly end: number } | null;

export type ExportReadiness =
  | { readonly kind: 'ready' }
  /** Every blocker is a missing or stale Demo clip the recording job can produce. */
  | { readonly kind: 'record_first'; readonly clipIds: readonly string[] }
  | { readonly kind: 'blocked' };

/** Keep the same half-open intersections as the media renderer. */
export function deliveryForRange(
  project: Project,
  gate: ProjectDeliveryGate | null,
  range: ExportRange,
): ProjectDeliveryGate | null {
  if (range === null || !gate || !gate.blockers.length) return gate;
  const ids = new Set(project.document.tracks.flatMap((track) => track.clips
    .filter(({ placement }) => placement.start < range.end && placement.start + placement.duration > range.start)
    .map(({ id }) => id)));
  const blockers = gate.blockers.filter(({ clip_id }) => ids.has(clip_id));
  return { ...gate, blockers, ready: blockers.length === 0 };
}

export function exportReadiness(
  gate: ProjectDeliveryGate | null,
  recordableClipIds: readonly string[],
): ExportReadiness {
  if (gate === null) return { kind: 'blocked' };
  if (gate.ready) return { kind: 'ready' };
  if (gate.blockers.length > 0 && gate.blockers.every((blocker) => recordableClipIds.includes(blocker.clip_id))) {
    return { kind: 'record_first', clipIds: gate.blockers.map((blocker) => blocker.clip_id) };
  }
  return { kind: 'blocked' };
}

/** Returns the active persisted record -> export chain for this Project, if any. */
export function activeExportChain(
  chains: readonly PendingExportChain[] | undefined,
  projectId: string | null,
): PendingExportChain | null {
  if (projectId === null || chains === undefined) return null;
  return chains.find(
    (chain) => chain.project_id === projectId && chain.status === 'waiting_for_recording',
  ) ?? null;
}

/** Indexes persisted export chains by the recording job that owns them. */
export function exportChainsByRecordingJobId(
  chains: readonly PendingExportChain[] | undefined,
): ReadonlyMap<string, PendingExportChain> {
  return new Map((chains ?? []).map((chain) => [chain.recording_job_id, chain] as const));
}

/** Reconstructs an export dialog draft from a persisted export chain. */
export function exportDraftFromChain(chain: PendingExportChain): ProjectExportDraft {
  const encoder: ProjectExportDraft['encoder'] = chain.encoder === 'libopenh264' ? 'libopenh264' : 'auto';
  const hasRange = chain.range_start_seconds !== null
    && chain.range_start_seconds !== undefined
    && chain.range_end_seconds !== null
    && chain.range_end_seconds !== undefined;
  return {
    encoder,
    quality: chain.quality,
    sourceRange: hasRange ? 'in_out' : 'sequence',
  };
}
