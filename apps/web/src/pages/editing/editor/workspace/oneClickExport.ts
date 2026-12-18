import type { Project, ProjectChangeGroup, ProjectDeliveryGate } from '../../../../shared/desktop/dto';
import type { ActivityItem } from '../../../../shared/desktop/viewModels';
import type { ProjectExportDraft } from './workspaceHelpers';

/*
 * One-click export: when the only thing between the Timeline and a final
 * export is Demo footage that is missing or stale, the export confirmation
 * records exactly those clips through the existing recording job, then
 * continues the export against the Project Head the recording produced.
 */

/** What the export confirmation the human just approved still needs. */
export interface PendingOneClickExport {
  readonly projectId: string;
  /** Project Head revision the human confirmed the export against. */
  readonly baseRevision: number;
  readonly recordingJobId: string;
  readonly draft: ProjectExportDraft;
  readonly range: { readonly start: number; readonly end: number } | null;
}

export type ExportReadiness =
  | { readonly kind: 'ready' }
  /** Every blocker is a missing or stale Demo clip the recording job can produce. */
  | { readonly kind: 'record_first'; readonly clipIds: readonly string[] }
  | { readonly kind: 'blocked' };

/** Keep the same half-open intersections as the media renderer. */
export function deliveryForRange(
  project: Project,
  gate: ProjectDeliveryGate | null,
  range: PendingOneClickExport['range'],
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

export type PendingRecordingOutcome =
  | { readonly kind: 'waiting' }
  | { readonly kind: 'completed' }
  | { readonly kind: 'stopped'; readonly status: 'failed' | 'cancelled'; readonly error: string | null };

/** Only the recording job this confirmation started may continue the export. */
export function pendingRecordingOutcome(
  pending: PendingOneClickExport,
  executions: readonly ActivityItem[],
): PendingRecordingOutcome {
  const task = executions.find((item) => item.kind === 'recording' && item.job_id === pending.recordingJobId);
  if (task === undefined || task.attaching_takes) return { kind: 'waiting' };
  if (task.status === 'completed') return { kind: 'completed' };
  if (task.status === 'failed' || task.status === 'cancelled') {
    return { kind: 'stopped', status: task.status, error: task.error };
  }
  return { kind: 'waiting' };
}

export type ContinuationDecision =
  | { readonly kind: 'export'; readonly expectedRevision: number }
  | { readonly kind: 'not_ready'; readonly blockerCount: number }
  | { readonly kind: 'project_changed' }
  | { readonly kind: 'range_outside' };

/** Decides from a freshly read Head and gate; the backend re-checks the revision on export. */
export function continuationDecision(
  pending: PendingOneClickExport,
  project: Project,
  gate: ProjectDeliveryGate,
): ContinuationDecision {
  if (project.id !== pending.projectId || gate.project_id !== pending.projectId) return { kind: 'project_changed' };
  if (gate.revision !== project.revision || !deliveryForRange(project, gate, pending.range)?.ready) {
    return { kind: 'not_ready', blockerCount: gate.blockers.length };
  }
  if (pending.range !== null && pending.range.end > project.document.duration_seconds + 0.001) {
    return { kind: 'range_outside' };
  }
  return { kind: 'export', expectedRevision: project.revision };
}

/**
 * Recording attaches its Takes as System change groups authored by the
 * recording job, possibly in several commits while capture runs. The export
 * may only continue when the change history from the confirmed revision up to
 * the refreshed Head is exactly that chain; any human, Agent or other system
 * edit in between (or a gap in the listed history) would otherwise be exported
 * without the human having seen it.
 */
export function onlyRecordingAttachedSince(
  pending: PendingOneClickExport,
  groups: readonly ProjectChangeGroup[],
  headRevision: number,
): boolean {
  const since = groups
    .filter((group) => group.to_revision > pending.baseRevision && group.to_revision <= headRevision)
    .toSorted((left, right) => left.to_revision - right.to_revision);
  let revision = pending.baseRevision;
  for (const group of since) {
    if (group.from_revision !== revision) return false;
    if (group.author.kind !== 'system' || group.author.operation_id !== pending.recordingJobId) return false;
    revision = group.to_revision;
  }
  return revision === headRevision;
}
