import { t } from '@lingui/core/macro';
import { ArrowRight, Ellipsis, FileVideo2, Plus, Search } from 'lucide-react';
import { useMemo, useState } from 'react';
import { Plural, Trans } from '@lingui/react/macro';
import { useHref, useNavigate } from 'react-router-dom';

import { dataErrorMessage } from '../../../data/errors';
import { useOutputList } from '../../../data/outputs';
import { useApplyProjectPatch, useCreateProject, useDeleteProject, useProjects, useProjectDeliveryGate } from '../../../data/projects';
import { Empty, Skeleton } from '../../../design/data';
import { Alert, Dialog, StatusDot, toast, type StatusDotStatus } from '../../../design/feedback';
import { OverflowMenu, Page, Toolbar } from '../../../design/layout';
import { Button, Input, InputGroup, InputGroupAddon, InputGroupInput, Link, NativeSelect, Surface, cn } from '../../../design/primitives';
import { formatTimecode } from '../../../design/timeline';
import type { Project, ProjectDeliveryGate } from '../../../shared/desktop/dto';
import { formatTaskClock } from '../../../domain/task';
import { RouteLink } from '../../shared/navigation/RouteLink';

export function ProjectsPage() {
  const navigate = useNavigate();
  const projects = useProjects();
  const create = useCreateProject();
  const applyPatch = useApplyProjectPatch();
  const deleteProject = useDeleteProject();
  const [query, setQuery] = useState('');
  const [sort, setSort] = useState<'updated' | 'name'>('updated');
  const [renameTarget, setRenameTarget] = useState<Project | null>(null);
  const [renameValue, setRenameValue] = useState('');
  const [deleteTarget, setDeleteTarget] = useState<Project | null>(null);
  const rows = useMemo(() => [...(projects.data ?? [])]
    .filter((project) => project.name.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()))
    .toSorted((a, b) => sort === 'name'
      ? a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' })
      : b.updated_at.localeCompare(a.updated_at)), [projects.data, query, sort]);

  const createProject = () => {
    create.mutate(
      { name: t`新作品`, width: 1920, height: 1080, fps: 60, source_demo_ids: [] },
      { onSuccess: (project) => void navigate(`/projects/${encodeURIComponent(project.id)}`) },
    );
  };
  const newProject = (
    <Button variant="primary" size="md" disabled={create.isPending} aria-busy={create.isPending} onClick={createProject}>
      <Plus size={16} aria-hidden="true" />
      {create.isPending ? <Trans>正在创建…</Trans> : <Trans>新建作品</Trans>}
    </Button>
  );

  const search = query.trim();
  const searching = search !== '';
  const trimmedRename = renameValue.trim();
  const renameDisabledReason = renameTarget === null
    ? undefined
    : trimmedRename === ''
      ? t`请输入作品名称`
      : trimmedRename === renameTarget.name
        ? t`名称没有变化`
        : undefined;

  const openRename = (project: Project) => {
    applyPatch.reset();
    setRenameTarget(project);
    setRenameValue(project.name);
  };
  const closeRename = () => {
    if (applyPatch.isPending) return;
    setRenameTarget(null);
    setRenameValue('');
    applyPatch.reset();
  };
  const confirmRename = () => {
    if (renameTarget === null || renameDisabledReason !== undefined || applyPatch.isPending) return;
    const target = renameTarget;
    const nextName = trimmedRename;
    void applyPatch.mutateAsync({
      project_id: target.id,
      base_revision: target.revision,
      scope: { kind: 'project' },
      author: { kind: 'human' },
      reverts_change_group_id: null,
      summary: t`重命名作品为 ${nextName}`,
      operations: [{ op: 'rename_project', name: nextName }],
    }).then(() => {
      toast.success(t`已重命名为「${nextName}」`);
      setRenameTarget(null);
      setRenameValue('');
    }, () => undefined);
  };

  const openDelete = (project: Project) => {
    deleteProject.reset();
    setDeleteTarget(project);
  };
  const closeDelete = () => {
    if (deleteProject.isPending) return;
    setDeleteTarget(null);
    deleteProject.reset();
  };
  const confirmDelete = () => {
    if (deleteTarget === null || deleteProject.isPending) return;
    const target = deleteTarget;
    void deleteProject.mutateAsync(target.id).then(() => {
      toast.success(t`已删除作品「${target.name}」`);
      setDeleteTarget(null);
    }, () => undefined);
  };

  return (
    <Page
      toolbar={
        <Toolbar
          title={<Trans>作品</Trans>}
          meta={projects.data === undefined ? undefined : <Plural value={rows.length} other="# 个作品" />}
          primary={projects.data?.length === 0 ? undefined : newProject}
        >
          <div className="flex min-w-0 flex-1 items-center justify-end gap-2">
            <InputGroup className="max-w-72">
              <InputGroupAddon><Search size={14} aria-hidden="true" /></InputGroupAddon>
              <InputGroupInput type="search" aria-label={t`搜索作品`} placeholder={t`搜索作品…`} value={query} onChange={(event) => setQuery(event.currentTarget.value)} />
            </InputGroup>
            <NativeSelect aria-label={t`作品排序`} size="sm" className="w-32 flex-none" value={sort} onChange={(event) => setSort(event.currentTarget.value as 'updated' | 'name')}>
              <option value="updated"><Trans>最近更新</Trans></option>
              <option value="name"><Trans>名称</Trans></option>
            </NativeSelect>
          </div>
        </Toolbar>
      }
    >
      <div className="flex flex-col gap-5 p-6" data-projects-list>
        {projects.error === null ? null : (
          <Alert variant="danger" action={{ label: projects.isFetching ? <Trans>正在加载…</Trans> : <Trans>重新加载</Trans>, disabled: projects.isFetching, onAction: () => void projects.refetch() }}>
            <Trans>无法加载作品列表。</Trans>
          </Alert>
        )}
        {create.error === null ? null : (
          <Alert variant="danger" action={{ label: <Trans>重试</Trans>, disabled: create.isPending, onAction: createProject }}>
            <Trans>创建作品失败。</Trans>
          </Alert>
        )}

        {projects.isPending ? (
          <div role="status" aria-busy="true" className="flex flex-col gap-3">
            <p className="text-sm text-neutral-600"><Trans>正在加载作品…</Trans></p>
            <div className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3" data-projects-skeleton>
              {[0, 1, 2].map((index) => <ProjectCardSkeleton key={index} />)}
            </div>
          </div>
        ) : projects.data === undefined ? null : rows.length === 0 ? searching ? (
          /* A miss is the search's, not the library's: the way out is clearing
             it, and the toolbar already holds the one primary 新建作品. */
          <Empty
            headingLevel={2}
            title={<Trans>没有匹配的作品</Trans>}
            description={<Trans>没有名字包含「{search}」的作品。</Trans>}
            actions={
              <Button variant="secondary" onClick={() => setQuery('')}>
                <Trans>清空搜索</Trans>
              </Button>
            }
          />
        ) : (
          <Empty headingLevel={2} title={<Trans>还没有作品</Trans>} description={<Trans>新建作品后，添加素材开始剪辑。</Trans>} actions={newProject} />
        ) : (
          <div className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3">
            {rows.map((project) => (
              <ProjectCard
                key={project.id}
                project={project}
                onRename={openRename}
                onDelete={openDelete}
              />
            ))}
          </div>
        )}
      </div>

      <Dialog
        open={renameTarget !== null}
        title={<Trans>重命名作品</Trans>}
        confirmLabel={<Trans>保存名称</Trans>}
        busy={applyPatch.isPending}
        confirmDisabled={renameTarget === null || renameDisabledReason !== undefined}
        confirmDisabledReason={renameDisabledReason}
        onConfirm={confirmRename}
        onClose={closeRename}
      >
        <div className="flex flex-col gap-3">
          <label className="flex flex-col gap-1.5 text-sm">
            <span className="text-xs text-neutral-600"><Trans>作品名称</Trans></span>
            <Input
              autoFocus
              size="md"
              ground="bg"
              maxLength={120}
              disabled={applyPatch.isPending}
              aria-label={t`作品名称`}
              value={renameValue}
              onChange={(event) => setRenameValue(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  confirmRename();
                }
              }}
            />
          </label>
          {applyPatch.error === null ? null : (
            <Alert
              variant="danger"
              action={{ label: <Trans>重试</Trans>, onAction: confirmRename, disabled: applyPatch.isPending }}
            >
              {dataErrorMessage(applyPatch.error) ?? t`没能重命名作品，请重试。`}
            </Alert>
          )}
        </div>
      </Dialog>

      <Dialog
        open={deleteTarget !== null}
        tone="destructive"
        title={<Trans>删除这个作品？</Trans>}
        confirmLabel={<Trans>删除作品</Trans>}
        busy={deleteProject.isPending}
        confirmDisabled={deleteTarget === null}
        onConfirm={confirmDelete}
        onClose={closeDelete}
      >
        <div className="flex flex-col gap-3">
          <p className="break-words leading-normal">
            <Trans>「{deleteTarget?.name ?? ''}」及其时间轴编辑记录会被永久删除，无法恢复。</Trans>
          </p>
          {deleteProject.error === null ? null : (
            <Alert
              variant="danger"
              action={{ label: <Trans>重试</Trans>, onAction: confirmDelete, disabled: deleteProject.isPending }}
            >
              {dataErrorMessage(deleteProject.error) ?? t`没能删除作品，请重试。`}
            </Alert>
          )}
        </div>
      </Dialog>
    </Page>
  );
}

