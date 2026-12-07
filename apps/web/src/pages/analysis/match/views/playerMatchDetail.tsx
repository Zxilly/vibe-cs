import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useMemo, type ReactNode } from 'react';

import { useMatchAnalysis } from '../../../../data/match';
import { Button } from '../../../../design/primitives';
import { HighlightRow, formatWeaponName, type HighlightCandidate } from '../../../../domain/match';
import type { AnalysisWorkspace, Highlight } from '../../../../shared/desktop/viewModels';
import { MatchInspectorPanel } from '../MatchInspectorPanel';
import type { MatchVideoAction, MatchViewProps } from '../viewContract';
import { rosterIndex } from './duelsModel';
import { highlightSelection } from './highlightModel';
import { openingEvidence } from './openingEvidence';
import {
  formatFixed,
  formatPercent,
  highlightKindOf,
  playerHighlights,
  scoreboardRows,
  weaponBreakdown,
  type ScoreboardRow,
} from './playersModel';

/**
 * A sub-panel head. The artboard draws it at 32px; `--h-thead` (34) is the
 * §3.4 token for a header strip above rows and is the 2px fold that table
 * already signed off on, so no bare 32 is written down.
 */
function PanelHead({ children }: { readonly children: ReactNode }) {
  return (
    <div className="flex h-[var(--h-thead)] items-center border-b border-divider px-2.5 font-heading text-xs tracking-widest text-neutral-700">
      {children}
    </div>
  );
}

/** 「AK-47 16 杀」 — the artboard's four rows, with the tail folded into 其他. */
const WEAPON_LIMIT = 4;

export interface PlayerMatchDetailProps {
  readonly analysis: AnalysisWorkspace;
  readonly row: ScoreboardRow;
  /** The workspace action, for every highlight row's own 「加入作品」. */
  readonly addToVideo: MatchVideoAction;
}

/**
 * 「按选手浏览这一场」 — the tiles, the weapon breakdown and the highlights.
 *
 * Exported for the same reason `MatchScoreboard` is: it is the only way a
 * markup test gets to see it with real numbers.
 */
