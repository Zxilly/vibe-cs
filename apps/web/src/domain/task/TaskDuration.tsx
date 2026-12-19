import { Trans } from '@lingui/react/macro';
import type { ReactNode } from 'react';

import type { TaskStatus } from './types';

export type TaskDurationKind = 'elapsed' | 'total';

export interface TaskDurationProps {
  readonly ms: number;
  readonly kind?: TaskDurationKind | undefined;
  readonly status?: TaskStatus | undefined;
  readonly className?: string | undefined;
}

function DurationUnitText({ unit, value }: { readonly unit: 'hour' | 'minute' | 'second'; readonly value: number }) {
  switch (unit) {
    case 'hour':
      return <Trans>{value} 小时</Trans>;
    case 'minute':
      return <Trans>{value} 分</Trans>;
    case 'second':
      return <Trans>{value} 秒</Trans>;
  }
}

function formatDurationNodes(safeMs: number): ReactNode {
  if (safeMs > 0 && safeMs < 1000) return <Trans>不足 1 秒</Trans>;

  const totalSeconds = Math.floor(safeMs / 1000);
  const seconds = totalSeconds % 60;
  const totalMinutes = Math.floor(totalSeconds / 60);
  const minutes = totalMinutes % 60;
  const hours = Math.floor(totalMinutes / 60);

  if (hours > 0) {
    return minutes > 0 ? (
      <>
        <DurationUnitText unit="hour" value={hours} />
        {' '}
        <DurationUnitText unit="minute" value={minutes} />
      </>
    ) : (
      <DurationUnitText unit="hour" value={hours} />
    );
  }

  if (minutes > 0) {
    return seconds > 0 ? (
      <>
        <DurationUnitText unit="minute" value={minutes} />
        {' '}
        <DurationUnitText unit="second" value={seconds} />
      </>
    ) : (
      <DurationUnitText unit="minute" value={minutes} />
    );
  }

  return <DurationUnitText unit="second" value={seconds} />;
}

export function TaskDuration({ ms, kind, status, className }: TaskDurationProps) {
  const safe = Number.isFinite(ms) && ms > 0 ? Math.floor(ms) : 0;
  const resolvedKind: TaskDurationKind =
    kind ?? (status === 'succeeded' || status === 'failed' || status === 'cancelled' ? 'total' : 'elapsed');
  const duration = formatDurationNodes(safe);

  return (
    <time
      dateTime={`PT${String(Math.floor(safe / 1000))}S`}
      data-duration-kind={resolvedKind}
      {...(className === undefined ? {} : { className })}
    >
      {resolvedKind === 'total' ? <Trans>用时 {duration}</Trans> : <Trans>已用 {duration}</Trans>}
    </time>
  );
}
