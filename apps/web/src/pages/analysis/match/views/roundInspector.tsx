import { t } from '@lingui/core/macro';
import { useLingui } from '@lingui/react';
import { Trans } from '@lingui/react/macro';
import { LoaderCircle } from 'lucide-react';
import { useState, type FormEvent, type ReactNode } from 'react';

import { dataErrorMessage } from '../../../../data/errors';
import { useRoundReview, useUpdateRoundReview } from '../../../../data/match';
import { Skeleton } from '../../../../design/data';
import { Alert, toast } from '../../../../design/feedback';
import { Badge, Button, Input } from '../../../../design/primitives';
import {
  EvidenceRow,
  ROUND_END_REASON,
  formatWeaponName,
  type EvidenceItem,
} from '../../../../domain/match';
import { MatchInspectorPanel } from '../MatchInspectorPanel';
import type { MatchVideoAction, MatchViewProps } from '../viewContract';
import type { MatchContextPatch } from '../workspaceContext';
import { killClipSelection } from './killSelection';
import { teamNames } from './matchAggregates';
import {
  buildRoundDetail,
  defaultRoundNumber,
  type RoundDetail,
  type RoundMoment,
} from './roundDetail';
import { useAnalysisGate } from './viewChrome';

/**
 * One moment as the row model `domain/match/EvidenceRow` takes.
 *
 * `objectiveLabel` is passed in rather than built here because it is copy, and
 * copy has to be written inside a Lingui macro at the point it is authored — a
 * macro folded into a helper extracts to nothing (§10.4 deviation 3).
 */
function toEvidenceItem(moment: RoundMoment, objectiveLabel: ReactNode): EvidenceItem {
  return {
    id: moment.id,
    tick: moment.tick,
    kind: moment.evidenceKind,
    ...(moment.actor === null ? {} : { actor: moment.actor }),
    ...(moment.target === null ? {} : { target: moment.target }),
    ...(moment.weapon === null ? {} : { weapon: formatWeaponName(moment.weapon) }),
    ...(moment.kind === 'kill'
      ? { kill: { weapon: moment.weapon, marks: moment.marks } }
      : { description: objectiveLabel }),
    context: `${moment.aliveA} v ${moment.aliveB}`,
  };
}

export interface RoundInspectorBodyProps {
  readonly demoId: string;
  readonly detail: RoundDetail;
  readonly tickRate: number;
  readonly teamAName: ReactNode;
  readonly teamBName: ReactNode;
  readonly selectedTick: number | null;
  readonly onUpdateContext: (patch: MatchContextPatch) => void;
  readonly addToVideo?: MatchVideoAction | undefined;
}

/**
 * 「选中：第 21 回合」 — the panel 「03 比赛工作区」 draws: the round's own tags, the
 * 回合内证据 list, and the 注释 block.
 *
 * The note is `useRoundReview` — *round* metadata, one comment plus tags per
 * round, which `data/match.ts` is careful to distinguish from an evidence
 * annotation. Reading it here costs nothing beyond the first view that asks:
 * Review reads the same key.
 */
