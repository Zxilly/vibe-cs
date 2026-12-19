import { Trans } from '@lingui/react/macro';
import { useMemo, type ReactNode } from 'react';

import { Empty } from '../../../../design/data';
import { Button } from '../../../../design/primitives';
import type { AnalysisWorkspace } from '../../../../shared/desktop/viewModels';
import type { MatchViewProps } from '../viewContract';
import { openingEvidence } from './openingEvidence';
import {
  capabilityGaps,
  displayName,
  matchupInsight,
  resolveCitations,
  utilityInsight,
  type CapabilityGap,
  type EvidenceCitation,
} from './reviewModel';

/* ── the insight cards ───────────────────────────────────────────────────── */

export function openingLeader(analysis: AnalysisWorkspace | undefined) {
  if (analysis === undefined) return null;
  const evidence = openingEvidence(analysis.rounds, analysis.players);
  if (!evidence.complete) return null;
  let leaderId: string | null = null;
  let leaderCount = 0;
  for (const [id, tally] of evidence.tallies) {
    if (tally.kills > leaderCount) {
      leaderId = id;
      leaderCount = tally.kills;
    }
  }
  const firstDuel = leaderId === null ? undefined : evidence.duels.find((duel) => duel.killerId === leaderId);
  if (leaderId === null || firstDuel === undefined) return null;
  return {
    leaderId,
    leaderName: displayName(analysis, leaderId),
    leaderCount,
    roundsWithOpening: evidence.rounds,
    round: firstDuel.round,
    tick: firstDuel.tick,
  };
}

export function InsightCards({
  analysis,
  updateContext,
}: {
  readonly analysis: AnalysisWorkspace | undefined;
  readonly updateContext: MatchViewProps['updateContext'];
}) {
  const opening = useMemo(() => openingLeader(analysis), [analysis]);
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

export function Citations({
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
