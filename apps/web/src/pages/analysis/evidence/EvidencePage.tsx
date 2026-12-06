/* Evidence and annotations share URL filters and selection. Reads and writes
 * use data modules; the Inspector follows the active view and visible result. */

import { t } from '@lingui/core/macro';
import { useLingui } from '@lingui/react';
import { Trans } from '@lingui/react/macro';
import { Search } from 'lucide-react';
import { useEffect, useState, type FormEvent } from 'react';
import { useNavigate, useSearchParams } from 'react-router-dom';

import { evidenceIndexState, unsupportedEvidenceFilters } from '../../../data/evidence';
import { useEvidenceAnnotations, useEvidenceSearch } from '../../../data/evidence';
import { dataErrorMessage } from '../../../data/errors';
import { useCreateMatchAnnotation, useDeleteMatchAnnotation, useUpdateMatchAnnotation } from '../../../data/match';
import { collectedClipRange, type ProjectCollectedClip } from '../../../domain/project/collectedClip';
import { Empty } from '../../../design/data';
import { Alert, Dialog, toast } from '../../../design/feedback';
import { Page, SelectionBar, Toolbar, useCollapsed } from '../../../design/layout';
import { Button, InputGroup, InputGroupAddon, InputGroupInput, Seg } from '../../../design/primitives';
import { CS2_TICK_RATE, EVIDENCE_KIND } from '../../../domain/match';
import type { EvidenceAnnotation, EvidenceSearchItem } from '../../../shared/desktop/dto';
import { EvidenceAnnotationDetail } from './EvidenceAnnotationDetail';
import { EvidenceAnnotations } from './EvidenceAnnotations';
import { EvidenceConditions } from './EvidenceConditions';
import { EvidenceDetail } from './EvidenceDetail';
import { EvidenceEmpty } from './EvidenceEmpty';
import { EvidenceResults } from './EvidenceResults';
import { conditionSummaryText } from './conditionSummary';
import { evidenceEventLabel } from './evidenceEventLabel';
import { evidenceKindOf } from './evidenceItems';
import { AddToProjectDialog } from '../../../domain/project/AddToProjectDialog';
import { CollectTargetBar, useQuickAddToProject } from '../../../domain/project/quickAdd';
import {
  ANNOTATION_STATES,
  EVIDENCE_PAGE_SIZE,
  EVIDENCE_VIEWS,
  RECENT_WINDOW_DAYS,
  activeConditions,
  clearedConditions,
  isoDaysAgo,
  readEvidenceSearch,
  toEvidenceQuery,
  writeEvidenceSearch,
  type AnnotationStateFilter,
  type EvidenceSearchState,
  type EvidenceView,
} from './evidenceSearchParams';