export function PlayerMatchDetail({ analysis, row, addToVideo }: PlayerMatchDetailProps) {
  const weapons = weaponBreakdown(analysis.rounds, row.id, WEAPON_LIMIT);
  const highlights = playerHighlights(analysis, row.id);
  const opening = openingEvidence(analysis.rounds, analysis.players);

  return (
    <div data-player-detail={row.id} className="flex flex-col gap-3.5">
      {/* The tiles wrap rather than split the width evenly: 「16 / 19 / 4」 is
          wider than 「68.8」, and an even third of a 380px panel folded it onto
          two lines. Each tile takes its content and a share of the rest. */}
      <div className="flex flex-none flex-wrap overflow-hidden rounded-md border border-divider">
        <StatCell label={<Trans>K / D / A</Trans>}>
          {`${formatFixed(row.kills, 0)} / ${formatFixed(row.deaths, 0)} / ${formatFixed(row.assists, 0)}`}
        </StatCell>
        <StatCell label={<Trans>ADR</Trans>}>{formatFixed(row.adr, 1)}</StatCell>
        <StatCell label={<Trans>爆头率</Trans>} last={opening.rounds === 0}>
          {formatPercent(row.headshotRate)}
        </StatCell>
        {/* 首杀 / 首死 only when the round event stream exists — see the table. */}
        {opening.rounds === 0 ? null : (
          <StatCell label={<Trans>首杀 / 首死</Trans>} last>
            {`${formatFixed(row.openingKills, 0)} / ${formatFixed(row.openingDeaths, 0)}`}
          </StatCell>
        )}
      </div>
      {opening.unattributed > 0 && (
        <p className="text-base leading-normal text-neutral-700">
          <Trans>{opening.unattributed} 个回合的首杀无法核实，首杀与首死总数暂不可用。</Trans>
        </p>
      )}

      <section data-player-weapons="" className="flex-none overflow-hidden rounded-md border border-divider">
        <PanelHead>
          <Trans>武器</Trans>
        </PanelHead>
        {weapons === null ? (
          /* Not an empty list: 「这份分析没有事件流」 is a different sentence from
             「他没有击杀」, and only the first one is true here. The artboard's
             「命中 34%」 is missing for good (`data/match.ts` gap 3) — there is no
             weapon-fire event, so a hit rate has no denominator. */
          <p className="px-2.5 py-3 text-base leading-normal text-neutral-700">
            <Trans>这份分析没有逐条击杀事件，武器分布无法统计。</Trans>
          </p>
        ) : weapons.total === 0 ? (
          <p className="px-2.5 py-3 text-base leading-normal text-neutral-700">
            <Trans>这一场没有记到他的击杀。</Trans>
          </p>
        ) : (
          <ul className="flex list-none flex-col gap-2.5 p-2.5 text-sm">
            {weapons.entries.map((entry) => (
              <WeaponBar
                key={entry.weapon}
                name={formatWeaponName(entry.weapon)}
                kills={entry.kills}
                total={weapons.total}
              />
            ))}
            {weapons.other === 0 ? null : (
              <WeaponBar name={<Trans>其他</Trans>} kills={weapons.other} total={weapons.total} />
            )}
          </ul>
        )}
      </section>

      <section data-player-highlights="" className="flex-none overflow-hidden rounded-md border border-divider">
        <PanelHead>
          <Trans>这一场的高光</Trans>
        </PanelHead>
        {highlights.length === 0 ? (
          <p className="px-2.5 py-3 text-base leading-normal text-neutral-700">
            <Trans>检测器没有在这一场里给他标出高光。</Trans>
          </p>
        ) : (
          <ul className="list-none">
            {highlights.map((highlight) => {
              const candidate = toCandidate(highlight, row.name, analysis.tick_rate);
              return (
                <li key={highlight.id}>
                  <HighlightRow
                    highlight={candidate}
                    density="compact"
                    action={
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={addToVideo.disabled}
                        {...(addToVideo.disabledReason === undefined
                          ? {}
                          : { disabledReason: addToVideo.disabledReason })}
                        onClick={() => addToVideo.onAdd?.(highlightSelection(candidate))}
                      >
                        <Trans>加入作品</Trans>
                      </Button>
                    }
                  />
                </li>
              );
            })}
          </ul>
        )}
      </section>
    </div>
  );
}

function toCandidate(highlight: Highlight, subject: string, tickRate: number): HighlightCandidate {
  return {
    id: highlight.id,
    kind: highlightKindOf(highlight.kind),
    playerId: highlight.player_id,
    tickRate,
    /* The detector's own phrasing wins over the kind table's generic word —
       「1v3 残局」 says more than 「残局」 — and falls back to it when absent. */
    ...(highlight.label.trim() === '' ? {} : { label: highlight.label }),
    round: highlight.round,
    subject,
    ...(highlight.description.trim() === '' ? {} : { description: highlight.description }),
    startTick: highlight.start_tick,
    endTick: highlight.end_tick,
  };
}

function StatCell({
  label,
  last = false,
  children,
}: {
  readonly label: ReactNode;
  readonly last?: boolean | undefined;
  readonly children: ReactNode;
}) {
  return (
    <div className={last ? 'flex-auto px-3 py-2.5' : 'flex-auto border-r border-divider px-3 py-2.5'}>
      <div className="text-xs text-neutral-600">{label}</div>
      <div className="whitespace-nowrap font-mono text-lg tabular-nums">{children}</div>
    </div>
  );
}

