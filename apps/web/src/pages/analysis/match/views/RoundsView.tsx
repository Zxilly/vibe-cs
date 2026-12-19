/*
 * pages/match/views — 回合 (`?view=rounds`).
 *
 * §7's merge table sends two retired tabs here, and the supplement artboard
 * draws the destination as one cell titled 「回合逐条详情 · 含人数曲线与目标事件」:
 *
 *   advantage → 回合逐条详情 · 人数曲线   「人数优势本身就是回合内的时间序列，
 *                                          脱离回合看没有意义」
 *   objective → 回合逐条详情 · 事件轴     「下包、拆包、爆炸已经在回合事件轴上，
 *                                          单独一页是重复」
 *
 * So the body is: the strip to pick a round with, the picked round's header
 * (「第 21 回合 · Aurora 胜 · 拆包」 with ‹ R20 / R22 ›), the survivor curve with
 * the objective markers on it, and the round's event table. The Inspector is the
 * same round, in the shape 「03 比赛工作区」 draws it — 回合内证据 plus 注释.
 *
 * ── This is the densest of the three ─────────────────────────────────────
 *
 * §10.3 measured 30 cells at 2 rows × 15 columns in a 380px Inspector, and this
 * view carries the strip *and* a table *and* an Inspector list at once. Three
 * rules, each visible in the markup:
 *
 *   · every scroll happens inside its own container (`DataTable` already owns
 *     one; the Inspector list gets `overflow-y-auto` and `overscroll-y-contain`)
 *     — `base.css` sets `overflow: hidden` on `body`, so a page-level scroll
 *     would silently clip;
 *   · nothing is cut without saying so: the event count under the table is the
 *     round's *total*, and it names what the table leaves out;
 *   · `RoundTimeline` plans its own packing (`planRoundStrip`), so the strip is
 *     handed the rounds and left alone.
 *
 * ── Two colours, three channels ──────────────────────────────────────────
 *
 * The curve draws team A solid and team B dashed, with a legend naming both, so
 * §6.2's 「不要用颜色单独承载含义」 holds: the shape says which line is which
 * before the hue does, and the table under it says it in words.
 *
 * ── What the artboard asks for and the wire cannot answer ────────────────
 *
 * The 回合内事件 table has a 位置 column reading 「中路」「A 大道」.
 * `TimelineEvent.position` is a world coordinate triple and nothing in the
 * product maps one onto a callout name, so the column is omitted rather than
 * filled with three floats under a heading that promises a place. 「剩余 1.8 秒」
 * in the artboard's round header is a defuse timer the wire does not carry
 * either; the header states the end reason instead.
 */

import { msg } from '@lingui/core/macro';
import { useLingui } from '@lingui/react';
import { Trans } from '@lingui/react/macro';
import type { ReactNode } from 'react';

import { DataTable, Empty, type DataTableColumn } from '../../../../design/data';
import { Button, Badge } from '../../../../design/primitives';
import {
  ROUND_END_REASON,
  RoundTimeline,
  formatTickClock,
  formatWeaponName,
} from '../../../../domain/match';
import type { AnalysisWorkspace } from '../../../../shared/desktop/viewModels';
import { roundSummaries } from '../matchModel';
import type { MatchContextPatch } from '../workspaceContext';
import type { MatchVideoAction, MatchViewModule, MatchViewProps } from '../viewContract';
import { killClipSelection } from './killSelection';
import { teamNames } from './matchAggregates';
import {
  buildRoundDetail,
  defaultRoundNumber,
  roundNeighbours,
  type RoundDetail,
  type RoundMoment,
} from './roundDetail';
import {
  RoundInspectorBody,
  RoundsInspector,
  type RoundInspectorBodyProps,
} from './roundInspector';
import {
  MomentLabel,
  SurvivorAxis,
  type SurvivorAxisProps,
} from './roundSurvivorAxis';
import { SelectedRoundLine, useAnalysisGate, ViewFrame, ViewPanel } from './viewChrome';

export {
  RoundInspectorBody,
  SurvivorAxis,
  type RoundInspectorBodyProps,
  type SurvivorAxisProps,
};

/* ── the round body ──────────────────────────────────────────────────────── */

export interface RoundDetailPanelsProps {
  readonly detail: RoundDetail;
  readonly tickRate: number;
  readonly teamAName: ReactNode;
  readonly teamBName: ReactNode;
  readonly previousRound: number | null;
  readonly nextRound: number | null;
  readonly selectedTick: number | null;
  readonly onUpdateContext: (patch: MatchContextPatch) => void;
  readonly addToVideo?: MatchVideoAction | undefined;
}

