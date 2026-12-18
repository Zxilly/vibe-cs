import { t } from '@lingui/core/macro';
import { useEffect, useMemo, useRef } from 'react';

import { dataErrorMessage } from '../../../../data/errors';
import { toast } from '../../../../design/feedback';
import {
  activeExportChain,
  exportChainsByRecordingJobId,
  type ExportRange,
} from './oneClickExport';
import type { WorkspaceQueries } from './useWorkspaceQueries';
import type { ProjectExportDraft } from './workspaceHelpers';

/**
 * Coordinates persisted one-click record -> export chains for the mounted Project.
 *
 * The backend owns automatic export continuation via `auto_export` on
 * `POST /api/projects/{project_id}/recording-plans/{id}/execute` and persists
 * the chain in SQLite (`GET/DELETE /api/projects/{id}/export-chains`).
 * This hook never invokes `exportProject` on recording completion, so restarts
 * recover pending chains cleanly and client + server never double-trigger export.
 */
export function useOneClickExport({
  queries,
  canonicalId,
  onOpenTasks,
}: {
  readonly queries: WorkspaceQueries;
  readonly canonicalId: string | null;
  readonly onOpenTasks: () => void;
}) {
  const observedChainIds = useRef(new Set<string>());
  const notifiedChainIds = useRef(new Set<string>());
  const cancelledByUserIds = useRef(new Set<string>());
  const latest = useRef({ onOpenTasks });
  useEffect(() => {
    latest.current = { onOpenTasks };
  });

  const chains = useMemo(
    () => (queries.exportChains.data ?? []).filter((chain) => chain.project_id === canonicalId),
    [queries.exportChains.data, canonicalId],
  );
  const pending = activeExportChain(chains, canonicalId);
  const chainsByRecordingJobId = useMemo(() => exportChainsByRecordingJobId(chains), [chains]);

  const start = async ({ projectId, revision, clipIds, draft, range }: {
    readonly projectId: string;
    readonly revision: number;
    readonly clipIds: readonly string[];
    readonly draft: ProjectExportDraft;
    readonly range: ExportRange;
  }) => {
    const job = await queries.startRecording.mutateAsync({
      projectId,
      expectedRevision: revision,
      clipIds: [...clipIds],
      autoExport: {
        encoder: draft.encoder,
        quality: draft.quality,
        ...(range === null ? {} : { rangeStartSeconds: range.start, rangeEndSeconds: range.end }),
      },
    });
    observedChainIds.current.add(job.job_id);
    void queries.exportChains.refetch();
    toast.success(t`录制已开始，完成后会自动导出`, {
      description: t`可在「作品任务」里查看进度或取消自动导出。`,
      action: { label: t`查看任务`, onAction: latest.current.onOpenTasks },
    });
  };

  const cancel = async (recordingJobId: string) => {
    try {
      cancelledByUserIds.current.add(recordingJobId);
      await queries.cancelExportChain.mutateAsync(recordingJobId);
      notifiedChainIds.current.add(recordingJobId);
      toast.info(t`已取消自动导出`, {
        description: t`当前录制任务会继续完成，结束后不再自动导出。`,
      });
    } catch (error) {
      cancelledByUserIds.current.delete(recordingJobId);
      toast.error(t`没能取消自动导出`, {
        description: dataErrorMessage(error) ?? undefined,
      });
    }
  };

  const { project, deliveryGate, projectTasks } = queries;
  useEffect(() => {
    for (const chain of chains) {
      if (chain.status === 'waiting_for_recording') {
        observedChainIds.current.add(chain.recording_job_id);
        continue;
      }
      if (!observedChainIds.current.has(chain.recording_job_id)
        || notifiedChainIds.current.has(chain.recording_job_id)) {
        continue;
      }
      notifiedChainIds.current.add(chain.recording_job_id);
      void Promise.all([
        project.refetch().then(() => deliveryGate.refetch({ cancelRefetch: true })),
        projectTasks.refetch(),
      ]);
      if (chain.status === 'export_started') {
        toast.success(t`录制完成，导出任务已启动`, {
          description: t`可在「作品任务」里查看进度，完成后可在成品文件中查看。`,
          action: { label: t`查看任务`, onAction: latest.current.onOpenTasks },
        });
      } else if (chain.status === 'failed') {
        toast.error(t`自动导出未启动`, {
          description: chain.error ?? undefined,
        });
      } else if (chain.status === 'cancelled' && !cancelledByUserIds.current.has(chain.recording_job_id)) {
        toast.info(t`自动导出已取消`, {
          description: chain.error ?? undefined,
        });
      }
    }
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- TanStack Query keeps each `refetch` stable; chains drives state transitions
  }, [chains, deliveryGate.refetch, project.refetch, projectTasks.refetch]);

  return {
    pending,
    chains,
    chainsByRecordingJobId,
    start,
    cancel,
  };
}
