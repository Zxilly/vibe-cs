import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import {
  CheckCircle2,
  CircleAlert,
  Download,
  LoaderCircle,
  MonitorPlay,
  MoreHorizontal,
  Sparkles,
} from 'lucide-react';

import { dataErrorMessage } from '../../../../data/errors';
import { toast } from '../../../../design/feedback';
import { OverflowMenu } from '../../../../design/layout';
import { Button, Seg } from '../../../../design/primitives';
import type { ProjectEditingLens, ProjectWorkspacePanel } from '../../../../domain/editing/projectWorkspaceLayout';
import { ProjectWorkspaceLayoutMenu } from '../../../../domain/editing/ProjectWorkspaceManager';
import type { TimelineInterchangeFormat } from '../../../../domain/editing/timelineInterchange';
import type { PendingExportChain, Project, ProjectDeliveryBlocker, ProjectDeliveryGate, TimelineClip } from '../../../../shared/desktop/dto';
import type { ActivityItem } from '../../../../shared/desktop/viewModels';
import type { ExportReadiness } from './oneClickExport';

export interface ProjectWorkspaceHeaderProps {
  readonly current: Project;
  readonly lens: ProjectEditingLens;
  readonly onChangeLens: (lens: ProjectEditingLens) => void;
  readonly agentStreaming: boolean;
  readonly deliveryGatePending: boolean;
  readonly deliveryGateError: unknown;
  readonly currentDeliveryGate: ProjectDeliveryGate | null;
  readonly timelineEmpty: boolean;
  readonly blockedClips: readonly TimelineClip[];
  readonly deliveryBlockers: readonly ProjectDeliveryBlocker[];
  /** `record_first`: every blocker is a Demo clip the export records, so the Timeline previews it live. */
  readonly exportReadiness: ExportReadiness['kind'];
  readonly exportDisabledReason: string | undefined;
  readonly activeExecutions: readonly ActivityItem[];
  readonly pendingExportChain?: PendingExportChain | null;
  readonly panelLabels: Readonly<Record<ProjectWorkspacePanel, string>>;
  readonly nativeShellAvailable: boolean;
  readonly deletePending: boolean;
  readonly onBack: () => void;
  readonly onOpenRename: () => void;
  readonly onLocateBlockedClips: () => void;
  readonly onShowAgentPanel: () => void;
  readonly onOpenTasks: () => void;
  readonly onOpenOutputs: () => void;
  readonly onImportInterchange: () => Promise<void>;
  readonly onExportInterchange: (format: TimelineInterchangeFormat) => Promise<void>;
  readonly onOpenDeleteProject: () => void;
  readonly onOpenExportConfirm: () => void;
}

