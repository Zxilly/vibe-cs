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
import { Empty, Skeleton } from '../../../../design/data';
import { Alert, toast } from '../../../../design/feedback';
import { Badge, Button } from '../../../../design/primitives';
import { MatchInspectorPanel } from '../MatchInspectorPanel';
import { NotAnalysedState } from './viewChrome';
import { highlightSelection, matchHighlights } from './highlightModel';
import type { MatchViewModule, MatchViewProps } from '../viewContract';
import {
  capabilityGaps,
  matchupInsight,
  openingKillInsight,
  resolveCitations,
  utilityInsight,
  type CapabilityGap,
  type EvidenceCitation,
} from './reviewModel';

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

/* ── the insight cards ───────────────────────────────────────────────────── */

function InsightCards({
  analysis,
  updateContext,
}: {
  readonly analysis: Parameters<typeof openingKillInsight>[0];
  readonly updateContext: MatchViewProps['updateContext'];
}) {
  const opening = useMemo(() => openingKillInsight(analysis), [analysis]);
  const matchup = useMemo(() => matchupInsight(analysis), [analysis]);
  const utility = useMemo(() => utilityInsight(analysis), [analysis]);
  const gaps = useMemo(() => capabilityGaps(analysis), [analysis]);

  if (opening === null && matchup === null && utility === null && gaps.length === 0) {
    return (
      <Empty
        title={<Trans>这场还推不出结论</Trans>}
        description={<Trans>这场比赛既没有解析出击杀，也没有道具与对位数据。</Trans>}
        actions={
          <Button variant="secondary" onClick={() => updateContext({ view: 'rounds' })}>
            <Trans>逐回合看</Trans>
          </Button>
        }
      />
    );
  }

  return (
    <>
      {opening === null ? null : (
        <InsightCard
          id="opening-kills"
          title={
            <Trans>
              {opening.leaderName} 拿下了 {opening.roundsWithOpening} 个回合里的 {opening.leaderCount} 次首杀
            </Trans>
          }
          detail={<Trans>首杀取每个回合最早的一次击杀事件。</Trans>}
          action={
            <Button
              variant="ghost"
              size="sm"
              onClick={() =>
                updateContext({ view: 'replay', player: opening.leaderId, round: opening.round, tick: opening.tick })
              }
            >
              <Trans>定位到第 {opening.round} 回合的首杀</Trans>
            </Button>
          }
        />
      )}

      {matchup === null ? null : (
        <InsightCard
          id="matchup"
          title={
            <Trans>
              {matchup.playerName} 对位 {matchup.opponentName} 打出 {matchup.kills} 比 {matchup.deaths}
            </Trans>
          }
          detail={<Trans>这场共记录了 {matchup.pairCount} 组对位。</Trans>}
          action={
            <Button
              variant="ghost"
              size="sm"
              onClick={() => updateContext({ view: 'duels', player: matchup.playerId })}
            >
              <Trans>看对位</Trans>
            </Button>
          }
        />
      )}

      {utility === null ? null : (
        <InsightCard
          id="utility"
          title={
            <Trans>
              {utility.playerName} 的道具打出 {utility.damage} 点伤害
            </Trans>
          }
          detail={
            utility.playersFlashed === null ? (
              <Trans>共投出 {utility.throws} 个道具。</Trans>
            ) : (
              <Trans>
                共投出 {utility.throws} 个道具，闪到 {utility.playersFlashed} 人次。
              </Trans>
            )
          }
          action={
            <Button
              variant="ghost"
              size="sm"
              onClick={() => updateContext({ view: 'utility', player: utility.playerId })}
            >
              <Trans>看道具与经济</Trans>
            </Button>
          }
        />
      )}

      {gaps.length === 0 ? null : (
        <details className="border-t border-divider pt-3">
          <summary className="cursor-pointer text-sm text-neutral-600">
            <Trans>不可用的统计（{gaps.length}）</Trans>
          </summary>
          <div className="mt-2 divide-y divide-divider">
            {gaps.map((gap) => <UnavailableCard key={gap.id} gap={gap} />)}
          </div>
        </details>
      )}
    </>
  );
}

