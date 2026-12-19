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

import { Trans } from '@lingui/react/macro';
import { useEffect, useMemo, useState } from 'react';
import { useSearchParams } from 'react-router-dom';

/*
 * Deep imports rather than `data/index.ts`. The barrel is a file every phase-3
 * agent would have to edit at once to re-export their own new hooks, and this
 * phase does not own it; §2.1's layer rule is about layers, not about barrels,
 * so `data/demos` and `data/config` are reached directly. Re-exporting them
 * from the barrel is a收口 step, not a correctness one.
 */
import { useAppConfig } from '../../../data/config';
import {
  useDemo,
  useDemoList,
  useDemoMapNames,
  useDemoMetadata,
  useDemoWatchStatus,
  useReviewTags,
} from '../../../data/demos';
import { dataErrorMessage } from '../../../data/errors';
import { Page, useShellCollapsed } from '../../../design/layout';
import { Button } from '../../../design/primitives';
import { CollectTargetBar, useQuickAddToProject } from '../../../domain/project/quickAdd';
import { taskCenterPath } from '../../../domain/task/useTaskActions';
import type { DemoSummary } from '../../../shared/desktop/viewModels';
import { LibraryCards } from './LibraryCards';
import { LibraryErrorAlerts } from './LibraryErrorAlerts';
import { LibraryFilters } from './LibraryFilters';
import { LibraryInspector } from './LibraryInspector';
import { LibraryOverlays, type LibraryOverlay } from './LibraryOverlays';
import { LibrarySelectionBar } from './LibrarySelectionBar';
import { LibraryTable } from './LibraryTable';
import { LibraryToolbar } from './LibraryToolbar';
import { demoOverflowItems } from './libraryColumns';
import {
  changeLibraryAddress,
  clearLibraryFilters,
  demoSortOf,
  hasActiveFilter,
  libraryDemoQuery,
  readLibraryAddress,
  sortStateOf,
  writeLibraryAddress,
  type LibraryAddress,
} from './libraryQuery';
import { useLibrarySession } from './librarySession';
import { useLibraryActions } from './useLibraryActions';
import { HistoryWorkspace } from './history/HistoryPage';

const NO_DEMOS: readonly DemoSummary[] = [];

export function LibraryPage() {
  const [params, setParams] = useSearchParams();
  if (params.get('view') !== 'steam') return <DemoLibraryPage />;
  const returnToLibrary = () => {
    const next = new URLSearchParams();
    const projectId = params.get('project');
    if (projectId !== null) next.set('project', projectId);
    setParams(next);
  };
  return <HistoryWorkspace onReturnToLibrary={returnToLibrary} />;
}