export function RoundDetailPanels({
  detail,
  tickRate,
  teamAName,
  teamBName,
  previousRound,
  nextRound,
  selectedTick,
  onUpdateContext,
  addToVideo,
}: RoundDetailPanelsProps) {
  const { i18n } = useLingui();
  const reason = ROUND_END_REASON[detail.reason];
  const winnerName = detail.winner === 'a' ? teamAName : teamBName;

  const columns: readonly DataTableColumn<RoundMoment>[] = [
    {
      id: 'time',
      header: <Trans>时间</Trans>,
      variant: 'numeric',
      width: '5.5rem',
      cell: (moment) => formatTickClock(moment.offsetTick, tickRate),
    },
    {
      id: 'event',
      header: <Trans>事件</Trans>,
      truncate: true,
      cell: (moment) => (
        <span className="flex min-w-0 items-center gap-2">
          <span className="flex-none text-neutral-700">
            <MomentLabel moment={moment} />
          </span>
          <span className="min-w-0 truncate">
            {moment.actor ?? ''}
            {moment.target === null ? '' : ` → ${moment.target}`}
            {moment.weapon === null ? '' : ` · ${formatWeaponName(moment.weapon)}`}
          </span>
          {moment.headshot ? (
            <Badge variant="neutral">
              <Trans>爆头</Trans>
            </Badge>
          ) : null}
          {moment.penetrated ? (
            <Badge variant="neutral">
              <Trans>穿墙</Trans>
            </Badge>
          ) : null}
        </span>
      ),
    },
    {
      id: 'alive',
      header: <Trans>人数</Trans>,
      variant: 'numeric',
      width: '6rem',
      cell: (moment) => (
        <span className="flex items-center justify-end gap-1.5">
          {`${moment.aliveA} v ${moment.aliveB}`}
          {moment.attributed ? null : (
            <Badge variant="outline">
              <Trans>未归属</Trans>
            </Badge>
          )}
        </span>
      ),
    },
    {
      id: 'locate',
      headerLabel: i18n._(LOCATE_COLUMN),
      align: 'end',
      width: addToVideo === undefined ? '5.5rem' : '11rem',
      hideable: false,
      cell: (moment) => {
        const killerId = moment.kind === 'kill' ? moment.actorId : null;
        return (
          <span className="inline-flex items-center justify-end gap-1.5">
            <Button
              variant="ghost"
              size="sm"
              data-match-locate={moment.tick}
              onClick={() =>
                onUpdateContext({
                  view: 'replay',
                  round: detail.number,
                  tick: moment.tick,
                  ...(killerId === null ? {} : { player: killerId }),
                })
              }
            >
              <Trans>定位</Trans>
            </Button>
            {addToVideo !== undefined && killerId !== null ? (
              <Button
                variant="secondary"
                size="sm"
                data-match-add-kill={moment.id}
                disabled={addToVideo.disabled}
                {...(addToVideo.disabledReason === undefined
                  ? {}
                  : { disabledReason: addToVideo.disabledReason })}
                onClick={() =>
                  addToVideo.onAdd?.(
                    killClipSelection({
                      evidenceId: moment.id,
                      round: detail.number,
                      tick: moment.tick,
                      tickRate,
                      killerId,
                      killerName: moment.actor,
                      victimName: moment.target,
                      weapon: moment.weapon,
                      roundStartTick: detail.startTick,
                      roundEndTick: detail.endTick,
                    }),
                  )
                }
              >
                <Trans>加入作品</Trans>
              </Button>
            ) : null}
          </span>
        );
      },
    },
  ];

  return (
    <>
      <ViewPanel
        id="round-detail"
        title={<Trans>第 {detail.number} 回合</Trans>}
        hint={
          <>
            <Trans>{winnerName} 胜</Trans>
            {` · ${i18n._(reason.label)} · ${detail.teamAScore}:${detail.teamBScore}`}
          </>
        }
        actions={
          <>
            <Button
              variant="ghost"
              size="sm"
              data-match-round-previous=""
              {...(previousRound === null
                ? { disabled: true, disabledReason: i18n._(FIRST_ROUND) }
                : {})}
              onClick={() => {
                if (previousRound !== null) onUpdateContext({ round: previousRound });
              }}
            >
              <Trans>上一回合</Trans>
            </Button>
            <Button
              variant="ghost"
              size="sm"
              data-match-round-next=""
              {...(nextRound === null ? { disabled: true, disabledReason: i18n._(LAST_ROUND) } : {})}
              onClick={() => {
                if (nextRound !== null) onUpdateContext({ round: nextRound });
              }}
            >
              <Trans>下一回合</Trans>
            </Button>
          </>
        }
      >
        <SurvivorAxis
          detail={detail}
          tickRate={tickRate}
          teamAName={teamAName}
          teamBName={teamBName}
        />
      </ViewPanel>

      <ViewPanel
        id="round-events"
        title={<Trans>回合内事件</Trans>}
        hint={
          detail.moments.length === detail.eventCount ? (
            <Trans>共 {detail.eventCount} 条</Trans>
          ) : (
            /* Never a silent truncation: the table shows the kills and the
               objective events, and the line says how many of the round's
               events that is. 伤害与购买 belong to 道具与经济. */
            <Trans>
              击杀与目标事件 {detail.moments.length} 条 · 本回合共 {detail.eventCount} 条事件
            </Trans>
          )
        }
      >
        <DataTable
          caption={<Trans>第 {detail.number} 回合的击杀与目标事件</Trans>}
          columns={columns}
          rows={detail.moments}
          rowId={(moment) => moment.id}
          activeRowId={
            selectedTick === null
              ? null
              : (detail.moments.find((moment) => moment.tick === selectedTick)?.id ?? null)
          }
          onRowActivate={(_id, moment) => onUpdateContext({ round: detail.number, tick: moment.tick })}
          className="max-h-96"
          empty={
            <Empty
              headingLevel={3}
              className="border-0"
              title={<Trans>这一回合没有击杀或目标事件</Trans>}
              actions={
                <Button variant="secondary" onClick={() => onUpdateContext({ view: 'replay' })}>
                  <Trans>在 2D 回放里查看</Trans>
                </Button>
              }
            />
          }
        />
      </ViewPanel>
    </>
  );
}

