/* Match conclusions and model commentary. */

import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { LoaderCircle } from 'lucide-react';
import { useMemo, type ReactNode } from 'react';

import { dataErrorMessage } from '../../../../data/errors';
import {
  analysisIsMissing,
  useGenerateMatchReview,
  useMatchAnalysis,
} from '../../../../data/match';
import { Skeleton } from '../../../../design/data';
import { Alert, toast } from '../../../../design/feedback';
import { Badge, Button } from '../../../../design/primitives';
import { MatchInspectorPanel } from '../MatchInspectorPanel';
import { NotAnalysedState } from './viewChrome';
import { highlightSelection, matchHighlights } from './highlightModel';
import type { MatchViewModule, MatchViewProps } from '../viewContract';
import { Citations, InsightCards } from './reviewInsights';
import { openingKillInsight } from './reviewModel';

/* ── the body ────────────────────────────────────────────────────────────── */

function ReviewBody({ demoId, context, updateContext }: MatchViewProps) {
  const id = demoId === '' ? null : demoId;
  const analysis = useMatchAnalysis(id);
  const review = useGenerateMatchReview();

  const generateReview = () => {
    if (id === null) return;
    review.mutate(
      {
        demoId: id,
        request: { scope: 'match', player_id: context.player, highlight_ids: [], tone: 'analytical' },
      },
      {
        onError: (error) => {
          toast.error(t`生成 AI 点评失败`, {
            description: dataErrorMessage(error) ?? t`服务没有给出原因`,
          });
        },
      },
    );
  };

  if (analysisIsMissing(analysis.error)) {
    return (
      <Frame state="empty">
        <NotAnalysedState demoId={demoId} />
      </Frame>
    );
  }

  return (
    <Frame>
      <header className="flex min-h-[var(--h-bar)] flex-none flex-wrap items-center gap-2.5 border-b border-divider px-3.5 py-2">
        <Heading>
          <Trans>结论</Trans>
        </Heading>
        <div className="flex-1" aria-hidden="true" />
        <Button
          variant="primary"
          size="sm"
          disabled={id === null || analysis.data === undefined || review.isPending}
          {...(id === null
            ? { disabledReason: t`还没有打开一场比赛` }
            : analysis.data === undefined
              ? { disabledReason: t`等待比赛分析加载完成` }
              : review.isPending
                ? { disabledReason: t`正在生成 AI 点评` }
                : {})}
          onClick={generateReview}
        >
          {review.isPending ? (
            <LoaderCircle aria-hidden="true" className="size-3.5 shrink-0 animate-spin" />
          ) : null}
          {review.isPending ? <Trans>正在生成…</Trans> : <Trans>生成 AI 点评</Trans>}
        </Button>
      </header>

      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto @min-[720px]/review:flex-row @min-[720px]/review:overflow-hidden">
        <section
          data-review-insights=""
          aria-label={t`自动洞察`}
          className="flex min-w-0 flex-none flex-col gap-3 border-b border-divider p-4 @min-[720px]/review:min-h-0 @min-[720px]/review:flex-1 @min-[720px]/review:overflow-y-auto @min-[720px]/review:overscroll-y-contain @min-[720px]/review:border-r @min-[720px]/review:border-b-0"
        >
          <Heading>
            <Trans>自动洞察</Trans>
          </Heading>
          {analysis.isPending ? (
            <>
              <Skeleton width="88%" />
              <Skeleton width="72%" />
              <Skeleton width="80%" />
            </>
          ) : (
            <InsightCards analysis={analysis.data} updateContext={updateContext} />
          )}
        </section>

        <section
          data-review-commentary=""
          aria-label={t`AI 点评`}
          className="flex min-w-0 flex-none flex-col gap-3 p-4 @min-[720px]/review:min-h-0 @min-[720px]/review:flex-1 @min-[720px]/review:overflow-y-auto @min-[720px]/review:overscroll-y-contain"
        >
          <div className="flex items-center gap-2">
            <Heading>
              <Trans>AI 点评</Trans>
            </Heading>
            <Badge variant="neutral">
              <Trans>语气：专业</Trans>
            </Badge>
          </div>

          {review.error === null || review.error === undefined ? null : (
            <Alert
              variant="danger"
              action={{ label: <Trans>重试</Trans>, onAction: generateReview, disabled: review.isPending }}
            >
              <Trans>生成点评失败：{dataErrorMessage(review.error) ?? t`服务没有给出原因`}</Trans>
            </Alert>
          )}

          {review.isPending ? (
            <p role="status" className="text-base leading-normal text-neutral-600"><Trans>正在生成点评…</Trans></p>
          ) : review.data === undefined && review.error == null ? (
            <p className="text-base leading-relaxed text-neutral-600">
              <Trans>
                还没有点评。连接模型后即可生成。
              </Trans>
            </p>
          ) : review.data === undefined ? null : (
            <>
              <p className="max-w-[75ch] whitespace-pre-wrap break-words text-base leading-relaxed">
                {review.data.commentary}
              </p>
              <Citations
                ids={review.data.evidence_ids ?? []}
                analysis={analysis.data}
                updateContext={updateContext}
              />
              <p className="text-base leading-normal text-neutral-600">
                <Trans>
                  由 {review.data.provider} 的 {review.data.model} 生成。
                </Trans>
                {review.data.cached ? (
                  <>
                    {' '}
                    <Trans>已复用同一批证据的上次点评。</Trans>
                  </>
                ) : null}
              </p>
            </>
          )}
        </section>
      </div>
    </Frame>
  );
}

