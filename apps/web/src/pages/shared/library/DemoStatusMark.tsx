/*
 * pages/library — one demo's status, drawn the same way in the table, the card
 * grid and the Inspector.
 *
 * Every state is rendered as a subtle tinted semantic pill so mixed states scan
 * immediately at a glance: 「已就绪」 ok green, 「索引中」 / 「分析中」 accent blue
 * with a live spinner, 「待索引」 neutral, 「索引失败」 / 「文件缺失」 fail red.
 * No percentage accompanies 「分析中」: `AnalysisRun` has a stage and no
 * denominator, and §4.3 forbids simulating one.
 */

import { useLingui } from '@lingui/react';
import { Loader2 } from 'lucide-react';

import type { StatusDotStatus } from '../../../design/feedback';
import { cn } from '../../../design/primitives';
import type { DemoSummary } from '../../../shared/desktop/viewModels';
import { demoStatusMeta } from './libraryFormat';

const STATUS_PILL_CLASS: Readonly<Record<StatusDotStatus, string>> = {
  ok: 'border-ok-border/70 bg-ok-surface text-ok-text',
  running: 'border-accent-300 bg-accent-100 text-accent-800',
  warn: 'border-warn-border/80 bg-warn-surface text-warn-text',
  fail: 'border-fail-border/80 bg-fail-surface text-fail-text',
  idle: 'border-divider bg-neutral-100 text-neutral-700',
};

const STATUS_DOT_CLASS: Readonly<Record<Exclude<StatusDotStatus, 'running'>, string>> = {
  ok: 'bg-ok',
  warn: 'bg-warn',
  fail: 'bg-fail',
  idle: 'border border-neutral-500',
};

export function DemoStatusMark({ demo }: { readonly demo: DemoSummary }) {
  const { i18n } = useLingui();
  const meta = demoStatusMeta(demo.lifecycle_status);

  return (
    <span
      data-status={meta.tone}
      className={cn(
        'inline-flex items-center gap-1.5 whitespace-nowrap rounded-full border px-2 py-0.5 text-xs font-medium leading-tight',
        STATUS_PILL_CLASS[meta.tone],
      )}
    >
      {meta.tone === 'running' ? (
        <Loader2 aria-hidden="true" className="size-3 shrink-0 animate-spin text-accent" />
      ) : (
        <span
          aria-hidden="true"
          className={cn('size-1.5 shrink-0 rounded-full', STATUS_DOT_CLASS[meta.tone])}
        />
      )}
      {i18n._(meta.label)}
    </span>
  );
}