export function ProjectWorkspaceHeader({
  current,
  lens,
  onChangeLens,
  agentStreaming,
  deliveryGatePending,
  deliveryGateError,
  currentDeliveryGate,
  timelineEmpty,
  blockedClips,
  deliveryBlockers,
  exportReadiness,
  exportDisabledReason,
  activeExecutions,
  pendingExportChain = null,
  panelLabels,
  nativeShellAvailable,
  deletePending,
  onBack,
  onOpenRename,
  onLocateBlockedClips,
  onShowAgentPanel,
  onOpenTasks,
  onOpenOutputs,
  onImportInterchange,
  onExportInterchange,
  onOpenDeleteProject,
  onOpenExportConfirm,
}: ProjectWorkspaceHeaderProps) {
  const simpleMode = lens === 'quick';
  return (
    <header
      data-studio-topbar
      data-editing-lens={lens}
      className="pointer-events-none flex h-full min-w-0 flex-1 items-center gap-2 pl-2.5 pr-2 lg:gap-3 [&_[data-window-no-drag]]:pointer-events-auto [&_button]:pointer-events-auto"
    >
      <div className="flex min-w-0 flex-1 items-center gap-2 lg:gap-2.5">
        <Button
          size="sm"
          variant="ghost"
          type="button"
          data-window-no-drag
          title={t`返回作品列表`}
          className="h-8 flex-none gap-2 rounded-md px-1.5 text-text hover:not-disabled:bg-action-hover"
          onClick={onBack}
        >
          <img src="/favicon.svg" alt="" aria-hidden="true" className="size-6 flex-none" />
          <span className="text-md font-semibold leading-none max-sm:sr-only">Vibe CS</span>
        </Button>
        <span className="h-4 w-px flex-none bg-neutral-400" aria-hidden="true" />
        <h1 title={current.name} className="min-w-0 shrink truncate text-md font-semibold leading-5">
          <Button
            variant="ghost"
            size="xs"
            data-window-no-drag
            title={t`点击重命名作品`}
            className="h-auto max-w-full justify-start truncate rounded-sm border-0 px-1 py-0.5 text-left text-md font-semibold leading-5 text-text hover:not-disabled:bg-action-hover active:not-disabled:bg-action-pressed disabled:no-underline"
            onClick={onOpenRename}
          >
            <span className="truncate">{current.name}</span>
          </Button>
        </h1>
        <div className="flex flex-none items-center gap-1.5 text-xs tabular-nums">
          {simpleMode ? null : (
            <span className="whitespace-nowrap rounded-sm border border-divider/80 bg-surface-chrome px-1.5 py-0.5 font-medium leading-4 text-neutral-600 max-xl:sr-only">
              <Trans>第 {current.revision} 版</Trans>
            </span>
          )}
          {deliveryGatePending ? (
            <span className="inline-flex items-center gap-1 whitespace-nowrap rounded-sm border border-divider/80 bg-surface-chrome px-2 py-0.5 leading-4 text-neutral-600">
              <LoaderCircle className="size-3.5 flex-none animate-spin" strokeWidth={1.6} aria-hidden="true" />
              <span><Trans>检查素材</Trans></span>
            </span>
          ) : deliveryGateError !== null ? (
            <span className="inline-flex items-center whitespace-nowrap rounded-sm border border-warn-border bg-warn-surface px-2 py-0.5 font-medium leading-4 text-warn-text">
              <Trans>素材状态暂时不可用</Trans>
            </span>
          ) : currentDeliveryGate?.ready === true ? (
            <span className="inline-flex items-center gap-1 whitespace-nowrap rounded-sm border border-ok-border bg-ok-surface px-2 py-0.5 font-medium leading-4 text-ok-text">
              <CheckCircle2 className="size-3.5 flex-none" strokeWidth={1.75} aria-hidden="true" />
              <span><Trans>素材就绪</Trans></span>
            </span>
          ) : timelineEmpty ? (
            <span className="inline-flex items-center gap-1 whitespace-nowrap rounded-sm border border-divider/80 bg-surface-chrome px-2 py-0.5 leading-4 text-neutral-600">
              <CircleAlert className="size-3.5 flex-none" strokeWidth={1.6} aria-hidden="true" />
              <span><Trans>时间线还没有片段</Trans></span>
            </span>
          ) : exportReadiness === 'record_first' ? (
            <span
              data-live-demo-preview
              title={t`编辑时使用 3D 预演，导出时自动录制`}
              className="inline-flex items-center gap-1 whitespace-nowrap rounded-sm border border-divider/80 bg-surface-chrome px-2 py-0.5 leading-4 text-neutral-600"
            >
              <MonitorPlay className="size-3.5 flex-none" strokeWidth={1.6} aria-hidden="true" />
              <span className="tabular-nums"><Trans>{deliveryBlockers.length} 个 Demo 镜头</Trans></span>
            </span>
          ) : blockedClips.length > 0 ? (
            <Button
              size="xs"
              variant="ghost"
              type="button"
              data-window-no-drag
              title={t`定位未就绪片段`}
              aria-label={t`定位 ${blockedClips.length} 个未就绪片段`}
              className="h-6 gap-1 rounded-sm border border-warn-border bg-warn-surface px-2 text-xs font-medium leading-4 text-warn-text hover:not-disabled:bg-warn-border/25 active:not-disabled:bg-warn-border/40"
              onClick={onLocateBlockedClips}
            >
              <CircleAlert className="size-3.5 flex-none" strokeWidth={1.75} aria-hidden="true" />
              <span className="tabular-nums"><Trans>{deliveryBlockers.length} 个素材未就绪</Trans></span>
            </Button>
          ) : (
            <span className="inline-flex items-center gap-1 whitespace-nowrap rounded-sm border border-warn-border bg-warn-surface px-2 py-0.5 font-medium leading-4 text-warn-text">
              <CircleAlert className="size-3.5 flex-none" strokeWidth={1.75} aria-hidden="true" />
              <span className="tabular-nums"><Trans>{deliveryBlockers.length} 个素材未就绪</Trans></span>
            </span>
          )}
          {agentStreaming ? (
            <Button
              size="xs"
              variant="ghost"
              type="button"
              data-window-no-drag
              title={t`查看 Agent 进度`}
              className="h-6 gap-1 whitespace-nowrap rounded-sm border border-divider/80 bg-surface-chrome px-2 text-xs font-medium leading-4 text-accent-700 hover:not-disabled:bg-action-hover"
              onClick={onShowAgentPanel}
            >
              <LoaderCircle className="size-3 flex-none animate-spin" aria-hidden="true" />
              <span><Trans>Agent 运行中</Trans></span>
            </Button>
          ) : null}
        </div>
      </div>
      <div className="ml-auto flex flex-none items-center justify-end gap-1.5">
        {activeExecutions.length > 0 || pendingExportChain !== null ? (
          <Button size="sm" variant="ghost" className="gap-1.5" onClick={onOpenTasks}>
            <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
            {pendingExportChain !== null && activeExecutions.length === 0
              ? <Trans>等待自动导出</Trans>
              : <Trans>作品任务 {activeExecutions.length}</Trans>}
          </Button>
        ) : null}
        <div className="flex flex-none items-center gap-1">
          <span data-window-no-drag className="flex-none">
            <Seg<ProjectEditingLens>
              name="project-editing-lens"
              aria-label={t`剪辑视图级别`}
              size="sm"
              value={lens}
              onChange={onChangeLens}
              options={[
                { value: 'quick', label: t`简明` },
                { value: 'multitrack', label: t`专业` },
              ]}
            />
          </span>
          {simpleMode ? null : <ProjectWorkspaceLayoutMenu labels={panelLabels} />}
          <Button
            size="sm"
            variant="ghost"
            title={t`Agent`}
            className="gap-1.5 max-xl:px-2"
            onClick={onShowAgentPanel}
          >
            <Sparkles className="size-4" aria-hidden="true" />
            <span className="max-xl:sr-only"><Trans>Agent</Trans></span>
          </Button>
          <span data-window-no-drag>
            <OverflowMenu
              label={t`更多作品操作`}
              triggerLabel={<MoreHorizontal className="size-4" aria-hidden="true" />}
              iconOnly
              align="end"
              triggerClassName="h-[var(--h-ctl-sm)] rounded-sm hover:bg-action-hover"
              items={[
                { id: 'tasks', label: t`作品任务`, onSelect: onOpenTasks },
                { id: 'outputs', label: t`查看成品`, onSelect: onOpenOutputs },
                {
                  id: 'rename',
                  label: t`重命名作品…`,
                  separatorBefore: true,
                  onSelect: onOpenRename,
                },
                ...(simpleMode
                  ? [{
                      id: 'switch-pro',
                      label: t`切换到专业视图（多轨与格式互换）`,
                      separatorBefore: true,
                      onSelect: () => onChangeLens('multitrack'),
                    }]
                  : [
                      {
                        id: 'import',
                        label: t`导入 OTIO / XML / EDL…`,
                        separatorBefore: true,
                        disabled: !nativeShellAvailable,
                        disabledReason: !nativeShellAvailable ? t`仅桌面端支持` : undefined,
                        onSelect: () => void onImportInterchange().catch((error: unknown) => toast.error(t`时间轴互换文件导入失败`, { description: dataErrorMessage(error) ?? undefined })),
                      },
                      {
                        id: 'export-otio',
                        label: t`导出 OpenTimelineIO…`,
                        disabled: !nativeShellAvailable,
                        disabledReason: !nativeShellAvailable ? t`仅桌面端支持` : undefined,
                        onSelect: () => void onExportInterchange('otio').catch((error: unknown) => toast.error(t`时间轴互换文件导出失败`, { description: dataErrorMessage(error) ?? undefined })),
                      },
                      {
                        id: 'export-xml',
                        label: t`导出 Final Cut Pro XML…`,
                        disabled: !nativeShellAvailable,
                        disabledReason: !nativeShellAvailable ? t`仅桌面端支持` : undefined,
                        onSelect: () => void onExportInterchange('xml').catch((error: unknown) => toast.error(t`时间轴互换文件导出失败`, { description: dataErrorMessage(error) ?? undefined })),
                      },
                      {
                        id: 'export-edl',
                        label: t`导出 CMX3600 EDL…`,
                        disabled: !nativeShellAvailable,
                        disabledReason: !nativeShellAvailable ? t`仅桌面端支持` : undefined,
                        onSelect: () => void onExportInterchange('edl').catch((error: unknown) => toast.error(t`时间轴互换文件导出失败`, { description: dataErrorMessage(error) ?? undefined })),
                      },
                    ]),
                {
                  id: 'delete-project',
                  label: t`删除作品…`,
                  tone: 'destructive',
                  separatorBefore: true,
                  disabled: deletePending,
                  onSelect: onOpenDeleteProject,
                },
              ]}
            />
          </span>
        </div>
        <span className="mx-0.5 h-5 w-px flex-none bg-divider" aria-hidden="true" />
        <div className="flex flex-none items-center gap-1.5">
          <Button
            size="sm"
            variant={exportReadiness === 'blocked' ? 'secondary' : 'primary'}
            type="button"
            data-window-no-drag
            className="gap-1.5"
            disabled={exportDisabledReason !== undefined}
            disabledReason={exportDisabledReason}
            onClick={onOpenExportConfirm}
          >
            <Download className="size-4" aria-hidden="true" />
            <Trans>导出成片</Trans>
          </Button>
        </div>
      </div>
    </header>
  );
}