export function RoundInspectorBody({
  demoId,
  detail,
  tickRate,
  teamAName,
  teamBName,
  selectedTick,
  onUpdateContext,
  addToVideo,
}: RoundInspectorBodyProps) {
  const { i18n } = useLingui();
  const review = useRoundReview(demoId === '' ? null : demoId, detail.number);
  const updateReview = useUpdateRoundReview();
  const reason = ROUND_END_REASON[detail.reason];
  const winnerName = detail.winner === 'a' ? teamAName : teamBName;
  const objectiveLabel = <Trans>目标事件</Trans>;
  const serverComment = review.data?.comment ?? '';
  const comment = serverComment.trim();
  const tags = review.data?.tags ?? [];
  const reviewError = dataErrorMessage(review.error);
  const saveError = dataErrorMessage(updateReview.error);

  const seedKey = `${demoId}:${String(detail.number)}:${review.data?.updated_at ?? ''}`;
  const [seededFrom, setSeededFrom] = useState(seedKey);
  const [draft, setDraft] = useState(serverComment);
  if (seededFrom !== seedKey) {
    setSeededFrom(seedKey);
    setDraft(serverComment);
  }
  const dirty = draft.trim() !== comment;

  const saveRoundNote = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (demoId === '' || updateReview.isPending || !dirty) return;
    updateReview.mutate(
      {
        demoId,
        round: detail.number,
        update: { comment: draft.trim(), tag_ids: tags.map((tag) => tag.id) },
      },
      {
        onSuccess: () => {
          toast.success(t`已保存第 ${detail.number} 回合注释`);
        },
      },
    );
  };

  return (
    <div className="flex min-h-0 flex-col gap-4">
      <div className="flex flex-wrap items-center gap-2">
        <Badge variant="accent">
          <Trans>{winnerName} 胜</Trans>
        </Badge>
        <Badge variant="neutral">{i18n._(reason.label)}</Badge>
        <Badge variant="outline">{`${detail.teamAScore}:${detail.teamBScore}`}</Badge>
      </div>

      <section className="flex min-h-0 flex-col gap-2">
        <h3 className="flex items-baseline gap-2 font-heading text-sm tracking-wide">
          <Trans>回合内证据</Trans>
          <span className="font-mono text-xs tabular-nums text-neutral-600">{detail.moments.length}</span>
        </h3>
        {detail.moments.length === 0 ? (
          <p className="text-xs leading-normal text-neutral-600">
            <Trans>这一段没有可列出的事件</Trans>
          </p>
        ) : (
          <ul
            data-match-round-evidence=""
            className="max-h-72 min-h-0 list-none overflow-y-auto overscroll-y-contain border border-divider"
          >
            {detail.moments.map((moment) => {
              const killerId = moment.kind === 'kill' ? moment.actorId : null;
              return (
                <li key={moment.id}>
                  <EvidenceRow
                    evidence={toEvidenceItem(moment, objectiveLabel)}
                    tickRate={tickRate}
                    selected={selectedTick !== null && selectedTick === moment.tick}
                    onSelect={() => onUpdateContext({ round: detail.number, tick: moment.tick })}
                    onLocate={() =>
                      onUpdateContext({
                        view: 'replay',
                        round: detail.number,
                        tick: moment.tick,
                        ...(killerId === null ? {} : { player: killerId }),
                      })
                    }
                    action={
                      addToVideo !== undefined && killerId !== null ? (
                        <Button
                          variant="ghost"
                          size="sm"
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
                      ) : undefined
                    }
                  />
                </li>
              );
            })}
          </ul>
        )}
      </section>

      <section className="flex flex-col gap-2">
        <h3 className="font-heading text-sm tracking-wide">
          <Trans>注释</Trans>
        </h3>
        {reviewError !== null ? (
          <Alert
            variant="danger"
            action={{ label: <Trans>重试</Trans>, onAction: () => void review.refetch() }}
          >
            <Trans>无法读取回合注释：{reviewError}</Trans>
          </Alert>
        ) : review.isPending ? (
          <Skeleton className="h-[var(--h-row)]" />
        ) : (
          <>
            {comment === '' && tags.length === 0 ? (
              <p className="text-base leading-normal text-neutral-700">
                <Trans>这一回合还没有注释。</Trans>
              </p>
            ) : (
              <>
                {comment === '' ? null : <p className="max-w-[75ch] whitespace-pre-wrap break-words text-base leading-normal text-neutral-800">{comment}</p>}
                {tags.length === 0 ? null : (
                  <div className="flex flex-wrap items-center gap-1.5">
                    {tags.map((tag) => (
                      <Badge key={tag.id} variant="neutral">
                        {tag.name}
                      </Badge>
                    ))}
                  </div>
                )}
              </>
            )}
            {saveError === null ? null : (
              <Alert variant="danger" onDismiss={() => updateReview.reset()}>
                <Trans>保存回合注释失败：{saveError}</Trans>
              </Alert>
            )}
            <form data-round-note-form="" className="flex items-center gap-2" onSubmit={saveRoundNote}>
              <Input
                size="sm"
                ground="bg"
                value={draft}
                aria-label={t`回合注释`}
                placeholder={t`记录这一回合的复盘要点`}
                disabled={updateReview.isPending}
                onChange={(event) => setDraft(event.currentTarget.value)}
              />
              <Button
                type="submit"
                variant="secondary"
                size="sm"
                disabled={demoId === '' || updateReview.isPending || !dirty}
                {...(!dirty && !updateReview.isPending ? { disabledReason: t`输入或修改回合注释后可保存` } : {})}
              >
                {updateReview.isPending ? (
                  <LoaderCircle aria-hidden="true" className="size-3.5 shrink-0 animate-spin" />
                ) : null}
                {updateReview.isPending ? <Trans>保存中…</Trans> : <Trans>保存注释</Trans>}
              </Button>
            </form>
          </>
        )}
      </section>
    </div>
  );
}

