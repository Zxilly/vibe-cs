import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { LoaderCircle, MonitorPlay } from 'lucide-react';

import { dataErrorMessage } from '../../data/errors';
import { useProjectCameraPreview } from '../../data/projects';
import { Button, cn } from '../../design/primitives';
import type { CameraIssueInterval } from '../../shared/desktop/dto';
import { cameraStyleLabel } from './cameraStyleLabel';

export function ClipCameraInspection({
  projectId,
  clipId,
  revision,
  sourceTimeSeconds,
  onSourceTimeChange,
  onFocusProgramMonitor,
}: {
  readonly projectId: string;
  readonly clipId: string;
  readonly revision: number;
  readonly sourceTimeSeconds?: number | undefined;
  readonly onSourceTimeChange: (seconds: number) => void;
  readonly onFocusProgramMonitor?: (() => void) | undefined;
}) {
  const query = useProjectCameraPreview(projectId, clipId, revision);
  const inspection = query.data?.inspection;
  const jumpToInterval = (seconds: number) => {
    onSourceTimeChange(seconds);
    onFocusProgramMonitor?.();
  };
  return (
    <section
      className="mt-3 border-t border-divider pt-3 text-base"
      aria-label={t`镜头检查`}
      aria-busy={query.isFetching}
      data-camera-inspection-surface="controls-only"
    >
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-xs font-semibold"><Trans>镜头检查</Trans></h3>
        <div className="flex items-center gap-1">
          {onFocusProgramMonitor === undefined ? null : (
            <Button
              size="xs"
              variant="ghost"
              className="gap-1"
              onClick={onFocusProgramMonitor}
              aria-label={t`在节目监视器查看`}
            >
              <MonitorPlay className="size-3.5" aria-hidden="true" />
              <Trans>节目监视器</Trans>
            </Button>
          )}
          <Button size="sm" variant="ghost" disabled={query.isFetching} onClick={() => void query.refetch()}>
            <Trans>重新检查</Trans>
          </Button>
        </div>
      </div>
      {query.isFetching && (
        <div role="status" className="mt-2 inline-flex items-center gap-1.5 rounded-full border border-divider bg-surface-chrome px-2.5 py-1 text-xs text-neutral-600">
          <LoaderCircle className="size-3.5 animate-spin text-accent" aria-hidden="true" />
          <Trans>正在检查镜头路径…</Trans>
        </div>
      )}
      {query.isError ? (
        <p role="alert" className="mt-2 text-fail-text">{dataErrorMessage(query.error) ?? t`镜头检查失败，请重试。`}</p>
      ) : query.data === undefined ? null : inspection == null ? (
        <p className="mt-2 text-xs text-neutral-600" data-camera-inspection-pov>
          <Trans>当前第一人称视角直接在节目监视器中实时预览，无需生成机位检查。</Trans>
        </p>
      ) : inspection.geometryUnavailable !== null ? (
        <div className="mt-2 text-warn-text">
          <p><Trans>未能检查地图遮挡。可在设置中准备地图后重试。</Trans></p>
          <details className="mt-1">
            <summary className="cursor-pointer"><Trans>查看原因</Trans></summary>
            <p className="mt-1 break-words">{inspection.geometryUnavailable}</p>
          </details>
        </div>
      ) : (
        <>
          <p className="mt-1.5 text-xs text-neutral-500">
            <Trans>实时 3D 预览由节目监视器统一渲染。</Trans>
          </p>
          {inspection.adjusted && (
            <p className="mt-2 text-accent-700">
              {inspection.requestedStyle === inspection.effectiveStyle
                ? t`已自动调整机位，录制会使用调整后的路径。`
                : t`为改善画面，录制将改用${cameraStyleLabel(inspection.effectiveStyle)}机位。`}
            </p>
          )}
          {inspection.issues.length === 0 ? (
            <p className="mt-2 text-neutral-700"><Trans>暂未发现镜头问题。</Trans></p>
          ) : (
            <>
              <p className="mt-2 text-warn-text"><Trans>仍有镜头问题，可调整录制视角或范围后重新检查。</Trans></p>
              <IssueList
                issues={inspection.issues.slice(0, 4)}
                sourceTimeSeconds={sourceTimeSeconds}
                onSelectIssue={jumpToInterval}
              />
              {inspection.issues.length > 4 && (
                <details className="mt-2">
                  <summary className="cursor-pointer text-neutral-600"><Trans>其余 {inspection.issues.length - 4} 段问题</Trans></summary>
                  <IssueList
                    issues={inspection.issues.slice(4)}
                    sourceTimeSeconds={sourceTimeSeconds}
                    onSelectIssue={jumpToInterval}
                  />
                </details>
              )}
              <p className="mt-1 text-neutral-500"><Trans>点击问题区间可在节目监视器定位，时间相对录制开始。</Trans></p>
            </>
          )}
          <p className="mt-2 text-neutral-500"><Trans>静态地图检查仅作参考提示。</Trans></p>
        </>
      )}
    </section>
  );
}

function IssueList({
  issues,
  sourceTimeSeconds,
  onSelectIssue,
}: {
  readonly issues: readonly CameraIssueInterval[];
  readonly sourceTimeSeconds: number | undefined;
  readonly onSelectIssue: (seconds: number) => void;
}) {
  return (
    <ul className="mt-2 space-y-1.5">
      {issues.map((issue) => {
        const active = sourceTimeSeconds !== undefined
          && sourceTimeSeconds >= issue.startSeconds - 0.05
          && sourceTimeSeconds <= issue.endSeconds + 0.05;
        const rangeLabel = t`${issue.startSeconds.toFixed(2)}–${issue.endSeconds.toFixed(2)} 秒`;
        const summary = issueLabel(issue);
        return (
          <li key={`${issue.kind}:${issue.startSeconds}`}>
            <Button
              variant="ghost"
              size="sm"
              className={cn(
                'h-auto w-full flex-col items-start gap-0.5 whitespace-normal rounded-md border px-2 py-1.5 text-left font-normal',
                active
                  ? 'border-accent bg-accent-100/60'
                  : 'border-divider bg-surface hover:not-disabled:border-accent-400 hover:not-disabled:bg-accent-100/30',
              )}
              aria-label={t`定位到镜头问题 ${rangeLabel} ${summary}`}
              aria-current={active ? 'time' : undefined}
              onClick={() => onSelectIssue(issue.startSeconds)}
            >
              <span className="block tabular-nums text-neutral-600">{rangeLabel}</span>
              <span className="text-warn-text">{summary}</span>
            </Button>
          </li>
        );
      })}
    </ul>
  );
}

function issueLabel(issue: CameraIssueInterval): string {
  switch (issue.kind) {
    case 'inside_solid': return t`镜头进入了墙体或地形`;
    case 'near_wall': return t`机位距离墙面不足 16 单位`;
    case 'surface_crossing': return t`机位路径穿过地图表面`;
    case 'target_occluded': return t`${Math.round(issue.affectedFraction * 100)}% 的头胸视线被遮挡`;
    case 'target_out_of_view': return t`目标不在画面内`;
    case 'target_unobserved': return t`缺少目标位置，无法检查`;
  }
}