/*
 * Module-level descriptors rather than `t` calls: `t` resolves against whatever
 * locale is active at *import* time, which for a module constant is before the
 * catalogue is activated. 「定位」 carries no `context` on purpose — it is the
 * same word with the same meaning `domain/match/EvidenceRow` already publishes
 * (seek the workspace to this moment), so the two share one catalogue entry
 * instead of drifting into two translations of one action.
 */
const LOCATE_COLUMN = msg`定位`;
const FIRST_ROUND = msg`已经是第一个回合`;
const LAST_ROUND = msg`已经是最后一个回合`;

/* ── the body ────────────────────────────────────────────────────────────── */

export interface RoundsBodyProps {
  readonly analysis: AnalysisWorkspace;
  readonly tickRate: number;
  readonly selectedRound: number | null;
  readonly selectedTick: number | null;
  readonly onUpdateContext: (patch: MatchContextPatch) => void;
  readonly addToVideo?: MatchVideoAction | undefined;
}

export function RoundsPanels({
  analysis,
  tickRate,
  selectedRound,
  selectedTick,
  onUpdateContext,
  addToVideo,
}: RoundsBodyProps) {
  const names = teamNames(analysis);
  const teamAName = names.a === '' ? <Trans>队伍 A</Trans> : names.a;
  const teamBName = names.b === '' ? <Trans>队伍 B</Trans> : names.b;

  const firstRound = analysis.rounds.toSorted((left, right) => left.number - right.number)[0];
  const effectiveRound = selectedRound ?? defaultRoundNumber(analysis);
  const detail = effectiveRound === null ? null : buildRoundDetail(analysis, effectiveRound);
  const neighbours = roundNeighbours(analysis.rounds, effectiveRound);

  return (
    <>
      <RoundTimeline
        rounds={roundSummaries(analysis)}
        teamAName={teamAName}
        teamBName={teamBName}
        selectedRound={effectiveRound}
        onSelectRound={(round) => onUpdateContext({ round })}
        emptyActions={
          <Button variant="secondary" onClick={() => onUpdateContext({ view: 'overview' })}>
            <Trans>回到概览</Trans>
          </Button>
        }
      />

      {detail === null ? (
        <ViewPanel id="round-detail" title={<Trans>逐回合详情</Trans>}>
          <Empty
            headingLevel={3}
            className="m-3.5"
            title={
              selectedRound === null ? (
                <Trans>先选一个回合</Trans>
              ) : (
                <Trans>这场比赛没有第 {selectedRound} 回合</Trans>
              )
            }
            actions={
              firstRound === undefined ? (
                <Button variant="secondary" onClick={() => onUpdateContext({ view: 'overview' })}>
                  <Trans>回到概览</Trans>
                </Button>
              ) : (
                <Button
                  variant="primary"
                  onClick={() => onUpdateContext({ round: firstRound.number })}
                >
                  <Trans>打开第 {firstRound.number} 回合</Trans>
                </Button>
              )
            }
          />
        </ViewPanel>
      ) : (
        <RoundDetailPanels
          detail={detail}
          tickRate={tickRate}
          teamAName={teamAName}
          teamBName={teamBName}
          previousRound={neighbours.previous}
          nextRound={neighbours.next}
          selectedTick={selectedTick}
          onUpdateContext={onUpdateContext}
          addToVideo={addToVideo}
        />
      )}
    </>
  );
}

function RoundsBody({ demoId, context, updateContext, addToVideo }: MatchViewProps) {
  const gate = useAnalysisGate(demoId);

  return (
    <ViewFrame view="rounds" state={gate.state}>
      <SelectedRoundLine round={context.round} />
      {gate.analysis === undefined ? (
        <ViewPanel id="round-detail" title={<Trans>逐回合详情</Trans>}>
          {gate.fallback}
        </ViewPanel>
      ) : (
        <RoundsPanels
          analysis={gate.analysis}
          tickRate={gate.tickRate}
          selectedRound={context.round}
          selectedTick={context.tick}
          onUpdateContext={updateContext}
          addToVideo={addToVideo}
        />
      )}
    </ViewFrame>
  );
}

export const RoundsView: MatchViewModule = {
  id: 'rounds',
  Body: RoundsBody,
  Inspector: RoundsInspector,
  /* The body opens on the first round (252b9ef: 「focus the first round」) and
     paints it selected; the Inspector shows the same round from the start, so
     the two halves agree about what is selected before the address says. */
  inspectorMode: 'persistent',
};
