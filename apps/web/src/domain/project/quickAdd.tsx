/**
 * One-click collection into a project.
 *
 * Picking highlights is repetitive work: a confirmation dialog per clip turned
 * ten picks into twenty clicks. When the target is known — the project that
 * sent the user here (`?project=`), the one they chose earlier in this visit,
 * or else their most recently edited project — the clips go straight to the
 * end of its Story track and a toast offers 「撤销」, which reverts that exact
 * change group. The dialog remains the path for choosing another project or
 * creating the first one, and for a range that cannot be recorded.
 */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { ChevronDown, Clapperboard } from 'lucide-react';
import { useState } from 'react';
import { useNavigate } from 'react-router-dom';

import { dataErrorMessage } from '../../data/errors';
import { useApplyProjectPatch, useProjects, useRevertProjectChangeGroup } from '../../data/projects';
import { Popover, toast } from '../../design/feedback';
import { Button, NativeSelect } from '../../design/primitives';
import type { Project } from '../../shared/desktop/dto';
import type { AddedProjectTarget } from './AddToProjectDialog';
import { collectedClipsPatch, type ProjectCollectedClip } from './collectedClip';

const NEW_PROJECT_OPTION = '__new__';

export interface QuickAddToProject {
  /** The project a pick goes to, or null when the dialog has to ask. */
  readonly target: Project | null;
  /** True when the user explicitly chose to create a new project on the next add. */
  readonly chosenNew: boolean;
  /** True when the user manually switched the target in this visit. */
  readonly userChosen: boolean;
  /** True when the target came from the route rather than from recency. */
  readonly pinned: boolean;
  /** Clips added to the target during this visit. */
  readonly addedCount: number;
  readonly pending: boolean;
  /** Adds straight away; returns false when the caller must open the dialog. */
  readonly add: (clips: readonly ProjectCollectedClip[]) => boolean;
  /** Every project the target can switch to. */
  readonly projects: readonly Project[];
  /** Makes another project (or `__new__`) the target for later picks. */
  readonly choose: (projectId: string) => void;
  /** Makes a project chosen in the dialog the target for later picks. */
  readonly retarget: (project: AddedProjectTarget, added: number) => void;
}

export function useQuickAddToProject(preferredProjectId: string | null): QuickAddToProject {
  const projects = useProjects();
  const apply = useApplyProjectPatch();
  const [chosenId, setChosenId] = useState<string | null>(preferredProjectId);
  const [userChosen, setUserChosen] = useState(false);
  const [addedCount, setAddedCount] = useState(0);
  const rows = projects.data ?? [];
  const chosenNew = chosenId === NEW_PROJECT_OPTION;
  const target = chosenNew
    ? null
    : rows.find((project) => project.id === chosenId)
      ?? (chosenId === null ? mostRecent(rows) : null);
  const revert = useRevertProjectChangeGroup(target?.id ?? '');

  const add = (clips: readonly ProjectCollectedClip[]): boolean => {
    if (target === null || clips.length === 0) return false;
    if (clips.some((clip) => clip.startTick !== null && clip.endTick !== null && clip.endTick <= clip.startTick)) return false;
    if (apply.isPending) {
      toast.info(t`上一个片段正在加入，请稍候`);
      return true;
    }
    const name = target.name;
    apply.mutate(collectedClipsPatch(target, clips), {
      onSuccess: ({ project, change_group: group }) => {
        setChosenId(project.id);
        setAddedCount((count) => count + clips.length);
        toast.success(
          clips.length === 1 ? t`已加入「${name}」` : t`已把 ${clips.length} 个片段加入「${name}」`,
          {
            description: t`放在 Story 末尾，录制后才能导出。`,
            action: {
              label: <Trans>撤销</Trans>,
              onAction: () => revert.mutate(
                { changeGroupId: group.id, expectedRevision: project.revision },
                {
                  onSuccess: () => setAddedCount((count) => Math.max(0, count - clips.length)),
                  onError: (error) => toast.error(t`没能撤销加入`, {
                    description: dataErrorMessage(error) ?? t`作品可能已被修改，请在作品的修订历史里撤销。`,
                  }),
                },
              ),
            },
          },
        );
      },
      onError: (error) => toast.error(t`没有加入「${name}」`, {
        description: dataErrorMessage(error) ?? t`操作未生效，请重试。`,
      }),
    });
    return true;
  };

  return {
    target,
    chosenNew,
    userChosen,
    pinned: preferredProjectId !== null && target?.id === preferredProjectId,
    addedCount,
    pending: apply.isPending,
    add,
    projects: rows,
    choose: (projectId) => {
      const currentValue = chosenNew ? NEW_PROJECT_OPTION : target?.id ?? null;
      if (projectId === currentValue) return;
      setChosenId(projectId);
      setUserChosen(true);
      setAddedCount(0);
    },
    retarget: (project, added) => {
      setChosenId(project.id);
      setUserChosen(true);
      setAddedCount((count) => (project.id === target?.id ? count + added : added));
    },
  };
}