export function RoundsInspector({ demoId, context, updateContext, addToVideo, collapsed }: MatchViewProps) {
  const gate = useAnalysisGate(demoId);
  const effectiveRound = context.round ?? (gate.analysis === undefined ? null : defaultRoundNumber(gate.analysis));
  const detail =
    gate.analysis === undefined || effectiveRound === null
      ? null
      : buildRoundDetail(gate.analysis, effectiveRound);
  const names = gate.analysis === undefined ? { a: '', b: '' } : teamNames(gate.analysis);
  const teamAName = names.a === '' ? <Trans>队伍 A</Trans> : names.a;
  const teamBName = names.b === '' ? <Trans>队伍 B</Trans> : names.b;
  const focusedPlayerId = context.player ?? gate.analysis?.players[0]?.id ?? null;

  if (detail === null) {
    return (
      <MatchInspectorPanel
        title={<Trans>选中项</Trans>}
        summary={<Trans>未选中任何回合</Trans>}
        addToVideo={addToVideo}
        collapsed={collapsed}
      >
        <p className="text-base leading-normal text-neutral-700">
          <Trans>选择回合查看事件和注释。</Trans>
        </p>
      </MatchInspectorPanel>
    );
  }

  const canRecordRound = focusedPlayerId !== null && detail.endTick > detail.startTick;
  const roundAddToVideo = !canRecordRound && !addToVideo.disabled
    ? {
        ...addToVideo,
        disabled: true,
        disabledReason: focusedPlayerId === null
          ? t`这场比赛没有可跟随的选手，无法录制该回合`
          : t`该回合没有有效的起止时间范围`,
      }
    : addToVideo;

  return (
    <MatchInspectorPanel
      title={<Trans>选中：第 {detail.number} 回合</Trans>}
      summary={<Trans>第 {detail.number} 回合 · {detail.moments.length} 条证据</Trans>}
      addToVideo={roundAddToVideo}
      addLabel={<Trans>把这个回合加入作品</Trans>}
      selection={canRecordRound ? {
        round: detail.number,
        playerId: focusedPlayerId,
        startTick: detail.startTick,
        endTick: detail.endTick,
        tickRate: gate.tickRate,
      } : undefined}
      collapsed={collapsed}
      secondaryActions={
        <Button
          variant="secondary"
          size="sm"
          onClick={() => updateContext({ view: 'replay', round: detail.number, tick: context.tick ?? detail.startTick })}
        >
          <Trans>2D 回放</Trans>
        </Button>
      }
    >
      <RoundInspectorBody
        demoId={demoId}
        detail={detail}
        tickRate={gate.tickRate}
        teamAName={teamAName}
        teamBName={teamBName}
        selectedTick={context.tick}
        onUpdateContext={updateContext}
        addToVideo={addToVideo}
      />
    </MatchInspectorPanel>
  );
}