function WeaponBar({
  name,
  kills,
  total,
}: {
  readonly name: ReactNode;
  readonly kills: number;
  readonly total: number;
}) {
  /* The bar is redundant with the number beside it — a shape for comparing rows
     at a glance, never the only carrier of the value (§6.2). The width is a
     computed percentage, so it is an inline style rather than a Tailwind
     arbitrary value; no colour or size is written down here. */
  const share = total <= 0 ? 0 : Math.round((kills / total) * 100);
  return (
    <li>
      <div className="mb-1 flex items-baseline justify-between gap-2">
        <span className="min-w-0 truncate">{name}</span>
        <span className="flex-none font-mono text-xs tabular-nums">
          <Trans>{kills} 杀</Trans>
        </span>
      </div>
      <div aria-hidden="true" className="h-2 overflow-hidden rounded-full bg-neutral-200">
        <div className="h-2 rounded-full bg-accent" style={{ width: `${String(share)}%` }} />
      </div>
    </li>
  );
}

export function PlayersInspector({
  demoId,
  context,
  updateContext,
  addToVideo,
  collapsed,
}: MatchViewProps) {
  const analysis = useMatchAnalysis(demoId === '' ? null : demoId);

  const rows = useMemo(() => scoreboardRows(analysis.data), [analysis.data]);
  const index = useMemo(() => rosterIndex(analysis.data), [analysis.data]);
  const effectivePlayerId = context.player ?? rows[0]?.id ?? null;
  const row = effectivePlayerId === null
    ? undefined
    : rows.find((entry) => entry.id === effectivePlayerId);

  if (row === undefined || analysis.data === undefined) {
    /* A selected id the analysis does not know still gets a name — the raw id.
       An Inspector that goes mute while a selection is in effect hides the
       selection rather than explaining it. */
    const fallbackName =
      context.player === null ? '' : (index.get(context.player)?.name ?? context.player);
    return (
      <MatchInspectorPanel
        title={context.player === null ? <Trans>选中项</Trans> : <Trans>选中：{fallbackName}</Trans>}
        summary={context.player === null ? <Trans>未选中任何选手</Trans> : fallbackName}
        addToVideo={addToVideo}
        collapsed={collapsed}
      >
        <p className="text-base leading-normal text-neutral-700">
          {context.player === null ? (
            <Trans>选择选手查看本场表现。</Trans>
          ) : (
            <Trans>这场比赛没有该选手，请重新选择。</Trans>
          )}
        </p>
      </MatchInspectorPanel>
    );
  }

  const highlights = playerHighlights(analysis.data, row.id).map((highlight) =>
    highlightSelection(toCandidate(highlight, row.name, analysis.data.tick_rate)),
  );
  const playerAddToVideo = highlights.length === 0 && !addToVideo.disabled
    ? {
        ...addToVideo,
        disabled: true,
        disabledReason: t`这名选手没有检出高光，请到 2D 回放中选段后再加入作品`,
      }
    : addToVideo;

  return (
    <MatchInspectorPanel
      title={<Trans>选中：{row.name}</Trans>}
      summary={`${row.name} · ${formatFixed(row.kills, 0)} / ${formatFixed(row.deaths, 0)} / ${formatFixed(row.assists, 0)}`}
      addToVideo={playerAddToVideo}
      addLabel={highlights.length > 0
        ? <Trans>把这名选手的 {highlights.length} 条高光加入作品</Trans>
        : <Trans>把这名选手加入作品</Trans>}
      batch={highlights.length > 0 ? highlights : undefined}
      collapsed={collapsed}
      /* The artboard's two seconds. Both are navigations inside the workspace,
         so the focused player travels with them — §4.4: changing the view
         clears nothing. */
      secondaryActions={
        <>
          <Button variant="secondary" size="sm" grow onClick={() => updateContext({ view: 'replay', player: row.id })}>
            <Trans>2D 回放</Trans>
          </Button>
          <Button variant="secondary" size="sm" grow onClick={() => updateContext({ view: 'duels', player: row.id })}>
            <Trans>查看对位</Trans>
          </Button>
        </>
      }
    >
      <PlayerMatchDetail analysis={analysis.data} row={row} addToVideo={addToVideo} />
    </MatchInspectorPanel>
  );
}