function InsightCard({
  id,
  title,
  detail,
  action,
}: {
  readonly id: string;
  readonly title: ReactNode;
  readonly detail: ReactNode;
  readonly action: ReactNode;
}) {
  return (
    <article
      data-insight={id}
      className="border-b border-divider pb-3"
    >
      <h3 className="mb-1 text-sm leading-normal">{title}</h3>
      <p className="text-base leading-relaxed text-neutral-600">{detail}</p>
      <div className="mt-1.5">{action}</div>
    </article>
  );
}

/**
 * The artboard's dashed card — 「…不可用：…不用推算值填空」 — with the service's own
 * sentence in it. Names are spelled out per capability rather than derived from
 * the id: `msg` is a compile-time macro and a helper that formatted these would
 * leave the extractor nothing to read (§10.4 deviation 3).
 */
function UnavailableCard({ gap }: { readonly gap: CapabilityGap }) {
  return (
    <article
      data-insight-gap={gap.id}
      className="py-2 text-base leading-relaxed text-neutral-600"
    >
      <p>
        <CapabilityName gap={gap} />
      </p>
      {gap.reason === null ? (
        <p>
          <Trans>分析结果未提供原因。</Trans>
        </p>
      ) : (
        <p>{gap.reason}</p>
      )}
    </article>
  );
}

function CapabilityName({ gap }: { readonly gap: CapabilityGap }) {
  switch (gap.id) {
    case 'matchups':
      return <Trans>对位统计不可用</Trans>;
    case 'utility_events':
      return <Trans>道具投掷统计不可用</Trans>;
    case 'utility_damage':
      return <Trans>道具伤害归因不可用</Trans>;
    case 'flash_effects':
      return <Trans>闪光效果统计不可用</Trans>;
    case 'purchase_events':
      return <Trans>购买事件统计不可用</Trans>;
    case 'purchase_spend':
      return <Trans>购买金额统计不可用</Trans>;
    default:
      return <Trans>这一项统计不可用</Trans>;
  }
}

/* ── citations ───────────────────────────────────────────────────────────── */

function Citations({
  ids,
  analysis,
  updateContext,
}: {
  readonly ids: readonly string[];
  readonly analysis: Parameters<typeof resolveCitations>[1];
  readonly updateContext: MatchViewProps['updateContext'];
}) {
  const citations = useMemo(() => resolveCitations(ids, analysis), [ids, analysis]);

  if (citations.length === 0) {
    return (
      <p className="text-base leading-relaxed text-neutral-700">
        <Trans>这段点评没有回引证据。</Trans>
      </p>
    );
  }

  return (
    <div className="text-base leading-relaxed text-neutral-700">
      <p>
        <Trans>引用了 {citations.length} 条证据：</Trans>
      </p>
      <ul data-review-citations="" className="mt-1 flex list-none flex-wrap gap-x-3 gap-y-1">
        {citations.map((citation) => (
          <li key={citation.id}>
            <CitationLink citation={citation} updateContext={updateContext} />
          </li>
        ))}
      </ul>
    </div>
  );
}

function CitationLink({
  citation,
  updateContext,
}: {
  readonly citation: EvidenceCitation;
  readonly updateContext: MatchViewProps['updateContext'];
}) {
  if (citation.kind === 'unknown') {
    /* Still listed: the claim is that every id the model was given is shown.
       It is not a link because there is nowhere in this match to go. */
    return (
      <span data-citation="unknown" className="font-mono">
        {citation.id}
      </span>
    );
  }

  const label =
    citation.kind === 'highlight' ? (
      <Trans>
        R{citation.round} · {citation.label}
      </Trans>
    ) : citation.actor === null ? (
      <Trans>第 {citation.round} 回合</Trans>
    ) : citation.target === null ? (
      <Trans>
        R{citation.round} · {citation.actor}
      </Trans>
    ) : (
      <Trans>
        R{citation.round} · {citation.actor} → {citation.target}
      </Trans>
    );

  return (
    <Button
      variant="ghost"
      size="sm"
      data-citation={citation.kind}
      onClick={() =>
        citation.kind === 'highlight'
          ? updateContext({ view: 'highlights', highlight: citation.id, round: citation.round, tick: citation.tick })
          : updateContext({ view: 'replay', round: citation.round, tick: citation.tick, evidence: citation.id })
      }
    >
      {label}
    </Button>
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
