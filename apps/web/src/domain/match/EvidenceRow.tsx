/*
 * Domain layer, 2 of 3 — match/EvidenceRow.
 *
 * One normalised fact, stamped with the tick it happened at. The reference
 * draws it in three places, and they are the same row at three densities:
 *
 *   comfortable  「05 证据检索」, a 42px results row across a full page —
 *                时间 / 比赛 / 地图 / 回合 / 主体 / 事件 / tick / 注释 / 定位·加入视频
 *   default      「03 比赛工作区」 Inspector, 「回合内证据」 — a mono tick in its own
 *                column, a first line 「Kael → Sable · AK-47 · 爆头」 and a second
 *                「A 点连接处 · 距离 12.4m」. Two lines is exactly what
 *                `--h-row-evidence` (52) exists for, so it is the default.
 *   inline       「07 Agent 创作面板」 citation list — 「引用了 4 条证据」 followed by
 *                bare links. One line, no annotation, no action column.
 *
 * Hence one `density` prop rather than three components: the domain object is
 * identical in all three and only the line count and the optional columns move.
 * Three copies would mean a change to how a tick prints had to be made thrice.
 *
 * ── Not silently failing ────────────────────────────────────────────────
 *
 * 「定位」 is the row's whole purpose — it is what makes a piece of evidence
 * deep-linkable (spec §4.4). When it cannot be offered (the demo file is
 * missing, the local service is offline) the button stays visible and disabled
 * with the reason attached, through `Button`'s `disabledReason`. The shell's
 * degradation rule — 「需要服务的动作变为禁用并写明原因，不隐藏、不静默失败」 —
 * applies to a row as much as to a toolbar.
 */

import { msg } from '@lingui/core/macro';
import type { MessageDescriptor } from '@lingui/core';
import { useLingui } from '@lingui/react';
import { Trans } from '@lingui/react/macro';
import { ArrowRight } from 'lucide-react';
import type { ReactNode } from 'react';
import { formatMillisecondTimecode } from '../../design/timeline';

import { Skeleton } from '../../design/data';
import { Button, cn, Badge } from '../../design/primitives';
import { GameIcon, useGameIcons, type HudIcon } from '../hud/GameIcon';
import { EVIDENCE_KIND, type EvidenceKind } from './matchEnums';
import { CS2_TICK_RATE, formatTickClock } from './matchTime';
import type { EvidenceItem, KillFeed, KillMark } from './types';
import { formatWeaponName } from './weaponNames';

export type EvidenceDensity = 'comfortable' | 'default' | 'inline';

export interface EvidenceRowProps {
  readonly evidence: EvidenceItem;
  readonly density?: EvidenceDensity | undefined;
  /** Match-level tick rate; `evidence.tickRate` wins when both are present. */
  readonly tickRate?: number | undefined;
  /** Highlighted as the current row — the reference's accent-100 plate. */
  readonly selected?: boolean | undefined;
  /** Selecting the row itself (the search table's row click). */
  readonly onSelect?: ((evidence: EvidenceItem) => void) | undefined;
  /** 「定位」 — seek the workspace to this tick. The row's reason to exist. */
  readonly onLocate?: ((evidence: EvidenceItem) => void) | undefined;
  /** Why 「定位」 is unavailable. Disables it and says so, rather than hiding it. */
  readonly locateDisabledReason?: string | undefined;
  /** Page-supplied extra action — 「加入视频」, 「批量注释」. */
  readonly action?: ReactNode | undefined;
  readonly className?: string | undefined;
}

/* §3.4: 「--h-row-evidence 52 双行证据条目」. The one-line densities take the
   ordinary row heights of the same tables (42 / 38). */
const HEIGHT_CLASS: Readonly<Record<EvidenceDensity, string>> = {
  comfortable: 'min-h-[var(--h-row)]',
  default: 'min-h-[var(--h-row-evidence)]',
  inline: 'min-h-[var(--h-row-compact)]',
};

/* comfortable is a full-page row, so its first column sits on the page gutter
   the title, the condition strip and the pagination share (`px-6`, the same
   inset `design/data/TableCell` gives a page-level first cell). default lives
   inside an Inspector and takes that panel's inset. */
const PADDING_CLASS: Readonly<Record<EvidenceDensity, string>> = {
  comfortable: 'px-6 py-2',
  default: 'px-3.5 py-2',
  inline: 'py-1',
};

/** The reference's selected row: accent plate plus a 2px rule down its edge. */
const SELECTED_CLASS = 'bg-accent-100 shadow-[inset_2px_0_0_var(--color-accent)]';
/** A row that can be selected says so on hover — canonical list hover token. */
const SELECTABLE_CLASS = 'hover:bg-neutral-100';

/** Subtle semantic icon tint by event kind, keeping the glyph and label as primary channels. */
const KIND_BADGE_CLASS: Readonly<Record<EvidenceKind, string>> = {
  kill: 'bg-accent-100 text-accent-700',
  death: 'bg-fail-surface text-fail-text',
  objective: 'bg-warn-surface text-warn-text',
  utility: 'bg-accent-100 text-accent-700',
  purchase: 'bg-neutral-100 text-neutral-600',
  round: 'bg-neutral-100 text-neutral-600',
};

