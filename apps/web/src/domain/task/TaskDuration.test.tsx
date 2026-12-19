import { describe, expect, it } from 'vitest';

import { renderMarkup } from '../../test/render';
import { TaskDuration } from './TaskDuration';

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;

describe('TaskDuration', () => {
  it('says 用时 for a task that is over and 已用 for a running task', () => {
    const total = renderMarkup(<TaskDuration ms={6 * MINUTE + 41 * SECOND} kind="total" />);
    expect(total).toContain('用时');
    expect(total).toContain('6 分');
    expect(total).toContain('41 秒');
    expect(total).not.toContain('已用');

    const elapsed = renderMarkup(<TaskDuration ms={MINUTE + 52 * SECOND} kind="elapsed" />);
    expect(elapsed).toContain('已用');
    expect(elapsed).toContain('1 分');
    expect(elapsed).toContain('52 秒');
    expect(elapsed).not.toContain('用时');
  });

  it('picks the wording from the task status', () => {
    expect(renderMarkup(<TaskDuration ms={90 * SECOND} status="running" />)).toContain('已用');
    expect(renderMarkup(<TaskDuration ms={90 * SECOND} status="succeeded" />)).toContain('用时');
  });

  it('distinguishes sub-second durations from zero and caps past an hour at two units', () => {
    const subSecond = renderMarkup(<TaskDuration ms={400} kind="total" />);
    expect(subSecond).toContain('不足 1 秒');
    expect(subSecond).not.toContain('0 秒');

    expect(renderMarkup(<TaskDuration ms={0} kind="total" />)).toContain('0 秒');
    expect(renderMarkup(<TaskDuration ms={-50} kind="total" />)).toContain('0 秒');

    const long = renderMarkup(<TaskDuration ms={HOUR + 12 * MINUTE + 33 * SECOND} kind="total" />);
    expect(long).toContain('1 小时');
    expect(long).toContain('12 分');
    expect(long).not.toContain('33 秒');
  });

  it('carries a machine-readable ISO duration and kind attribute', () => {
    const markup = renderMarkup(<TaskDuration ms={401 * SECOND} kind="elapsed" />);
    expect(markup).toMatch(/datetime="PT401S"/iu);
    expect(markup).toContain('data-duration-kind="elapsed"');
  });
});
