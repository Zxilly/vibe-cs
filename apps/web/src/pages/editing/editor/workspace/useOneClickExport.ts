import { t } from '@lingui/core/macro';
import { useEffect, useRef, useState } from 'react';

import { dataErrorMessage } from '../../../../data/errors';
import { useTask } from '../../../../data/tasks';
import { toast } from '../../../../design/feedback';
import {
  continuationDecision,
  onlyRecordingAttachedSince,
  pendingRecordingOutcome,
  type PendingOneClickExport,
} from './oneClickExport';
import type { WorkspaceQueries } from './useWorkspaceQueries';
import type { ProjectExportDraft } from './workspaceHelpers';

/**
 * Owns the confirmed export that waits on its recording job. It lives with
 * the mounted workspace: it pauses while another Project is open, a
 * failed/cancelled recording drops it without exporting, and it never starts
 * a second recording.
 */
export function useOneClickExport({
  queries,
  canonicalId,
  onReopenExport,
  onOpenTasks,
}: {
  readonly queries: WorkspaceQueries;
  readonly canonicalId: string | null;
  readonly onReopenExport: (draft: ProjectExportDraft) => void;
  readonly onOpenTasks: () => void;
}) {
  const [pending, setPending] = useState<PendingOneClickExport | null>(null);
  const settledJobIds = useRef(new Set<string>());
  const readOnly = queries.agentChat.streaming || (queries.lease.data !== null && queries.lease.data !== undefined);
  const latest = useRef({ readOnly, onReopenExport });
  useEffect(() => {
    latest.current = { readOnly, onReopenExport };
  });

  const start = async ({ projectId, revision, clipIds, draft, range }: {
    readonly projectId: string;
    readonly revision: number;
    readonly clipIds: readonly string[];
    readonly draft: ProjectExportDraft;
    readonly range: PendingOneClickExport['range'];
  }) => {
    const job = await queries.startRecording.mutateAsync({ projectId, expectedRevision: revision, clipIds: [...clipIds] });
    setPending({ projectId, baseRevision: revision, recordingJobId: job.job_id, draft, range });
    toast.success(t`录制已开始，完成后会自动导出`, {
      description: t`可在「作品任务」里查看进度或取消录制。`,
      action: { label: t`查看任务`, onAction: onOpenTasks },
    });
  };

  // Another Project in this workspace never inherits a confirmation.
  const active = pending?.projectId === canonicalId ? pending : null;
  // Follow the started job by id; resetting the shared recording mutation must not lose it.
  const pendingTask = useTask('recording', active?.recordingJobId ?? null, { pollWhileActiveMs: 1_000 });
  const { project, deliveryGate, groups, exportProject } = queries;
  const taskError = pendingTask.error;
  const taskData = pendingTask.data;
  useEffect(() => {
    if (active === null) return;
    const outcome = taskError !== null
      ? { kind: 'stopped' as const, status: 'failed' as const, error: dataErrorMessage(taskError) }
      : pendingRecordingOutcome(active, taskData === undefined ? [] : [taskData]);
    if (outcome.kind === 'waiting' || settledJobIds.current.has(active.recordingJobId)) return;
    settledJobIds.current.add(active.recordingJobId);
    const intent = active;
    void (async () => {
      try {
        if (outcome.kind === 'stopped') {
          toast.error(outcome.status === 'cancelled' ? t`录制已取消，没有导出` : t`录制失败，没有导出`, {
            description: outcome.error ?? undefined,
          });
          return;
        }
        // Recording attaches Takes in a new revision: read the Head, then the gate for it.
        // A request already in flight can still return the penultimate Take.
        const head = await project.refetch({ cancelRefetch: true });
        const gate = await deliveryGate.refetch({ cancelRefetch: true });
        // History read after the Head covers every revision the Head reached.
        const history = await groups.refetch({ cancelRefetch: true });
        if (head.isError || gate.isError || history.isError
          || head.data === undefined || gate.data === undefined || history.data === undefined) {
          toast.error(t`录制完成，但没能读取最新作品，没有导出`);
          return;
        }
        if (latest.current.readOnly) {
          toast.info(t`录制完成。Agent 正在编辑，请在编辑结束后再导出`);
          return;
        }
        const decision = continuationDecision(intent, head.data, gate.data);
        if (decision.kind === 'project_changed') {
          toast.info(t`已切换作品，录制完成后没有自动导出`);
          return;
        }
        if (decision.kind === 'not_ready') {
          toast.error(t`录制完成，但仍有 ${decision.blockerCount} 个片段未就绪，没有导出`);
          return;
        }
        if (decision.kind === 'range_outside') {
          toast.error(t`录制完成，但导出范围已超出时间线，请重新确认导出`);
          latest.current.onReopenExport({ ...intent.draft, sourceRange: 'sequence' });
          return;
        }
        if (!onlyRecordingAttachedSince(intent, history.data, head.data.revision)) {
          toast.error(t`录制完成，但录制期间作品有其他修改，没有自动导出`, {
            description: t`请确认当前时间线后重新导出。`,
          });
          latest.current.onReopenExport(intent.draft);
          return;
        }
        await exportProject.mutateAsync({
          projectId: intent.projectId,
          expectedRevision: decision.expectedRevision,
          encoder: intent.draft.encoder,
          quality: intent.draft.quality,
          ...(intent.range === null ? {} : { rangeStartSeconds: intent.range.start, rangeEndSeconds: intent.range.end }),
        });
        toast.success(t`录制完成，导出任务已启动`, {
          description: t`可在「作品任务」里查看进度，完成后可在成品文件中查看。`,
        });
      } catch (error) {
        toast.error(t`录制完成，但没能开始导出`, { description: dataErrorMessage(error) ?? undefined });
        latest.current.onReopenExport(intent.draft);
      } finally {
        setPending((current) => current?.recordingJobId === intent.recordingJobId ? null : current);
      }
    })();
  }, [active, deliveryGate, exportProject, groups, project, taskData, taskError]);

  return { pending: active, start };
}
