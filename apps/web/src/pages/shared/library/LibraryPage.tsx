/*
 * pages/ — 02 Demo 资料库 (spec §7 `/library?view=table|card`, phase 3b).
 *
 * The page fetches and orchestrates; every pixel belongs to `design/**` or to a
 * component under `pages/library/`. What lives *here* is the six decisions the
 * artboard makes that no component can make for it:
 *
 *   1. the address is the truth (`libraryQuery.ts`) — view, filters, sort and
 *      page all survive a reload and a pasted link (§4.4's rule, applied to the
 *      library)
 *   2. which of the two views is drawn, table or card
 *   3. what a selection can do, and that it is capped at 12 (the artboard's
 *      「上限 12 场」)
 *   4. which overlay is open — five of them, one at a time
 *   5. what every write invalidates — delegated wholesale to `data/demos.ts`
 *      and `data/config.ts`, which is where the `qk` factory is used
 *   6. where the Inspector goes at the §8 fold: `useShellCollapsed()` decides
 *      between the body row and the page footer, and the component itself does
 *      the folding (46px summary strip + drawer). No media query is written in
 *      this file.
 *
 * ## Three states, everywhere
 *
 * Loading is a `TableSkeleton` with no invented percentage, empty is an
 * `Empty` with a real recovery action, and a failure is a `Notice` in
 * place — 「补齐 · 规范与状态」: 「不用 Toast 承载错误」. Each of the five
 * overlays renders its own failure beside its own confirm button, because that
 * is where the retry belongs.
 *
 */

import { t } from '@lingui/core/macro';
import { Plural, Trans } from '@lingui/react/macro';
import { useEffect, useMemo, useState } from 'react';
import { useNavigate, useSearchParams } from 'react-router-dom';

/*
 * Deep imports rather than `data/index.ts`. The barrel is a file every phase-3
 * agent would have to edit at once to re-export their own new hooks, and this
 * phase does not own it; §2.1's layer rule is about layers, not about barrels,
 * so `data/demos` and `data/config` are reached directly. Re-exporting them
 * from the barrel is a收口 step, not a correctness one.
 */
import { useAppConfig, useSetDemoWatchPaths } from '../../../data/config';
import {
  useCreateReviewTag,
  useDeleteDemos,
  useDemo,
  useDemoList,
  useDemoMapNames,
  useDemoMetadata,
  useDemoWatchStatus,
  useExportDemoMetadata,
  useImportDemoPaths,
  useLaunchDemoPlayback,
  useRescanDemoWatch,
  useReviewTags,
  useStartDemoAnalysis,
  useUpdateDemo,
  useUpdateDemoMetadataBatch,
} from '../../../data/demos';
import { dataErrorMessage } from '../../../data/errors';
import { useNativeShell, useNativeShellAction, useRevealPath } from '../../../data/nativeShell';
import { Skeleton } from '../../../design/data';
import { Alert, Dialog, toast } from '../../../design/feedback';
import { OverflowMenu, Page, SelectionBar, Toolbar, useShellCollapsed } from '../../../design/layout';
import { Button, Field, Input, Seg } from '../../../design/primitives';
import { CollectTargetBar, useQuickAddToProject } from '../../../domain/project/quickAdd';
import { useCreateDemoProject } from '../../../domain/project/createDemoProject';
import { taskCenterPath } from '../../../domain/task/useTaskActions';
import type { DemoSummary } from '../../../shared/desktop/viewModels';
import { AddWatchDirectoryDialog } from './AddWatchDirectoryDialog';
import { ColumnConfigDialog } from './ColumnConfigDialog';
import { DeleteDemosDialog } from './DeleteDemosDialog';
import { ImportDemoDialog } from './ImportDemoDialog';
import { LibraryCards } from './LibraryCards';
import { LibraryFilters } from './LibraryFilters';
import { useLibrarySession } from './librarySession';
import { LibraryInspector } from './LibraryInspector';
import { LibraryTable } from './LibraryTable';
import { SaveViewDialog } from './SaveViewDialog';
import { WatchDirectoriesDrawer } from './WatchDirectoriesDrawer';
import { demoOverflowItems, libraryColumns, type DemoOverflowHandlers } from './libraryColumns';
import {
  changeLibraryAddress,
  clearLibraryFilters,
  demoSortOf,
  DEMO_SELECTION_LIMIT,
  hasActiveFilter,
  libraryDemoQuery,
  readLibraryAddress,
  sortStateOf,
  writeLibraryAddress,
  type LibraryAddress,
  type LibraryView,
} from './libraryQuery';
import { HistoryWorkspace } from './history/HistoryPage';