const LOCATE_LABEL = msg`定位`;

/* The game's drawing of each mark, in the order its kill notice lays them out
   around the weapon. */
const KILL_MARKS: Readonly<Record<KillMark, { readonly icon: string; readonly label: MessageDescriptor }>> = {
  blind: { icon: 'deathnotice/blind_kill', label: msg`致盲中击杀` },
  airborne: { icon: 'deathnotice/inairkill', label: msg`空中击杀` },
  noscope: { icon: 'deathnotice/noscope', label: msg`未开镜` },
  smoke: { icon: 'deathnotice/smoke_kill', label: msg`穿烟` },
  wallbang: { icon: 'deathnotice/penetrate', label: msg`穿墙` },
  headshot: { icon: 'deathnotice/icon_headshot', label: msg`爆头` },
};
const MARK_ORDER = Object.keys(KILL_MARKS) as readonly KillMark[];
/** The game draws these two before the attacker's weapon, the rest after it. */
const BEFORE_WEAPON: ReadonlySet<KillMark> = new Set(['blind', 'airborne']);

interface DrawnKill {
  readonly weapon: HudIcon;
  readonly marks: readonly { readonly mark: KillMark; readonly icon: HudIcon }[];
}

/** The kill as icons, or null unless every one it needs is at hand: a notice
 *  with a mark silently missing would misstate the kill. */
function drawnKill(kill: KillFeed | undefined, icons: ReadonlyMap<string, HudIcon>): DrawnKill | null {
  const weapon = kill === undefined || kill.weapon === null ? undefined : icons.get(`equipment/${kill.weapon}`);
  if (kill === undefined || weapon === undefined) return null;
  const marks = MARK_ORDER.filter((mark) => kill.marks.includes(mark))
    .map((mark) => ({ mark, icon: icons.get(KILL_MARKS[mark].icon) }));
  return marks.every((entry): entry is { mark: KillMark; icon: HudIcon } => entry.icon !== undefined)
    ? { weapon, marks }
    : null;
}