function DemoLibraryPage() {
  const [params, setParams] = useSearchParams();
  const preferredProjectId = params.get('project');
  const collectTarget = useQuickAddToProject(preferredProjectId);
  const collapsed = useShellCollapsed();

  const address = readLibraryAddress(params);
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- the deps name the address fields the query reads; `address` is rebuilt every render
  const query = useMemo(() => libraryDemoQuery(address), [
    address.search, address.map, address.status, address.source, address.tagId,
    address.sort, address.page,
  ]);

  /* ── reads ─────────────────────────────────────────────────────────────── */

  const list = useDemoList(query, { pollWhilePendingMs: 2_000 });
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
  const [newTagDraft, setNewTagDraft] = useState('');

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

  const actions = useLibraryActions({ query, preferredProjectId, configData: config.data });
  const {
    navigate, demoProject, shellAction, revealPath, deleteDemos, startAnalysis,
    launchPlayback, updateDemo, tagBatch, createTag, exportMetadata, exportToFile,
    analyse, createProject, openDelete, createAndApplyTag, overflowHandlers, columns,
  } = actions;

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

  /* ── the pieces ────────────────────────────────────────────────────────── */

  const importAction = (
    <Button variant="primary" onClick={() => setOverlay('import')}>
      <Trans>导入 Demo</Trans>
    </Button>
  );
  const emptyActions = (
    <>
      {importAction}
      <Button onClick={() => setOverlay('watch')}>
        <Trans>添加目录</Trans>
      </Button>
    </>
  );

  const listError = dataErrorMessage(list.error);
  const tagBusy = tagBatch.isPending || createTag.isPending;
  const reviewTagList = tags.data ?? [];

  const selectionBar = (
    <LibrarySelectionBar
      selected={selected}
      startingAnalysis={startAnalysis.isPending}
      creatingProject={demoProject.pending}
      tagBusy={tagBusy}
      reviewTagList={reviewTagList}
      onAnalyseSelected={() => analyse([...selected])}
      onClearSelection={() => setSelected(new Set<string>())}
      onCreateProject={() => createProject(selectedDemos)}
      onAddTagToSelected={(tagId) => {
        tagBatch.mutate({
          demo_ids: [...selected],
          set_match_source: false,
          match_source: null,
          add_tag_ids: [tagId],
          remove_tag_ids: [],
        });
      }}
      onRemoveTagFromSelected={(tagId) => {
        tagBatch.mutate({
          demo_ids: [...selected],
          set_match_source: false,
          match_source: null,
          add_tag_ids: [],
          remove_tag_ids: [tagId],
        });
      }}
      onOpenCreateTag={() => {
        createTag.reset();
        setNewTagDraft('');
        setOverlay('create-tag');
      }}
      onDeleteSelected={() => openDelete(selectedDemos)}
    />
  );

  const inspector = (
    <LibraryInspector
      demo={activeDemo}
      metadata={activeMetadata.data}
      loading={activeDetail.isLoading}
      error={dataErrorMessage(activeDetail.error)}
      onRetry={() => void activeDetail.refetch()}
      analysing={activeDemo?.lifecycle_status === 'analyzing'}
      startingAnalysis={startAnalysis.isPending}
      startingPlayback={launchPlayback.isPending}
      // A project sent the user here to collect clips (`?project=`), or they
      // came on their own: the same match workspace, named for the job.
      workspaceLabel={
        preferredProjectId === null ? <Trans>打开比赛工作区</Trans> : <Trans>从 Demo 创建剪辑</Trans>
      }
      onOpenWorkspace={() => { if (activeDemo !== undefined) openDemoWorkspace(activeDemo); }}
      onAnalyse={() => { if (activeDemo !== undefined) analyse([activeDemo.id]); }}
      onViewAnalysis={() => { if (activeDemo !== undefined) void navigate(taskCenterPath({ demoId: activeDemo.id })); }}
      onViewFailure={() => { if (activeDemo !== undefined) void navigate(taskCenterPath({ demoId: activeDemo.id })); }}
      onPlay={() => { if (activeDemo !== undefined) launchPlayback.mutate(activeDemo.id); }}
      onReveal={() => { if (activeDemo !== undefined) revealPath(activeDemo.path); }}
      revealButtonProps={shellAction.buttonProps}
      onCreateProject={() => { if (activeDemo !== undefined) createProject([activeDemo]); }}
      creatingProject={demoProject.pending}
      onDelete={() => { if (activeDemo !== undefined) openDelete([activeDemo]); }}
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
        <LibraryToolbar
          loadingMeta={list.isPending || watch.isPending}
          totalDemos={list.data?.total}
          watchRootCount={watch.data?.roots.length}
          view={address.view}
          onChangeView={(view) => setAddress({ view })}
          onOpenSteam={openSteam}
          onOpenWatch={() => setOverlay('watch')}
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
            onSaveView={() => setOverlay('save-view')}
            onConfigureColumns={() => setOverlay('columns')}
            onExport={exportToFile}
            exportButtonProps={
              exportMetadata.isPending ? { disabled: true } : shellAction.buttonProps
            }
            inspectorOpen={collapsed ? undefined : inspectorOpen}
            onToggleInspector={
              collapsed ? undefined : () => setInspectorOpen((open) => !open)
            }
          />
        </>
      }
      footer={collapsed ? inspector : undefined}
    >
      <div className="flex min-h-0 min-w-0 flex-1">
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          <LibraryErrorAlerts actions={actions} />

          {address.view === 'table' ? (
            <LibraryTable
              columns={columns}
              page={list.data}
              loading={list.isLoading}
              error={listError}
              onRetry={() => void list.refetch()}
              hiddenColumns={hiddenColumns}
              sort={sortStateOf(address.sort)}
              onSortChange={(next) => setAddress({ sort: demoSortOf(next) })}
              selected={selected}
              onSelectedChange={setSelected}
              activeDemoId={activeDemoId}
              onRowActivate={(demo) => setActiveDemoId(demo.id)}
              onRowOpenWorkspace={openDemoWorkspace}
              currentPage={address.page}
              onPageChange={(page) => setAddress({ page })}
              filtered={hasActiveFilter(address)}
              onClearFilters={() => setLibraryAddress(clearLibraryFilters(address))}
              emptyActions={emptyActions}
              selectionBar={selectionBar}
            />
          ) : (
            <LibraryCards
              page={list.data}
              loading={list.isLoading}
              error={listError}
              onRetry={() => void list.refetch()}
              activeDemoId={activeDemoId}
              onActivate={(demo) => setActiveDemoId(demo.id)}
              onOpenWorkspace={openDemoWorkspace}
              currentPage={address.page}
              onPageChange={(page) => setAddress({ page })}
              filtered={hasActiveFilter(address)}
              onClearFilters={() => setLibraryAddress(clearLibraryFilters(address))}
              emptyActions={emptyActions}
              cardMenuItems={(demo) => demoOverflowItems(demo, overflowHandlers)}
            />
          )}
        </div>

        {collapsed || !inspectorOpen ? null : inspector}
      </div>

      <LibraryOverlays
        overlay={overlay}
        setOverlay={setOverlay}
        address={address}
        hiddenColumns={hiddenColumns}
        setHiddenColumns={setHiddenColumns}
        savedViews={savedViews}
        saveView={saveView}
        reviewTagList={reviewTagList}
        selected={selected}
        setSelected={setSelected}
        activeDemoId={activeDemoId}
        setActiveDemoId={setActiveDemoId}
        newTagDraft={newTagDraft}
        setNewTagDraft={setNewTagDraft}
        configData={config.data}
        configError={config.error}
        onRetryConfig={() => void config.refetch()}
        watchStatus={watch.data}
        watchLoading={watch.isLoading}
        watchError={watch.error}
        onRetryWatch={() => void watch.refetch()}
        actions={actions}
      />
    </Page>
  );
}