export function EvidencePage() {
  const { i18n } = useLingui();
  const [params, setParams] = useSearchParams();
  const navigate = useNavigate();
  const collapsed = useCollapsed(undefined);
  const [pendingClip, setPendingClip] = useState<ProjectCollectedClip | null>(null);
  const quickAdd = useQuickAddToProject(null);
  const collect = (clip: ProjectCollectedClip) => {
    if (!quickAdd.add([clip])) setPendingClip(clip);
  };

  const state = readEvidenceSearch(params);
  /* No `useMemo`: TanStack hashes a query key by value, so a fresh object per
     render is the same cache entry. Memoising it would only add a dependency
     list that has to be kept in step with `EvidenceSearchState`. */
  const searchQuery = toEvidenceQuery(state);

  /* The search runs in both views. Its `availability` block is what the top bar
     counts — 「248 场比赛 · 1 284 632 条规范化证据」 — so the annotations view
     would otherwise have to state a number it cannot know. */
  const search = useEvidenceSearch(searchQuery);
  const annotationState: AnnotationStateFilter = state.annotationState ?? 'all';
  const annotations = useEvidenceAnnotations(
    {
      ...(state.q === '' ? {} : { q: state.q }),
      ...(annotationState === 'all' ? {} : { state: annotationState }),
      page: state.page,
      page_size: EVIDENCE_PAGE_SIZE,
    },
    { enabled: state.view === 'annotations' },
  );

  const commit = (next: EvidenceSearchState) => {
    setParams(writeEvidenceSearch(next));
  };

  const availability = search.data?.availability;
  const rows = search.data?.items ?? [];
  const requestedRow = rows.find((row) => row.evidence_id === state.evidenceId) ?? null;
  // A persistent inspector should describe the result set immediately. The
  // first visible row is a focus fallback only: it does not write the URL or
  // turn on the explicit-selection action bar.
  const activeRow = requestedRow ?? rows[0] ?? null;
  const hasExplicitSelection = state.evidenceId !== '' && requestedRow !== null;
  const conditions = activeConditions(state);
  const dateGap = availability
    ? unsupportedEvidenceFilters(availability).find((gap) => gap.field === 'match_date')
    : undefined;

  const annotationRows = annotations.data?.items ?? [];
  const activeAnnotation =
    annotationRows.find((annotation) => annotation.id === state.annotationId)
    ?? annotationRows[0]
    ?? null;

  /* The notes on the current hit, for the 证据 face's Inspector. Same cache
     family as the list, so a write on either face refreshes both. */
  const rowNotes = useEvidenceAnnotations(
    { evidence_id: activeRow?.evidence_id ?? '', page: 1, page_size: EVIDENCE_PAGE_SIZE },
    { enabled: state.view === 'evidence' && activeRow !== null },
  );
  const createNote = useCreateMatchAnnotation();
  const updateNote = useUpdateMatchAnnotation();
  const deleteNote = useDeleteMatchAnnotation();
  const [mutatingNoteId, setMutatingNoteId] = useState<string | null>(null);
  const [deletingAnnotation, setDeletingAnnotation] = useState<EvidenceAnnotation | null>(null);

  const [annotationDraft, setAnnotationDraft] = useState(state.q);
  const [annotationDraftOf, setAnnotationDraftOf] = useState(state.q);
  if (annotationDraftOf !== state.q) {
    setAnnotationDraftOf(state.q);
    setAnnotationDraft(state.q);
  }

  const toggleReviewState = (annotation: EvidenceAnnotation) => {
    setMutatingNoteId(annotation.id);
    updateNote.mutate(
      {
        id: annotation.id,
        body: annotation.body,
        tags: annotation.tags,
        reviewState: annotation.review_state === 'open' ? 'resolved' : 'open',
      },
      {
        onSuccess: () => {
          toast.success(annotation.review_state === 'open' ? t`已标记为已处理` : t`已重新打开注释`);
        },
        onSettled: () => setMutatingNoteId(null),
      },
    );
  };

  const editAnnotation = (
    annotation: EvidenceAnnotation,
    body: string,
    tags: readonly string[] = annotation.tags,
  ) => {
    setMutatingNoteId(annotation.id);
    return updateNote.mutateAsync(
      {
        id: annotation.id,
        body,
        tags,
        reviewState: annotation.review_state,
      },
    ).then(
      (result) => {
        toast.success(t`已更新注释`);
        setMutatingNoteId(null);
        return result;
      },
      (error) => {
        setMutatingNoteId(null);
        throw error;
      },
    );
  };

  const confirmDeleteAnnotation = () => {
    if (deletingAnnotation === null || deleteNote.isPending) return;
    const target = deletingAnnotation;
    setMutatingNoteId(target.id);
    deleteNote.mutate(target.id, {
      onSuccess: () => {
        setDeletingAnnotation(null);
        toast.success(t`已删除注释`);
      },
      onError: () => {
        setDeletingAnnotation(null);
      },
      onSettled: () => setMutatingNoteId(null),
    });
  };

  const clearSelection = () => commit({ ...state, evidenceId: '' });

  /* Esc drops an explicit selection, the way it closes anything else a click
     opened. Not while the add-to-project dialog is up: that Esc is its. */
  useEffect(() => {
    if (!hasExplicitSelection || pendingClip !== null) return undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      setParams(writeEvidenceSearch({ ...readEvidenceSearch(params), evidenceId: '' }));
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [hasExplicitSelection, pendingClip, params, setParams]);

  const openWorkspace = (row: EvidenceSearchItem, view: 'overview' | 'replay') => {
    /* §4.4: the workspace reads its whole context off the query string, so a
       jump from here is a URL and not a store write. */
    const target = new URLSearchParams({
      view,
      round: String(row.round),
      tick: String(row.tick),
      evidence: row.evidence_id,
    });
    void navigate(`/match/${encodeURIComponent(row.demo_id)}?${target.toString()}`);
  };

  const openAnnotation = (annotation: EvidenceAnnotation) => {
    const target = new URLSearchParams({
      view: 'review',
      round: String(annotation.round),
      tick: String(annotation.tick),
      evidence: annotation.evidence_id,
      tab: 'annotations',
    });
    void navigate(`/match/${encodeURIComponent(annotation.demo_id)}?${target.toString()}`);
  };

  const rowAddDisabledReason = (row: EvidenceSearchItem): string | undefined => {
    if (quickAdd.pending) return t`正在加入作品`;
    if (row.actor_id === null && row.target_id === null) {
      return t`这条证据没有归属选手，请先在 2D 回放中选段后再加入作品`;
    }
    return undefined;
  };

  const collectedClip = (row: EvidenceSearchItem): ProjectCollectedClip => {
    const eventLabel = evidenceEventLabel(row);
    const what = i18n._(eventLabel ?? EVIDENCE_KIND[evidenceKindOf(row)].label);
    const subject = row.actor_name ?? row.actor_id ?? row.demo_display_name;
    const target = row.target_name ?? row.target_id;
    return evidenceCollectedClip(row, target === null ? `${subject} · ${what}` : `${subject} → ${target} · ${what}`);
  };

  const searchError = dataErrorMessage(search.error);
  const annotationsError = dataErrorMessage(annotations.error);
  const updateError = dataErrorMessage(updateNote.error) ?? dataErrorMessage(deleteNote.error);
  const notesReadError = dataErrorMessage(rowNotes.error);
  const activeRowAddDisabledReason = activeRow === null ? undefined : rowAddDisabledReason(activeRow);

  const detail =
    state.view === 'evidence' ? activeRow === null ? null : (
      <EvidenceDetail
        row={activeRow}
        onOpenWorkspace={(row) => openWorkspace(row, 'overview')}
        onLocate={(row) => openWorkspace(row, 'replay')}
        onAddToVideo={(row) => collect(collectedClip(row))}
        addDisabledReason={activeRowAddDisabledReason}
        notes={rowNotes.data?.items ?? []}
        notesLoading={rowNotes.isPending && rowNotes.fetchStatus !== 'idle'}
        {...(notesReadError === null ? {} : {
          notesReadError: { message: notesReadError, onRetry: () => void rowNotes.refetch() },
        })}
        onCreateNote={(row, body) =>
          createNote.mutateAsync({
            demo_id: row.demo_id,
            evidence_id: row.evidence_id,
            round: row.round,
            tick: row.tick,
            body,
            tags: [],
          }).then((result) => {
            toast.success(t`已添加注释`);
            return result;
          })
        }
        createPending={createNote.isPending}
        onToggleNoteState={toggleReviewState}
        onEditNote={(note, body) => editAnnotation(note, body)}
        onDeleteNote={(note) => setDeletingAnnotation(note)}
        mutatingNoteId={mutatingNoteId}
        noteError={dataErrorMessage(createNote.error)}
        onDismissNoteError={() => createNote.reset()}
      />
    ) : activeAnnotation === null ? null : (
      <EvidenceAnnotationDetail
        annotation={activeAnnotation}
        onOpenWorkspace={openAnnotation}
        onToggleReviewState={toggleReviewState}
        togglePending={updateNote.isPending}
        onEdit={(annotation, body, tags) => editAnnotation(annotation, body, tags)}
        onDelete={(annotation) => setDeletingAnnotation(annotation)}
        deletePending={deleteNote.isPending}
      />
    );

  const submitAnnotationSearch = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    commit({ ...state, q: annotationDraft.trim(), page: 1, annotationId: '' });
  };

  return (
    <Page
      scroll={false}
      toolbar={
        <Toolbar
          title={<Trans>证据检索</Trans>}
          meta={
            availability === undefined ? null : (
              <Trans>
                {availability.indexed_demos} 场比赛 · {availability.indexed_items} 条证据
              </Trans>
            )
          }
        >
          <Seg
            name="evidence-view"
            value={state.view}
            options={EVIDENCE_VIEWS.map((view) => ({
              value: view,
              label: view === 'annotations' ? <Trans>注释</Trans> : <Trans>证据</Trans>,
            }))}
            onChange={(view: EvidenceView) => commit({ ...state, view, page: 1 })}
            aria-label={t`证据检索视图`}
          />
        </Toolbar>
      }
      bar={
        state.view === 'evidence' ? (
          <EvidenceConditions
            state={state}
            onChange={commit}
            // oxlint-disable-next-line react/purity -- relative dates read the clock at render, as they always have
            recentFrom={isoDaysAgo(new Date(), RECENT_WINDOW_DAYS)}
            {...(dateGap === undefined
              ? {}
              : {
                  dateDisabledReason:
                    dateGap.reason ?? t`这批证据没有比赛日期，无法按时间筛选`,
                })}
            summary={
              search.data === undefined ? null : (
                <Trans>命中 {search.data.total} 条 · 排序：时间倒序</Trans>
              )
            }
          />
        ) : (
          <div
            data-annotation-filters=""
            className="flex flex-none flex-wrap items-center gap-2 border-b border-divider bg-surface-chrome px-4 py-2 lg:px-6"
          >
            <Seg
              name="annotation-state"
              size="sm"
              aria-label={t`注释状态`}
              value={annotationState}
              options={ANNOTATION_STATES.map((value) => ({
                value,
                label: value === 'all'
                  ? <Trans>全部</Trans>
                  : value === 'open'
                    ? <Trans>待处理</Trans>
                    : <Trans>已处理</Trans>,
              }))}
              onChange={(next) => commit({ ...state, annotationState: next === 'all' ? undefined : next, page: 1, annotationId: '' })}
            />
            <form className="flex min-w-48 flex-1 items-center gap-2" onSubmit={submitAnnotationSearch}>
              <div className="min-w-40 flex-1">
                <InputGroup ground="bg">
                  <InputGroupAddon>
                    <Search strokeWidth={1.5} />
                  </InputGroupAddon>
                  <InputGroupInput
                    type="search"
                    value={annotationDraft}
                    onChange={(event) => setAnnotationDraft(event.target.value)}
                    aria-label={t`检索注释`}
                    placeholder={t`搜索注释内容或比赛`}
                  />
                </InputGroup>
              </div>
              <Button type="submit" size="sm" variant="secondary">
                <Trans>检索</Trans>
              </Button>
              {state.q !== '' || annotationState !== 'all' ? (
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  onClick={() => commit({ ...state, q: '', annotationState: undefined, page: 1, annotationId: '' })}
                >
                  <Trans>清空筛选</Trans>
                </Button>
              ) : null}
            </form>
          </div>
        )
      }
      footer={
        collapsed ? (
          detail
        ) : state.view !== 'evidence' || !hasExplicitSelection || activeRow === null ? null : (
          <SelectionBar
            summary={<Trans>已选 1 条证据</Trans>}
            primary={
              <Button
                variant="secondary"
                size="sm"
                disabled={activeRowAddDisabledReason !== undefined}
                {...(activeRowAddDisabledReason === undefined ? {} : { disabledReason: activeRowAddDisabledReason })}
                onClick={() => collect(collectedClip(activeRow))}
              >
                <Trans>加入作品</Trans>
              </Button>
            }
          >
            <Button variant="secondary" size="sm" onClick={clearSelection}>
              <Trans>清空选择</Trans>
            </Button>
          </SelectionBar>
        )
      }
    >
      <>
      {state.view === 'evidence' ? <CollectTargetBar quickAdd={quickAdd} /> : null}
      {updateError === null ? null : (
        <Alert
          className="mx-4 mt-4"
          variant="danger"
          onDismiss={() => {
            updateNote.reset();
            deleteNote.reset();
          }}
        >
          <Trans>注释没有改成功：{updateError}</Trans>
        </Alert>
      )}
      <div className="flex min-h-0 min-w-0 flex-1">
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          {state.view === 'evidence' ? (
            <EvidenceResults
              rows={rows}
              perspective={{ player: state.player }}
              total={search.data?.total ?? 0}
              page={state.page}
              onPageChange={(page) => commit({ ...state, page })}
              activeId={activeRow?.evidence_id ?? ''}
              /* Pressing the selected row again releases it — the button says
                 `aria-pressed`, so it toggles. */
              onSelect={(row) =>
                commit({ ...state, evidenceId: row.evidence_id === state.evidenceId ? '' : row.evidence_id })
              }
              onLocate={(row) => openWorkspace(row, 'replay')}
              onAddToVideo={(row) => collect(collectedClip(row))}
              addDisabledReason={quickAdd.pending ? t`正在加入作品` : undefined}
              rowAddDisabledReason={rowAddDisabledReason}
              loading={search.isPending}
              {...(searchError === null
                ? {}
                : { error: { message: searchError, onRetry: () => void search.refetch() } })}
              empty={
                availability === undefined ? null : (
                  <EvidenceEmpty
                    indexState={evidenceIndexState(availability)}
                    indexedItems={availability.indexed_items}
                    indexedDemos={availability.indexed_demos}
                    totalAnalyses={availability.total_analyses}
                    conditions={conditions}
                    conditionSummary={conditionSummaryText(conditions)}
                    onRetry={() => void search.refetch()}
                    {...(conditions.length === 0
                      ? {}
                      : { onClearConditions: () => commit(clearedConditions(state)) })}
                  />
                )
              }
            />
          ) : (
            <EvidenceAnnotations
              rows={annotationRows}
              total={annotations.data?.total ?? 0}
              page={state.page}
              onPageChange={(page) => commit({ ...state, page })}
              activeId={activeAnnotation?.id ?? ''}
              onSelect={(annotation) => commit({ ...state, annotationId: annotation.id })}
              onOpen={openAnnotation}
              onToggleReviewState={toggleReviewState}
              togglePending={updateNote.isPending}
              onEdit={(annotation, body, tags) => editAnnotation(annotation, body, tags)}
              onDelete={(annotation) => setDeletingAnnotation(annotation)}
              mutatingId={mutatingNoteId}
              deletePending={deleteNote.isPending}
              loading={annotations.isPending}
              {...(annotationsError === null
                ? {}
                : {
                    error: {
                      message: annotationsError,
                      onRetry: () => void annotations.refetch(),
                    },
                  })}
              empty={
                <Empty
                  className="m-7"
                  title={<Trans>还没有注释</Trans>}
                  description={
                    <Trans>
                      选择事件并添加注释，即可在这里检索。
                    </Trans>
                  }
                  actions={
                    <Button variant="secondary" onClick={() => commit({ ...state, view: 'evidence', page: 1 })}>
                      <Trans>回到证据视图</Trans>
                    </Button>
                  }
                />
              }
            />
          )}
        </div>
        {collapsed ? null : detail}
      </div>
      <AddToProjectDialog
        open={pendingClip !== null}
        clips={pendingClip === null ? [] : [pendingClip]}
        onClose={() => setPendingClip(null)}
        onAdded={(project) => quickAdd.retarget(project, 1)}
      />
      <Dialog
        open={deletingAnnotation !== null}
        tone="destructive"
        title={<Trans>删除这条注释？</Trans>}
        confirmLabel={<Trans>删除</Trans>}
        busy={deleteNote.isPending}
        onConfirm={confirmDeleteAnnotation}
        onClose={() => setDeletingAnnotation(null)}
      >
        <p className="text-base leading-normal text-neutral-700">
          {deletingAnnotation === null ? null : (
            <Trans>删除后无法撤销：{deletingAnnotation.body}</Trans>
          )}
        </p>
      </Dialog>
      </>
    </Page>
  );
}