/**
 * The card's single material status, read from the same delivery gate the editor
 * header reads: a blocker the recorder can fill is 待录制, any other blocker
 * has to be fixed in the editor, and a gate that is not ready with no blockers
 * is a Timeline without clips.
 */
function nextStep(project: Project, gate: ProjectDeliveryGate): { readonly status: StatusDotStatus; readonly text: string } {
  if (gate.ready) return { status: 'ok', text: t`可以导出` };
  if (gate.blockers.length === 0) return { status: 'idle', text: t`待添加片段` };
  const captured = new Set(project.document.tracks.flatMap((track) => track.clips).filter((clip) => clip.capture_intent !== null).map((clip) => clip.id));
  const recordable = gate.blockers.filter((blocker) => (blocker.state === 'unrecorded' || blocker.state === 'stale') && captured.has(blocker.clip_id)).length;
  return recordable > 0
    ? { status: 'warn', text: t`${recordable} 段待录制` }
    : { status: 'warn', text: t`${gate.blockers.length} 段素材需检查` };
}

function ProjectCardSkeleton() {
  return (
    <Surface asChild padding="md">
      <article
        aria-hidden="true"
        className="flex min-w-0 flex-col gap-3.5"
      >
        <div className="flex min-w-0 items-start gap-3">
          <Skeleton className="size-9 flex-none rounded-md" />
          <div className="flex min-w-0 flex-1 flex-col gap-2 py-0.5">
            <Skeleton width="62%" className="h-4" />
            <Skeleton width="48%" className="h-3" />
          </div>
        </div>
        <Surface tone="chrome" className="flex items-center justify-between gap-2 rounded-md border-divider/70 bg-surface-chrome/60 px-3 py-2">
          <div className="flex items-center gap-3">
            <Skeleton width="4rem" className="h-3" />
            <Skeleton width="2.75rem" className="h-3" />
          </div>
          <Skeleton width="5.5rem" className="h-5 rounded-sm" />
        </Surface>
        <div className="mt-auto flex items-center justify-between gap-2 border-t border-divider pt-3">
          <Skeleton width="4.5rem" className="h-3" />
          <Skeleton width="5.5rem" className="h-[var(--h-ctl-sm)] rounded-md" />
        </div>
      </article>
    </Surface>
  );
}

