import { fireEvent, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { TimelineClip } from '../../../shared/desktop/dto';
import { renderInteractive } from '../../../test/render';
import { KeyframeCurveEditor } from './KeyframeCurveEditor';

const LEFT = { id: 'a', time: 0, property: 'x' as const, value: 0, interpolation: 'ease_in_out' as const, in_tangent: 0, out_tangent: 0 };
const RIGHT = { id: 'b', time: 2, property: 'x' as const, value: 10, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0 };
const CLIP = {
  id: 'clip',
  placement: { start: 0, duration: 4 },
  transform: { x: 0, y: 0, scale_x: 1, scale_y: 1, rotation: 0, opacity: 1 },
  keyframes: [LEFT, RIGHT],
} as unknown as TimelineClip;

function setup(readOnly = false) {
  const commit = vi.fn(() => ({ ok: true }) as never);
  renderInteractive(<KeyframeCurveEditor localTime={0} clip={CLIP} keyframe={LEFT} readOnly={readOnly} commit={commit} />);
  return commit;
}

describe('KeyframeCurveEditor', () => {
  it('previews keyboard nudges and commits once on Enter as a bezier segment', () => {
    const commit = setup();
    const handle = screen.getByRole('slider', { name: '出点控制柄' });
    expect(handle.getAttribute('aria-valuenow')).toBe('0');
    fireEvent.keyDown(handle, { key: 'ArrowUp' });
    fireEvent.keyDown(handle, { key: 'ArrowUp', shiftKey: true });
    expect(handle.getAttribute('aria-valuenow')).toBe('0.25');
    expect(commit).not.toHaveBeenCalled();
    fireEvent.keyDown(handle, { key: 'Enter' });
    expect(commit).toHaveBeenCalledTimes(1);
    const next = (commit.mock.calls[0] as unknown as [TimelineClip])[0];
    expect(next.keyframes[0]).toMatchObject({ id: 'a', interpolation: 'bezier' });
    expect(next.keyframes[0]!.out_tangent).toBeCloseTo((3 * 0.25 * 10) / 2, 9);
  });

  it('cancels a keyboard preview with Escape without committing', () => {
    const commit = setup();
    const handle = screen.getByRole('slider', { name: '入点控制柄' });
    fireEvent.keyDown(handle, { key: 'ArrowDown' });
    expect(handle.getAttribute('aria-valuenow')).toBe('0.95');
    fireEvent.keyDown(handle, { key: 'Escape' });
    expect(handle.getAttribute('aria-valuenow')).toBe('1');
    fireEvent.blur(handle);
    expect(commit).not.toHaveBeenCalled();
  });

  it('drags a handle with a live preview, commits once on release, and Escape cancels a drag', () => {
    const commit = setup();
    const svg = screen.getByTestId('keyframe-curve-svg');
    svg.getBoundingClientRect = () => ({ top: 0, left: 0, width: 120, height: 120, right: 120, bottom: 120, x: 0, y: 0, toJSON: () => ({}) });
    const handle = screen.getByRole('slider', { name: '出点控制柄' });
    const before = screen.getByTestId('keyframe-curve-path').getAttribute('d');
    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientY: 100 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientY: 20 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientY: 10 });
    expect(screen.getByTestId('keyframe-curve-path').getAttribute('d')).not.toBe(before);
    expect(commit).not.toHaveBeenCalled();
    fireEvent.pointerUp(handle, { pointerId: 1, clientY: 10 });
    expect(commit).toHaveBeenCalledTimes(1);

    fireEvent.pointerDown(handle, { pointerId: 2, button: 0, clientY: 100 });
    fireEvent.pointerMove(handle, { pointerId: 2, clientY: 40 });
    fireEvent.keyDown(window, { key: 'Escape' });
    fireEvent.pointerUp(handle, { pointerId: 2, clientY: 40 });
    expect(commit).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId('keyframe-curve-path').getAttribute('d')).toBe(before);
  });

  it('applies runtime presets as canonical interpolation edits and respects read-only', () => {
    const commit = setup();
    expect(screen.getByRole('radio', { name: '缓入缓出' }).getAttribute('aria-checked')).toBe('true');
    fireEvent.click(screen.getByRole('radio', { name: '缓入' }));
    expect((commit.mock.calls[0] as unknown as [TimelineClip])[0].keyframes[0]!.interpolation).toBe('ease_in');
    fireEvent.click(screen.getByRole('radio', { name: '回弹' }));
    expect((commit.mock.calls[1] as unknown as [TimelineClip])[0].keyframes[0]!.interpolation).toBe('bezier');
  });

  it('disables editing when read-only', () => {
    const commit = setup(true);
    expect(screen.getByRole('radio', { name: '线性' })).toHaveProperty('disabled', true);
    fireEvent.keyDown(screen.getByRole('slider', { name: '出点控制柄' }), { key: 'ArrowUp' });
    expect(commit).not.toHaveBeenCalled();
  });

  it('supports full 2D cubic-bezier handle editing via keyboard X/Y, pointer drag, and numeric input', () => {
    const commit = setup();
    const p1 = screen.getByRole('slider', { name: '出点控制柄' });
    fireEvent.keyDown(p1, { key: 'ArrowRight', shiftKey: true });
    fireEvent.keyDown(p1, { key: 'ArrowUp', shiftKey: true });
    expect(Number(p1.getAttribute('data-bezier-x'))).toBeCloseTo(1 / 3 + 0.2, 2);
    expect(Number(p1.getAttribute('data-bezier-y'))).toBeCloseTo(0.2, 2);
    fireEvent.keyDown(p1, { key: 'Enter' });
    expect(commit).toHaveBeenCalledTimes(1);
    const committedClip = (commit.mock.calls[0] as unknown as [TimelineClip])[0];
    expect(committedClip.keyframes[0]!.interpolation).toBe('bezier');
    expect((committedClip.metadata as Record<string, Record<string, number[]>>).keyframe_curves?.a?.[0]).toBeCloseTo(1 / 3 + 0.2, 2);

    const input = screen.getByRole<HTMLInputElement>('textbox', { name: '贝塞尔控制点' });
    fireEvent.change(input, { target: { value: '0.16, 1, 0.3, 1' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(commit).toHaveBeenCalledTimes(2);
    const typedClip = (commit.mock.calls[1] as unknown as [TimelineClip])[0];
    expect((typedClip.metadata as Record<string, Record<string, number[]>>).keyframe_curves?.a).toEqual([0.16, 1, 0.3, 1]);
  });
});