function mostRecent(rows: readonly Project[]): Project | null {
  return rows.reduce<Project | null>(
    (latest, project) => (latest === null || project.updated_at > latest.updated_at ? project : latest),
    null,
  );
}

/**
 * The strip above a collecting page: where picks go, how many landed, and the
 * way back. It is what keeps 「选材」 inside the editing job instead of a detour
 * the user has to find their own way back from.
 */
export function CollectTargetBar({ quickAdd }: { readonly quickAdd: QuickAddToProject }) {
  const navigate = useNavigate();
  const { target, chosenNew, pinned, addedCount, projects } = quickAdd;
  if (target === null && !chosenNew) return null;
  const selectValue = chosenNew || target === null ? NEW_PROJECT_OPTION : target.id;
  const name = target?.name ?? '';
  return (
    <div
      data-collect-target={selectValue}
      className="flex min-h-[var(--h-nav-item)] flex-none items-center gap-2.5 border-b border-accent-200 bg-accent-100 px-4 py-1 text-sm"
    >
      <span className="flex-none text-accent-700">
        {pinned ? <Trans>正在为作品选材</Trans> : <Trans>加入作品会放进</Trans>}
      </span>
      <NativeSelect
        aria-label={t`选材目标作品`}
        className="w-auto max-w-80"
        value={selectValue}
        onChange={(event) => quickAdd.choose(event.currentTarget.value)}
      >
        {projects.map((project) => <option key={project.id} value={project.id}>{project.name}</option>)}
        <option value={NEW_PROJECT_OPTION}>{t`＋ 新建作品…`}</option>
      </NativeSelect>
      {chosenNew ? (
        <span className="flex-none text-xs text-neutral-600"><Trans>下次点击「加入作品」时设置名称并创建</Trans></span>
      ) : addedCount === 0 ? null : (
        <span className="flex-none text-neutral-700"><Trans>本次已加入 {addedCount} 个</Trans></span>
      )}
      {target === null ? null : (
        <Button
          className="ml-auto"
          size="sm"
          variant="secondary"
          onClick={() => void navigate(`/projects/${encodeURIComponent(target.id)}`)}
        >
          {pinned ? <Trans>返回「{name}」</Trans> : <Trans>打开作品</Trans>}
        </Button>
      )}
    </div>
  );
}

/**
 * Compact inline target-project switcher for workspace bars when no clip has
 * been collected yet and no project is pinned from the route, avoiding an
 * always-on full-width banner above the canvas.
 */
export function CollectTargetTrigger({ quickAdd }: { readonly quickAdd: QuickAddToProject }) {
  const navigate = useNavigate();
  const { target, chosenNew, projects } = quickAdd;
  if (target === null && !chosenNew) return null;
  const selectValue = chosenNew || target === null ? NEW_PROJECT_OPTION : target.id;
  const label = target === null ? t`新建作品…` : target.name;
  return (
    <Popover
      label={t`目标作品`}
      align="end"
      width="panel"
      data-collect-target-popover={selectValue}
      className="flex flex-col gap-3"
      trigger={
        <Button
          size="xs"
          variant="ghost"
          data-collect-target-trigger={selectValue}
          className="max-w-52 text-neutral-700"
        >
          <Clapperboard className="size-3.5 flex-none text-accent-700" aria-hidden="true" />
          <span className="hidden flex-none text-neutral-600 lg:inline"><Trans>目标作品</Trans></span>
          <span className="min-w-0 truncate font-normal text-text">{label}</span>
          <ChevronDown className="size-3 flex-none text-neutral-600" aria-hidden="true" />
        </Button>
      }
    >
      <div className="flex flex-col gap-1.5">
        <span className="text-xs font-medium text-neutral-600">
          <Trans>加入作品会放进</Trans>
        </span>
        <NativeSelect
          size="sm"
          aria-label={t`选材目标作品`}
          value={selectValue}
          onChange={(event) => quickAdd.choose(event.currentTarget.value)}
        >
          {projects.map((project) => <option key={project.id} value={project.id}>{project.name}</option>)}
          <option value={NEW_PROJECT_OPTION}>{t`＋ 新建作品…`}</option>
        </NativeSelect>
      </div>
      {target === null ? null : (
        <Button
          size="sm"
          variant="secondary"
          block
          onClick={() => void navigate(`/projects/${encodeURIComponent(target.id)}`)}
        >
          <Trans>打开作品</Trans>
        </Button>
      )}
    </Popover>
  );
}