export function EvidenceRow({
  evidence,
  density = 'default',
  tickRate,
  selected = false,
  onSelect,
  onLocate,
  locateDisabledReason,
  action,
  className,
}: EvidenceRowProps) {
  const { i18n } = useLingui();
  const rate = evidence.tickRate ?? tickRate ?? CS2_TICK_RATE;
  const kind = EVIDENCE_KIND[evidence.kind];
  const KindIcon = kind.icon;
  const hasSubject = evidence.actor !== undefined || evidence.target !== undefined;
  /* A row with no duel and no description — a bare round boundary — would
     print only 「第 1 回合」 and leave the reader guessing what it records, so
     the kind's own label steps in as the first line. */
  const headline = hasSubject || evidence.description !== undefined ? null : i18n._(kind.label);
  const icons = useGameIcons();
  const kill = drawnKill(evidence.kill, icons);
  const writtenMarks = kill !== null || evidence.kill === undefined ? []
    : MARK_ORDER.filter((mark) => evidence.kill!.marks.includes(mark)).map((mark) => i18n._(KILL_MARKS[mark].label));
  /* A death keeps its own glyph: a notice alone would read like a kill. */
  const badged = kill === null || evidence.kind === 'death';
  const badgeIcon = evidence.gameIcon === undefined ? undefined : icons.get(evidence.gameIcon);
  const markIcons = (before: boolean) => kill?.marks
    .filter(({ mark }) => BEFORE_WEAPON.has(mark) === before)
    .map(({ mark, icon }) => <GameIcon key={mark} icon={icon} height={15} label={i18n._(KILL_MARKS[mark].label)} />);

  const body = (
    <>
      {/* The tick column. Both readings appear at the two-line density: the
          number is the identity a deep link carries, the timecode is what a
          human compares against a video. The one-line densities show the clock,
          which is what their artboards draw. */}
      <span className="flex flex-none flex-col text-left font-mono text-xs tabular-nums">
        <span className="text-accent-700">
          {density === 'default' ? formatMillisecondTimecode(evidence.tick / rate) : formatTickClock(evidence.tick, rate)}
        </span>
      </span>

      {/* A drawn kill says what it is by itself and takes its glyph's room. */}
      {badged ? (
        <span
          aria-hidden="true"
          data-evidence-badge=""
          className={cn('grid size-6 flex-none place-items-center rounded-sm', KIND_BADGE_CLASS[evidence.kind])}
        >
          {badgeIcon === undefined
            ? <KindIcon size={13} strokeWidth={1.5} />
            : <GameIcon icon={badgeIcon} height={16} maximumWidth={20} label="" />}
        </span>
      ) : null}
      <span className="sr-only">{i18n._(kind.label)}</span>

      <span className="flex min-w-0 flex-1 flex-col gap-0.5 text-left">
        <span className="flex min-w-0 flex-wrap items-center gap-1.5">
          {headline === null ? null : <span className="truncate">{headline}</span>}
          {kill === null ? (
            <>
              {evidence.actor === undefined ? null : <span className="truncate">{evidence.actor}</span>}
              {evidence.target === undefined ? null : (
                <>
                  <ArrowRight
                    size={11}
                    strokeWidth={1.5}
                    aria-hidden="true"
                    className="flex-none text-neutral-600"
                  />
                  <span className="truncate">{evidence.target}</span>
                </>
              )}
            </>
          ) : (
            <span data-kill-feed="" className="flex min-w-0 max-w-full flex-wrap items-center gap-x-1.5">
              {markIcons(true)}
              {evidence.actor === undefined ? null : <span>{evidence.actor}</span>}
              <GameIcon icon={kill.weapon} height={15} maximumWidth={44} label={formatWeaponName(evidence.kill!.weapon!)} />
              {markIcons(false)}
              {evidence.target === undefined ? null : <span>{evidence.target}</span>}
            </span>
          )}
          {evidence.weapon === undefined || kill !== null ? null : (
            <span className="text-neutral-700">
              {hasSubject ? '· ' : null}
              {evidence.weapon}
            </span>
          )}
          {writtenMarks.length === 0 ? null : (
            <span className="text-neutral-700">
              {hasSubject || evidence.weapon !== undefined ? '· ' : null}
              {writtenMarks.join(' · ')}
            </span>
          )}
          {evidence.description === undefined ? null : (
            <span className="text-neutral-700">
              {hasSubject || (evidence.weapon !== undefined && kill === null) ? '· ' : null}
              {evidence.description}
            </span>
          )}
          {evidence.round === undefined ? null : (
            <span className="flex-none text-xs text-neutral-600">
              <Trans>第 {evidence.round} 回合</Trans>
            </span>
          )}
        </span>
        {density === 'inline' ? null : (
          <span className="flex min-w-0 items-center gap-2 text-xs text-neutral-600">
            {evidence.matchLabel === undefined ? null : <span className="truncate">{evidence.matchLabel}</span>}
            {evidence.context === undefined ? null : <span className="truncate">{evidence.context}</span>}
          </span>
        )}
      </span>
    </>
  );

  return (
    <article
      data-evidence-row={evidence.id}
      data-density={density}
      data-kind={evidence.kind}
      data-tick={evidence.tick}
      aria-current={selected ? true : undefined}
      className={cn(
        'group flex items-center gap-3 text-sm transition-colors',
        HEIGHT_CLASS[density],
        PADDING_CLASS[density],
        density === 'inline' ? null : 'border-b border-divider',
        selected ? SELECTED_CLASS : onSelect === undefined ? null : SELECTABLE_CLASS,
        className,
      )}
    >
      {/* Row selection is a real button rather than a click handler on the
          container: a row you can only reach with a pointer is a row half the
          users cannot reach at all. */}
      {onSelect === undefined ? (
        <span className="flex min-w-0 flex-1 items-center gap-3">{body}</span>
      ) : (
        <button
          type="button"
          data-evidence-select=""
          aria-pressed={selected}
          onClick={() => onSelect(evidence)}
          className="flex min-w-0 flex-1 items-center gap-3 text-left"
        >
          {body}
        </button>
      )}

      {evidence.annotation === undefined || density === 'inline' ? null : (
        <span data-evidence-annotation="" className="flex-none">
          <Badge variant={evidence.annotation.resolved === true ? 'neutral' : 'outline'}>
            {evidence.annotation.label}
          </Badge>
        </span>
      )}

      {onLocate === undefined ? null : (
        <span
          data-evidence-locate=""
          className={cn(
            'flex-none transition-opacity',
            selected ? 'opacity-100' : 'opacity-70 group-hover:opacity-100 group-focus-within:opacity-100',
          )}
        >
          <Button
            variant="ghost"
            size="sm"
            className="text-neutral-600 hover:text-text"
            {...(locateDisabledReason === undefined
              ? {}
              : { disabled: true, disabledReason: locateDisabledReason })}
            onClick={() => onLocate(evidence)}
          >
            {i18n._(LOCATE_LABEL)}
          </Button>
        </span>
      )}

      {action === undefined ? null : (
        <span
          data-evidence-action=""
          className={cn(
            'flex-none transition-opacity',
            selected ? 'opacity-100' : 'opacity-70 group-hover:opacity-100 group-focus-within:opacity-100',
          )}
        >
          {action}
        </span>
      )}
    </article>
  );
}

/**
 * The loading form of the same row. The artboard's rule — 「加载中 · 表格骨架
 * （不显示虚构百分比）」 — means the placeholder holds the row's box and says
 * nothing about how far along anything is.
 */
export function EvidenceRowSkeleton({ density = 'default' }: { readonly density?: EvidenceDensity }) {
  return (
    <div
      data-evidence-row-skeleton=""
      className={cn(
        'flex items-center gap-3 border-b border-divider',
        HEIGHT_CLASS[density],
        PADDING_CLASS[density],
      )}
    >
      <Skeleton width="64px" />
      <Skeleton width="42%" />
      <Skeleton width="18%" />
    </div>
  );
}