const NO_DEMOS: readonly DemoSummary[] = [];

const DEFAULT_TAG_COLOR = 'var(--color-accent)';

/** One overlay at a time — dialogs and one drawer. */
type LibraryOverlay = 'import' | 'watch' | 'watch-add' | 'columns' | 'save-view' | 'create-tag' | null;

export function LibraryPage() {
  const [params, setParams] = useSearchParams();
  if (params.get('view') !== 'steam') return <DemoLibraryPage />;
  const returnToLibrary = () => {
    const next = new URLSearchParams();
    const projectId = params.get('project');
    if (projectId !== null) next.set('project', projectId);
    setParams(next);
  };
  return <HistoryWorkspace embedded onReturnToLibrary={returnToLibrary} />;
}

function DemoLibraryPage() {
  const [params, setParams] = useSearchParams();
  const preferredProjectId = params.get('project');
  const collectTarget = useQuickAddToProject(preferredProjectId);
  const navigate = useNavigate();
  const collapsed = useShellCollapsed();
  const demoProject = useCreateDemoProject();
  const nativeShell = useNativeShell();
  const shellAction = useNativeShellAction();
  const revealPath = useRevealPath();

  const address = readLibraryAddress(params);
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- the deps name the address fields the query reads; `address` is rebuilt every render
  const query = useMemo(() => libraryDemoQuery(address), [
    address.search, address.map, address.status, address.source, address.tagId,
    address.sort, address.page,
  ]);

  /* ── reads ─────────────────────────────────────────────────────────────── */

  const list = useDemoList(query);
  const mapNames = useDemoMapNames();
  const tags = useReviewTags();
  const watch = useDemoWatchStatus();
  const config = useAppConfig();

  /* ── page state ────────────────────────────────────────────────────────── */

  const [selectedIds, setSelected] = useState<ReadonlySet<string>>(new Set<string>());
  const [activeDemoId, setActiveDemoId] = useState<string | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(true);
  const { hiddenColumns, setHiddenColumns, savedViews, saveView, deleteView, applyView } = useLibrarySession();
  const [overlay, setOverlay] = useState<LibraryOverlay>(null);
  const [deleteTargets, setDeleteTargets] = useState<readonly DemoSummary[] | null>(null);
  const [newTagDraft, setNewTagDraft] = useState('');
  const [dismissedCreateError, setDismissedCreateError] = useState<unknown>(null);

  const activeDetail = useDemo(activeDemoId);
  const activeMetadata = useDemoMetadata(activeDemoId);

  const rows = list.data?.items ?? NO_DEMOS;
  const activeRow = rows.find((demo) => demo.id === activeDemoId);
  const activeDemo = activeDetail.data ?? activeRow;
  const selectedDemos = rows.filter((demo) => selectedIds.has(demo.id));
  const selected = new Set(selectedDemos.map((demo) => demo.id));

  // Batch actions belong to this query. A new filter or page must not keep
  // invisible records selected, including when the user later returns.
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- clears the batch selection for a new query
    setSelected(new Set<string>());
  }, [query]);

  // The inspector is part of the library's scanning workflow, not an empty
  // decoration. Keep it on the first visible match until the user activates a
  // different row, and recover naturally when filtering removes that row.
  useEffect(() => {
    const next = rows[0]?.id ?? null;
    if (activeDemoId === null || !rows.some((demo) => demo.id === activeDemoId)) {
      // oxlint-disable-next-line react/set-state-in-effect -- moves the active row to the first row when it leaves the page
      setActiveDemoId(next);
    }
  }, [activeDemoId, rows]);

  /* ── writes ────────────────────────────────────────────────────────────── */

  const importDemos = useImportDemoPaths();
  const deleteDemos = useDeleteDemos();
  const startAnalysis = useStartDemoAnalysis();
  const launchPlayback = useLaunchDemoPlayback();
  const updateDemo = useUpdateDemo();
  const tagBatch = useUpdateDemoMetadataBatch();
  const createTag = useCreateReviewTag();
  const setWatchPaths = useSetDemoWatchPaths();
  const rescan = useRescanDemoWatch();
  const exportMetadata = useExportDemoMetadata();

  const watchPaths = config.data?.demo_watch_paths ?? [];
  const watchBusy = setWatchPaths.isPending || rescan.isPending;

  const setLibraryAddress = (nextAddress: LibraryAddress) => {
    const next = writeLibraryAddress(nextAddress);
    if (preferredProjectId !== null) next.set('project', preferredProjectId);
    setParams(next);
  };
  const setAddress = (change: Partial<LibraryAddress>) => {
    setLibraryAddress(changeLibraryAddress(address, change));
  };
  const openSteam = () => {
    const next = new URLSearchParams({ view: 'steam' });
    if (preferredProjectId !== null) next.set('project', preferredProjectId);
    setParams(next);
  };
  const openDemoWorkspace = (demo: DemoSummary) => {
    const target = new URLSearchParams({ view: 'replay' });
    if (preferredProjectId !== null) target.set('project', preferredProjectId);
    void navigate(`/match/${encodeURIComponent(demo.id)}?${target.toString()}`);
  };

  /*
   * 「导出元数据」: the rows the current filters match, as one JSON file the
   * user places with the shell's save dialog. A toast rather than a Notice for
   * the outcome, as `useRevealPath` does: the retry is the same click, and a
   * box that outlives the question would say nothing more.
   */
  const exportToFile = () => {
    void exportMetadata
      .mutateAsync({ format: 'json', query })
      .then((bytes) =>
        nativeShell.saveBytes({
          title: t`导出资料库元数据`,
          defaultFileName: `demo-library-${new Date().toISOString().slice(0, 10)}.json`,
          filters: [{ name: 'JSON', extensions: ['json'] }],
          bytes: new Uint8Array(bytes),
        }),
      )
      .then((path) => {
        if (path !== null) toast.success(t`元数据已导出`, { description: path });
      })
      .catch((error: unknown) => {
        toast.error(t`元数据没能导出`, { description: dataErrorMessage(error) ?? undefined });
      });
  };

  const analyse = (demoIds: readonly string[]) => {
    if (demoIds.length === 0) return;
    startAnalysis.mutate(demoIds);
  };

  const createProject = (demos: readonly DemoSummary[]) => {
    if (demos.length === 0) return;
    setDismissedCreateError(null);
    void demoProject.create(demos)
      .then((project) => void navigate(`/projects/${encodeURIComponent(project.id)}`))
      .catch(() => undefined);
  };

  const openDelete = (demos: readonly DemoSummary[]) => {
    if (demos.length === 0) return;
    deleteDemos.reset();
    setDeleteTargets(demos);
  };

  const createAndApplyTag = async (name: string, demoIds: readonly string[]) => {
    const tag = await createTag.mutateAsync({ name, color: DEFAULT_TAG_COLOR });
    if (demoIds.length > 0) {
      await tagBatch.mutateAsync({
        demo_ids: [...demoIds],
        set_match_source: false,
        match_source: null,
        add_tag_ids: [tag.id],
        remove_tag_ids: [],
      });
    }
    toast.success(t`已创建并应用标签「${tag.name}」`);
  };

  const setWatchDirectories = async (paths: readonly string[]) => {
    const current = config.data;
    if (current === undefined) throw new Error(t`配置还没读出来，稍后再试`);
    await setWatchPaths.mutateAsync({ config: current, paths });
  };

  /* ── the pieces ────────────────────────────────────────────────────────── */

  const overflowHandlers: DemoOverflowHandlers = useMemo(
    () => ({
      onCreateProject: (demo: DemoSummary) => createProject([demo]),
      createButtonProps: {
        disabled: demoProject.pending,
        ...(demoProject.pending ? { disabledReason: t`正在创建作品` } : {}),
      },
      onPlay: (demo: DemoSummary) => launchPlayback.mutate(demo.id),
      playButtonProps: {
        disabled: launchPlayback.isPending,
        ...(launchPlayback.isPending ? { disabledReason: t`正在启动回放` } : {}),
      },
      onReveal: (demo: DemoSummary) => revealPath(demo.path),
      revealButtonProps: shellAction.buttonProps,
      onDelete: (demo: DemoSummary) => openDelete([demo]),
      deleteButtonProps: {
        disabled: deleteDemos.isPending,
        ...(deleteDemos.isPending ? { disabledReason: t`正在删除` } : {}),
      },
    }),
    // oxlint-disable-next-line react-hooks/exhaustive-deps -- mutation methods are stable; pending flags and shell availability drive menu props
    [deleteDemos.isPending, demoProject.pending, launchPlayback.isPending, shellAction.buttonProps],
  );

  const columns = useMemo(
    () =>
      libraryColumns({
        ...overflowHandlers,
        onAnalyse: (demo: DemoSummary) => {
          analyse([demo.id]);
        },
        analyseButtonProps: { disabled: startAnalysis.isPending },
        workspaceHref: (demo: DemoSummary) => {
          const target = `/match/${encodeURIComponent(demo.id)}`;
          return preferredProjectId === null
            ? target
            : `${target}?${new URLSearchParams({ view: 'replay', project: preferredProjectId }).toString()}`;
        },
      }),
    // oxlint-disable-next-line react-hooks/exhaustive-deps -- the callbacks reach stable `mutate` functions; the pending flags are what the columns draw
    [overflowHandlers, preferredProjectId, startAnalysis.isPending],
  );

  const importAction = (
    <Button
      variant="primary"
      onClick={() => { setOverlay('import'); }}
    >
      <Trans>导入 Demo</Trans>
    </Button>
  );

  const emptyActions = (
    <>
      {importAction}
      <Button onClick={() => { setOverlay('watch'); }}>
        <Trans>添加目录</Trans>
      </Button>
    </>
  );

  const listError = dataErrorMessage(list.error);
  const analysisError = dataErrorMessage(startAnalysis.error);
  const playbackError = dataErrorMessage(launchPlayback.error);
  const createProjectError =
    demoProject.error === dismissedCreateError ? null : dataErrorMessage(demoProject.error);
  const remarkError = dataErrorMessage(updateDemo.error);
  const tagError = dataErrorMessage(tagBatch.error) ?? dataErrorMessage(createTag.error);
  const tagBusy = tagBatch.isPending || createTag.isPending;
  const reviewTagList = tags.data ?? [];

  const selectionBar = (
    <SelectionBar
      summary={
        <Trans>
          已选 {selected.size} 场 · 上限 {DEMO_SELECTION_LIMIT} 场
        </Trans>
      }
      primary={
        <Button
          variant="primary"
          size="sm"
          disabled={startAnalysis.isPending}
          onClick={() => {
            analyse([...selected]);
          }}
        >
          <Plural value={selected.size} other="分析选中的 # 场" />
        </Button>
      }
    >
      <Button size="sm" variant="ghost" onClick={(event) => {
        // Return to the table's keyboard tab stop before this footer unmounts.
        event.currentTarget.closest('[data-library-table]')
          ?.querySelector<HTMLElement>('tbody tr[tabindex="0"]')?.focus();
        setSelected(new Set<string>());
      }}>
        <Trans>取消选择</Trans>
      </Button>
      <Button
        size="sm"
        disabled={demoProject.pending}
        onClick={() => createProject(selectedDemos)}
      >
        <Trans>用 Agent 创作</Trans>
      </Button>
      <OverflowMenu
        label={t`添加标签`}
        triggerLabel={<Trans>添加标签</Trans>}
        align="start"
        triggerClassName="h-[var(--h-ctl-sm)] border border-neutral-400 text-text"
        items={[
          ...reviewTagList.map((tag) => ({
            id: tag.id,
            label: tag.name,
            disabled: tagBusy,
            onSelect: () => {
              tagBatch.mutate({
                demo_ids: [...selected],
                set_match_source: false,
                match_source: null,
                add_tag_ids: [tag.id],
                remove_tag_ids: [],
              });
            },
          })),
          {
            id: '__create-tag__',
            label: t`新建标签…`,
            separatorBefore: reviewTagList.length > 0,
            disabled: tagBusy,
            onSelect: () => {
              createTag.reset();
              setNewTagDraft('');
              setOverlay('create-tag');
            },
          },
        ]}
      />
      {reviewTagList.length > 0 ? (
        <OverflowMenu
          label={t`移除标签`}
          triggerLabel={<Trans>移除标签</Trans>}
          align="start"
          triggerClassName="h-[var(--h-ctl-sm)] border border-neutral-400 text-text"
          items={reviewTagList.map((tag) => ({
            id: `remove:${tag.id}`,
            label: tag.name,
            disabled: tagBusy,
            onSelect: () => {
              tagBatch.mutate({
                demo_ids: [...selected],
                set_match_source: false,
                match_source: null,
                add_tag_ids: [],
                remove_tag_ids: [tag.id],
              });
            },
          }))}
        />
      ) : null}
      {/* No 「导出元数据」 here: the export is query-shaped (`/demos/export`
          takes the filters, not ids), so it lives on the filter strip where
          the filters are. A per-selection export would be a second wire. */}
      <Button size="sm" variant="danger" onClick={() => openDelete(selectedDemos)}>
        <Trans>删除记录</Trans>
      </Button>
    </SelectionBar>
  );

  const inspector = (
    <LibraryInspector
      demo={activeDemo}
      metadata={activeMetadata.data}
      loading={activeDetail.isLoading}
      error={dataErrorMessage(activeDetail.error)}
      onRetry={() => {
        void activeDetail.refetch();
      }}
      analysing={activeDemo?.lifecycle_status === 'analyzing'}
      startingAnalysis={startAnalysis.isPending}
      startingPlayback={launchPlayback.isPending}
      // A project sent the user here to collect clips (`?project=`), or they
      // came on their own: the same match workspace, named for the job.
      workspaceLabel={
        preferredProjectId === null ? <Trans>打开比赛工作区</Trans> : <Trans>从 Demo 创建剪辑</Trans>
      }
      onOpenWorkspace={() => {
        if (activeDemo !== undefined) openDemoWorkspace(activeDemo);
      }}
      onAnalyse={() => {
        if (activeDemo !== undefined) analyse([activeDemo.id]);
      }}
      onViewAnalysis={() => {
        if (activeDemo !== undefined) void navigate(taskCenterPath({ demoId: activeDemo.id }));
      }}
      onViewFailure={() => {
        if (activeDemo !== undefined) void navigate(taskCenterPath({ demoId: activeDemo.id }));
      }}
      onPlay={() => {
        if (activeDemo !== undefined) launchPlayback.mutate(activeDemo.id);
      }}
      onReveal={() => {
        if (activeDemo !== undefined) revealPath(activeDemo.path);
      }}
      revealButtonProps={shellAction.buttonProps}
      onCreateProject={() => {
        if (activeDemo !== undefined) createProject([activeDemo]);
      }}
      creatingProject={demoProject.pending}
      onDelete={() => {
        if (activeDemo !== undefined) openDelete([activeDemo]);
      }}
      deleting={deleteDemos.isPending}
      availableTags={reviewTagList}
      onAddTag={(tagId) => {
        if (activeDemo === undefined) return;
        tagBatch.mutate({
          demo_ids: [activeDemo.id],
          set_match_source: false,
          match_source: null,
          add_tag_ids: [tagId],
          remove_tag_ids: [],
        });
      }}
      onRemoveTag={(tagId) => {
        if (activeDemo === undefined) return;
        tagBatch.mutate({
          demo_ids: [activeDemo.id],
          set_match_source: false,
          match_source: null,
          add_tag_ids: [],
          remove_tag_ids: [tagId],
        });
      }}
      onCreateTag={async (name) => {
        if (activeDemo === undefined) return;
        await createAndApplyTag(name, [activeDemo.id]);
      }}
      updatingTags={tagBusy}
      onSaveRemark={(remark) =>
        activeDemo === undefined
          ? undefined
          : updateDemo.mutate({ demoId: activeDemo.id, update: { remark } })
      }
      savingRemark={updateDemo.isPending}
    />
  );

  /* ── the page ──────────────────────────────────────────────────────────── */

  return (
    <Page
      scroll={false}
      toolbar={
        <Toolbar
          title={<Trans>Demo 资料库</Trans>}
          meta={
            list.isPending || watch.isPending ? (
              <Skeleton width="7rem" />
            ) : (
              <>
                <Plural value={list.data?.total ?? 0} other="# 场" />
                {' · '}
                <Plural value={watch.data?.roots.length ?? 0} other="# 个监听目录" />
              </>
            )
          }
          // Keep only the view switch inline when collapsed (<= 1100px) so
          // Steam 下载 and 监听目录 fold cleanly into 更多 ▾ without crushing
          // the page title at 768px; 导入 Demo stays in `primary` (§8).
          inlineActionsWhenCollapsed={1}
          actions={[
            {
              id: 'view',
              label: <Trans>切换视图</Trans>,
              control: (
                <Seg<LibraryView>
                  name="library-view"
                  aria-label={t`视图`}
                  value={address.view}
                  options={[
                    { value: 'table', label: t`表格` },
                    { value: 'card', label: t`卡片` },
                  ]}
                  onChange={(view) => {
                    setAddress({ view });
                  }}
                />
              ),
            },
            {
              id: 'steam',
              label: <Trans>Steam 下载</Trans>,
              control: (
                <Button variant="ghost" onClick={openSteam}>
                  <Trans>Steam 下载</Trans>
                </Button>
              ),
              onSelect: openSteam,
            },
            {
              id: 'watch',
              label: <Trans>监听目录</Trans>,
              onSelect: () => {
                setOverlay('watch');
              },
              control: (
                <Button variant="ghost" onClick={() => { setOverlay('watch'); }}>
                  <Trans>监听目录</Trans>
                </Button>
              ),
            },
          ]}
          primary={importAction}
        />
      }
      bar={
        <>
        {preferredProjectId === null ? null : <CollectTargetBar quickAdd={collectTarget} />}
        <LibraryFilters
          address={address}
          onChange={setAddress}
          mapNames={mapNames.data ?? []}
          tags={tags.data ?? []}
          savedViews={savedViews}
          hiddenColumns={hiddenColumns}
          onApplySavedView={(view) => {
            applyView(view);
            setLibraryAddress(view.address);
          }}
          onDeleteSavedView={deleteView}
          onSaveView={() => {
            setOverlay('save-view');
          }}
          onConfigureColumns={() => {
            setOverlay('columns');
          }}
          onExport={exportToFile}
          exportButtonProps={
            exportMetadata.isPending ? { disabled: true } : shellAction.buttonProps
          }
          inspectorOpen={collapsed ? undefined : inspectorOpen}
          onToggleInspector={
            collapsed
              ? undefined
              : () => {
                  setInspectorOpen((open) => !open);
                }
          }
        />
        </>
      }
      footer={collapsed ? inspector : undefined}
    >
      <div className="flex min-h-0 min-w-0 flex-1">
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          {remarkError === null ? null : (
            <Alert className="m-4" variant="danger" detail={remarkError}
              onDismiss={() => updateDemo.reset()}
              action={{ label: <Trans>重试保存备注</Trans>, disabled: updateDemo.isPending, onAction: () => {
                if (updateDemo.variables !== undefined) updateDemo.mutate(updateDemo.variables);
              } }}>
              <Trans>备注没有保存。重试会保存到原来的比赛。</Trans>
            </Alert>
          )}
          {tagError === null ? null : (
            <Alert className="m-4" variant="danger" detail={tagError}
              onDismiss={() => {
                tagBatch.reset();
                createTag.reset();
              }}
              action={{ label: <Trans>重试标签操作</Trans>, disabled: tagBusy, onAction: () => {
                if (tagBatch.isError && tagBatch.variables !== undefined) tagBatch.mutate(tagBatch.variables);
                else if (createTag.isError && createTag.variables !== undefined) createTag.mutate(createTag.variables);
              } }}>
              <Trans>标签没有更新。重试会使用原来选择的比赛和标签。</Trans>
            </Alert>
          )}
          {analysisError === null ? null : (
            <Alert
              className="m-4"
              variant="danger"
              onDismiss={() => startAnalysis.reset()}
              action={{
                label: <Trans>重试</Trans>,
                disabled: startAnalysis.isPending,
                onAction: () => {
                  const ids = startAnalysis.variables;
                  if (ids !== undefined) startAnalysis.mutate(ids);
                },
              }}
            >
              {analysisError}
            </Alert>
          )}
          {playbackError === null ? null : (
            <Alert
              className="m-4"
              variant="danger"
              onDismiss={() => launchPlayback.reset()}
              action={{
                label: <Trans>重试回放</Trans>,
                disabled: launchPlayback.isPending,
                onAction: () => {
                  const demoId = launchPlayback.variables;
                  if (demoId !== undefined) launchPlayback.mutate(demoId);
                },
              }}
            >
              {playbackError}
            </Alert>
          )}
          {createProjectError === null ? null : (
            <Alert
              className="m-4"
              variant="danger"
              onDismiss={() => setDismissedCreateError(demoProject.error)}
              action={{ label: <Trans>查看作品</Trans>, onAction: () => void navigate('/projects') }}
              detail={<Trans>若作品已创建，可从作品列表打开并继续添加素材。</Trans>}
            >
              {createProjectError}
            </Alert>
          )}

          {address.view === 'table' ? (
            <LibraryTable
              columns={columns}
              page={list.data}
              loading={list.isLoading}
              error={listError}
              onRetry={() => {
                void list.refetch();
              }}
              hiddenColumns={hiddenColumns}
              sort={sortStateOf(address.sort)}
              onSortChange={(next) => {
                setAddress({ sort: demoSortOf(next) });
              }}
              selected={selected}
              onSelectedChange={setSelected}
              activeDemoId={activeDemoId}
              onRowActivate={(demo) => {
                setActiveDemoId(demo.id);
              }}
              onRowOpenWorkspace={openDemoWorkspace}
              currentPage={address.page}
              onPageChange={(page) => {
                setAddress({ page });
              }}
              filtered={hasActiveFilter(address)}
              onClearFilters={() => {
                setLibraryAddress(clearLibraryFilters(address));
              }}
              emptyActions={emptyActions}
              selectionBar={selectionBar}
            />
          ) : (
            <LibraryCards
              page={list.data}
              loading={list.isLoading}
              error={listError}
              onRetry={() => {
                void list.refetch();
              }}
              activeDemoId={activeDemoId}
              onActivate={(demo) => {
                setActiveDemoId(demo.id);
              }}
              onOpenWorkspace={openDemoWorkspace}
              currentPage={address.page}
              onPageChange={(page) => {
                setAddress({ page });
              }}
              filtered={hasActiveFilter(address)}
              onClearFilters={() => {
                setLibraryAddress(clearLibraryFilters(address));
              }}
              emptyActions={emptyActions}
              cardMenuItems={(demo) => demoOverflowItems(demo, overflowHandlers)}
            />
          )}
        </div>

        {collapsed || !inspectorOpen ? null : inspector}
      </div>

      {/* ── the overlays ───────────────────────────────────────────────── */}

      <ImportDemoDialog
        open={overlay === 'import'}
        onClose={() => {
          setOverlay(null);
          importDemos.reset();
        }}
        onImport={(files) => importDemos.mutateAsync(files)}
        importing={importDemos.isPending}
        error={dataErrorMessage(importDemos.error)}
      />

      <WatchDirectoriesDrawer
        open={overlay === 'watch'}
        onClose={() => {
          setOverlay(null);
          setWatchPaths.reset();
          rescan.reset();
        }}
        status={watch.data}
        loading={watch.isLoading}
        error={dataErrorMessage(watch.error) ?? dataErrorMessage(config.error)}
        onRetry={() => {
          void watch.refetch();
          void config.refetch();
        }}
        actionError={dataErrorMessage(setWatchPaths.error) ?? dataErrorMessage(rescan.error)}
        onRetryAction={() => {
          if (setWatchPaths.isError && setWatchPaths.variables !== undefined) setWatchPaths.mutate(setWatchPaths.variables);
          else rescan.mutate();
        }}
        writeDisabledReason={config.data === undefined ? t`请先读取应用配置` : undefined}
        onAdd={() => {
          setWatchPaths.reset();
          setOverlay('watch-add');
        }}
        onRemove={(path) => {
          rescan.reset();
          if (config.data !== undefined) setWatchPaths.mutate({
            config: config.data, paths: watchPaths.filter((entry) => entry !== path),
          });
        }}
        onRescan={() => {
          setWatchPaths.reset();
          rescan.mutate();
        }}
        busy={watchBusy}
      />

      <AddWatchDirectoryDialog
        open={overlay === 'watch-add'}
        onClose={() => {
          setWatchPaths.reset();
          setOverlay('watch');
        }}
        existingPaths={watchPaths}
        onAdd={(path) => setWatchDirectories([...watchPaths, path])}
        saving={setWatchPaths.isPending}
        error={dataErrorMessage(setWatchPaths.error)}
      />

      <ColumnConfigDialog
        open={overlay === 'columns'}
        onClose={() => {
          setOverlay(null);
        }}
        columns={columns}
        hidden={hiddenColumns}
        onApply={setHiddenColumns}
      />

      <SaveViewDialog
        open={overlay === 'save-view'}
        onClose={() => {
          setOverlay(null);
        }}
        existingNames={savedViews.map((view) => view.name)}
        onSave={(name) => {
          saveView(name, address);
        }}
      />

      {(() => {
        const trimmedTag = newTagDraft.trim();
        const duplicateTag = trimmedTag !== '' && reviewTagList.some(
          (tag) => tag.name.trim().toLowerCase() === trimmedTag.toLowerCase(),
        );
        const submitTag = () => {
          if (trimmedTag === '' || duplicateTag || tagBusy) return;
          void createAndApplyTag(trimmedTag, [...selected]).then(() => {
            setNewTagDraft('');
            setOverlay(null);
          }).catch(() => undefined);
        };
        return (
          <Dialog
            open={overlay === 'create-tag'}
            title={<Trans>新建标签</Trans>}
            confirmLabel={<Trans>创建并应用</Trans>}
            busy={tagBusy}
            confirmDisabled={trimmedTag === '' || duplicateTag}
            confirmDisabledReason={duplicateTag ? t`已经有一个同名的标签` : trimmedTag === '' ? t`请先输入标签名称` : undefined}
            onClose={() => {
              setOverlay(null);
              setNewTagDraft('');
              createTag.reset();
            }}
            onConfirm={submitTag}
          >
            <div className="flex flex-col gap-3">
              <Field
                label={<Trans>标签名称</Trans>}
                {...(duplicateTag ? { error: <Trans>已经有一个同名的标签</Trans> } : {})}
              >
                {(control) => (
                  <Input
                    {...control}
                    value={newTagDraft}
                    disabled={tagBusy}
                    placeholder={t`例如：残局、待剪素材`}
                    invalid={duplicateTag}
                    onChange={(event) => setNewTagDraft(event.target.value)}
                    onKeyDown={(event) => {
                      if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                        event.preventDefault();
                        submitTag();
                      }
                    }}
                  />
                )}
              </Field>
              {createTag.isError ? (
                <Alert variant="danger" onDismiss={() => createTag.reset()}>
                  {dataErrorMessage(createTag.error) ?? t`标签创建失败，请重试`}
                </Alert>
              ) : null}
            </div>
          </Dialog>
        );
      })()}

      <DeleteDemosDialog
        open={deleteTargets !== null}
        onClose={() => {
          setDeleteTargets(null);
          deleteDemos.reset();
        }}
        demos={deleteTargets ?? []}
        onDelete={async () => {
          const targetIds = (deleteTargets ?? []).map((demo) => demo.id);
          if (targetIds.length === 0) return;
          await deleteDemos.mutateAsync(targetIds);
          const deletedSet = new Set(targetIds);
          setSelected((current) => {
            const next = new Set([...current].filter((id) => !deletedSet.has(id)));
            return next.size === current.size ? current : next;
          });
          if (activeDemoId !== null && deletedSet.has(activeDemoId)) setActiveDemoId(null);
        }}
        deleting={deleteDemos.isPending}
        error={dataErrorMessage(deleteDemos.error)}
      />
    </Page>
  );
}