function ProjectCard({ project, onRename, onDelete }: {
  readonly project: Project;
  readonly onRename: (project: Project) => void;
  readonly onDelete: (project: Project) => void;
}) {
  const gate = useProjectDeliveryGate(project.id);
  const editorHref = useHref(`/projects/${encodeURIComponent(project.id)}`);
  const clips = project.document.tracks.flatMap((track) => track.clips).filter((clip) => clip.placement.enabled && clip.text === null);
  const currentGate = gate.data?.revision === project.revision ? gate.data : null;
  const step = currentGate === null || gate.error !== null ? null : nextStep(project, currentGate);
  const stepToneClass = step?.status === 'ok'
    ? 'border-ok-border bg-ok-surface text-ok-text'
    : step?.status === 'warn'
      ? 'border-warn-border bg-warn-surface text-warn-text'
      : 'border-divider bg-surface-chrome text-neutral-700';
  /*
   * The whole card is the title link's hit area — `after:` stretches the one
   * real anchor over the card, so middle-click, the status bar and the focus
   * ring all stay the anchor's, and nothing is nested inside it. 继续剪辑 and
   * the 成片 link are lifted above that layer so they still take their own click.
   */
  return <Surface asChild interactive padding="md">
    <article className="group relative flex min-w-0 flex-col gap-3.5 hover:border-neutral-500 hover:bg-bg hover:shadow-[var(--shadow-sm)] focus-within:border-accent" data-project-card={project.id}>
    <div className="flex min-w-0 items-start gap-3">
      <span className="grid size-9 flex-none place-items-center rounded-md border border-divider bg-surface-chrome text-neutral-600 transition-colors group-hover:border-accent-300 group-hover:bg-accent-100 group-hover:text-accent-700" aria-hidden="true">
        <FileVideo2 size={18} strokeWidth={1.6} aria-hidden="true" />
      </span>
      <div className="min-w-0 flex-1">
        <RouteLink to={`/projects/${encodeURIComponent(project.id)}`} title={project.name} className="block truncate text-base font-medium text-text no-underline after:absolute after:inset-0 after:rounded-lg">{project.name}</RouteLink>
        <p className="mt-1 flex flex-wrap items-center gap-x-2.5 gap-y-0.5 text-xs tabular-nums text-neutral-600">
          <span><Trans>第 {project.revision} 版</Trans></span>
          <span aria-hidden="true">·</span>
          <span>{project.document.width} × {project.document.height} · {project.document.fps} fps</span>
        </p>
      </div>
      <div className="relative z-10 flex-none">
        <OverflowMenu
          label={t`${project.name} 的更多操作`}
          triggerLabel={<Ellipsis className="size-4" aria-hidden="true" />}
          iconOnly
          align="end"
          triggerClassName="rounded-md"
          items={[
            { id: 'rename', label: t`重命名作品…`, onSelect: () => onRename(project) },
            { id: 'delete', label: t`删除作品…`, tone: 'destructive', separatorBefore: true, onSelect: () => onDelete(project) },
          ]}
        />
      </div>
    </div>
    <Surface tone="chrome" className="flex flex-wrap items-center justify-between gap-2 rounded-md border-divider/70 bg-surface-chrome/60 px-3 py-2 text-xs text-neutral-700">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <span className="font-medium text-text">
          {clips.length === 0 ? <Trans>还没有素材</Trans> : <Plural value={clips.length} other="# 段素材" />}
        </span>
        <span className="font-mono tabular-nums text-neutral-600"><span className="sr-only"><Trans>时长</Trans>{' '}</span>{formatTimecode(project.document.duration_seconds)}</span>
      </div>
      {step === null ? (
        <span className="text-xs text-neutral-600">{gate.error !== null ? <Trans>素材状态暂时不可用</Trans> : gate.isFetching ? <Trans>正在检查素材…</Trans> : <Trans>素材状态待更新</Trans>}</span>
      ) : (
        <span
          data-project-next-step={step.status}
          className={cn('inline-flex min-w-0 items-center gap-1.5 rounded-sm border px-2 py-0.5 text-xs font-medium', stepToneClass)}
        >
          <StatusDot status={step.status} />
          <span className="min-w-0 truncate">{step.text}</span>
        </span>
      )}
    </Surface>
    <div className="mt-auto flex flex-wrap items-center justify-between gap-2 border-t border-divider pt-3">
      {/* oxlint-disable-next-line react/purity -- relative dates read the clock at render, as they always have */}
      <time dateTime={project.updated_at} title={t`最近更新`} className="text-xs tabular-nums text-neutral-600">{formatTaskClock(project.updated_at, { now: new Date() })}</time>
      <div className="flex items-center gap-2">
        <ProjectOutputLink projectId={project.id} />
        <Button asChild size="sm" variant="secondary" className="relative z-10 flex-none rounded-md">
          <a href={editorHref} data-project-continue className="no-underline">
            <Trans>继续剪辑</Trans>
            <ArrowRight className="size-3.5" aria-hidden="true" />
          </a>
        </Button>
      </div>
    </div>
    </article>
  </Surface>;
}

function ProjectOutputLink({ projectId }: { readonly projectId: string }) {
  const outputs = useOutputList({ project_id: projectId, kind: 'export', status: 'completed', page: 1, page_size: 1 });
  const href = useHref(`/delivery?project=${encodeURIComponent(projectId)}`);
  const output = outputs.data?.items[0];
  if (output === undefined) return null;
  const revision = output.project_revision;
  return (
    <Link href={href} size="sm" className="relative z-10 whitespace-nowrap">
      {revision === null ? <Trans>成片</Trans> : <Trans>第 {revision} 版成片</Trans>}
    </Link>
  );
}