/* ── the Inspector ───────────────────────────────────────────────────────── */

function ReviewInspector({
  demoId,
  context,
  updateContext,
  addToVideo,
  collapsed,
}: MatchViewProps) {
  const id = demoId === '' ? null : demoId;
  const analysis = useMatchAnalysis(id);
  const opening = useMemo(() => openingKillInsight(analysis.data), [analysis.data]);

  const selectedHighlight = context.highlight === null
    ? null
    : matchHighlights(analysis.data).find((entry) => entry.id === context.highlight) ?? null;
  const reviewAddToVideo = selectedHighlight === null && !addToVideo.disabled
    ? {
        ...addToVideo,
        disabled: true,
        disabledReason: t`复盘视图没有可录制的片段范围，请到高光或 2D 回放中选段后再加入作品`,
      }
    : addToVideo;

  return (
    <MatchInspectorPanel
      title={<Trans>自动洞察</Trans>}
      summary={
        opening !== null
          ? <Trans>{opening.leaderName} · {opening.leaderCount} 次首杀</Trans>
          : <Trans>自动洞察</Trans>
      }
      addToVideo={reviewAddToVideo}
      selection={selectedHighlight === null ? undefined : highlightSelection(selectedHighlight)}
      hideAddAction={selectedHighlight === null}
      collapsed={collapsed}
    >
      <div className="flex flex-col gap-3 text-sm">
        {opening !== null ? (
          <section data-review-default-insight="" className="border border-accent-300 bg-accent-100 p-3">
            <h3 className="font-heading text-lg">
              <Trans>
                {opening.leaderName} 拿下了 {opening.roundsWithOpening} 个回合里的 {opening.leaderCount} 次首杀
              </Trans>
            </h3>
            <p className="mt-1 text-base leading-normal text-neutral-700">
              <Trans>首杀指每回合的第一次击杀。</Trans>
            </p>
            <Button
              className="mt-2"
              variant="secondary"
              size="sm"
              onClick={() =>
                updateContext({
                  view: 'replay',
                  player: opening.leaderId,
                  round: opening.round,
                  tick: opening.tick,
                })
              }
            >
              <Trans>定位到第 {opening.round} 回合的首杀</Trans>
            </Button>
          </section>
        ) : (
          <p className="text-base leading-normal text-neutral-700">
            <Trans>这场还推不出结论</Trans>
          </p>
        )}
      </div>
    </MatchInspectorPanel>
  );
}

/* ── frame ───────────────────────────────────────────────────────────────── */

/**
 * Same probes as `viewChrome.tsx`'s `ViewFrame` — see the note on 高光's frame.
 */
function Frame({ state = 'ready', children }: { readonly state?: string; readonly children: ReactNode }) {
  return (
    <section
      data-match-view="review"
      data-match-view-state={state}
      className="@container/review m-4 flex min-h-0 min-w-0 flex-1 flex-col border border-divider min-[1400px]:m-6"
    >
      {children}
    </section>
  );
}

function Heading({ children, level = 2 }: { readonly children: ReactNode; readonly level?: 2 | 3 }) {
  const Tag = level === 2 ? 'h2' : 'h3';
  return <Tag className="text-sm font-medium">{children}</Tag>;
}

export const ReviewView: MatchViewModule = {
  id: 'review',
  inspectorMode: 'persistent',
  Body: ReviewBody,
  Inspector: ReviewInspector,
};