/** Point-event clips receive a symmetric 2s window around their tick so they are
 *  immediately recordable without tripping the `endTick <= startTick` guard. */
const POINT_EVENT_PADDING_SECONDS = 2;

/** The clip a hit becomes. `label` is the row's own words — 「Kael → Corvin ·
 *  击杀」 — because it is what the project's clip list and the undo history
 *  will print. */
function evidenceCollectedClip(row: EvidenceSearchItem, label: string): ProjectCollectedClip {
  const tickRate = CS2_TICK_RATE;
  const paddingTicks = Math.round(POINT_EVENT_PADDING_SECONDS * tickRate);
  const startTick = row.end_tick > row.tick ? row.tick : Math.max(0, row.tick - paddingTicks);
  const endTick = row.end_tick > row.tick ? row.end_tick : row.tick + paddingTicks;
  const range = collectedClipRange({ startTick, endTick, tickRate });
  const durationSeconds = range === null ? null : range.recordingEnd - range.recordingStart;
  return {
    id: `${row.demo_id}:evidence:${row.evidence_id}`,
    demoId: row.demo_id,
    matchLabel: row.demo_display_name,
    kind: 'evidence',
    label,
    round: row.round,
    playerId: row.actor_id ?? row.target_id,
    playerName: row.actor_name ?? row.target_name,
    tickRate,
    highlightId: row.source_kind === 'highlight' ? row.source_id : null,
    evidenceId: row.evidence_id,
    startTick,
    endTick,
    durationSeconds,
    addedAt: new Date().toISOString(),
  };
}
