import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useEffect, useState, useRef, type KeyboardEvent, type PointerEvent } from 'react';

import { Button, cn } from '../../../design/primitives';
import type { EditorKeyframe, TimelineClip } from '../../../shared/desktop/dto';
import type { CommitResult } from '../CommitInput';
import {
  applySegmentHandles,
  applySegmentInterpolation,
  keyframeSegmentStartingAt,
  segmentHandles,
  type KeyframeSegment,
  type KeyframeSegmentHandles,
} from '../keyframeEditing';

// Fixed square view in normalized segment space: x = progress, y = (value - v0) / (v1 - v0).
const VIEW = 120;
const PAD = 10;
const DRAG_MIN = -1;
const DRAG_MAX = 2;
const KEY_STEP = 0.05;
const KEY_STEP_LARGE = 0.2;

type HandleKey = 'p1y' | 'p2y';

type CurvePreset = {
  readonly id: string;
  readonly label: string;
  readonly apply: { readonly kind: 'interpolation'; readonly value: EditorKeyframe['interpolation'] }
    | { readonly kind: 'handles'; readonly value: KeyframeSegmentHandles };
};

function curvePresets(): CurvePreset[] {
  return [
    { id: 'linear', label: t`线性`, apply: { kind: 'interpolation', value: 'linear' } },
    { id: 'ease_in', label: t`缓入`, apply: { kind: 'interpolation', value: 'ease_in' } },
    { id: 'ease_out', label: t`缓出`, apply: { kind: 'interpolation', value: 'ease_out' } },
    { id: 'ease_in_out', label: t`缓入缓出`, apply: { kind: 'interpolation', value: 'ease_in_out' } },
    { id: 'hold', label: t`保持`, apply: { kind: 'interpolation', value: 'hold' } },
    { id: 'overshoot', label: t`回弹`, apply: { kind: 'handles', value: { p1y: 0.6, p2y: 1.3 } } },
    { id: 'anticipate', label: t`预备`, apply: { kind: 'handles', value: { p1y: -0.3, p2y: 0.7 } } },
  ];
}

const clampDrag = (value: number) => Math.min(DRAG_MAX, Math.max(DRAG_MIN, value));
const round3 = (value: number) => Math.round(value * 1000) / 1000;

function viewRange(values: readonly number[]): readonly [number, number] {
  const low = Math.min(0, ...values);
  const high = Math.max(1, ...values);
  const margin = (high - low) * 0.08;
  return [low - margin, high + margin];
}

export function KeyframeCurveEditor({
  clip,
  keyframe,
  localTime,
  readOnly,
  commit,
}: {
  readonly clip: TimelineClip;
  readonly keyframe: EditorKeyframe;
  readonly localTime: number;
  readonly readOnly: boolean;
  readonly commit: (next: TimelineClip) => CommitResult;
}) {
  const segment = keyframeSegmentStartingAt(clip.keyframes, keyframe.id);
  if (segment === null) {
    return (
      <p className="col-span-2 text-xs text-neutral-500">
        <Trans>再添加一个关键帧即可编辑曲线</Trans>
      </p>
    );
  }
  return <SegmentCurve key={`${segment.left.id}:${segment.right.id}`} clip={clip} localTime={localTime} segment={segment} readOnly={readOnly} commit={commit} />;
}

function SegmentCurve({
  clip,
  segment,
  localTime,
  readOnly,
  commit,
}: {
  readonly clip: TimelineClip;
  readonly segment: KeyframeSegment;
  readonly localTime: number;
  readonly readOnly: boolean;
  readonly commit: (next: TimelineClip) => CommitResult;
}) {
  const svgRef = useRef<SVGSVGElement>(null);
  const [draft, setDraft] = useState<KeyframeSegmentHandles | null>(null);
  const [dragging, setDragging] = useState<{ key: HandleKey; pointerId: number } | null>(null);
  const [dragRange, setDragRange] = useState<readonly [number, number] | null>(null);
  const committed = segmentHandles(segment);
  const handles = draft ?? committed;
  const endValue = Math.abs(segment.left.value - segment.right.value) < 1e-9 ? 0 : 1;
  const progress = (localTime - segment.left.time) / (segment.right.time - segment.left.time);
  // Freeze the vertical range while dragging so the curve does not rescale under the cursor.
  const [low, high] = dragRange ?? viewRange([handles.p1y, handles.p2y]);
  const inner = VIEW - PAD * 2;
  const toX = (progress: number) => PAD + inner * progress;
  const toY = (value: number) => PAD + inner * (1 - (value - low) / (high - low));
  const fromY = (svgY: number) => low + (1 - (svgY - PAD) / inner) * (high - low);
  const p0 = { x: toX(0), y: toY(0) };
  const p3 = { x: toX(1), y: toY(endValue) };
  const p1 = { x: toX(1 / 3), y: toY(handles.p1y) };
  const p2 = { x: toX(2 / 3), y: toY(handles.p2y) };
  const isBezierEditable = segment.left.interpolation !== 'hold' || draft !== null;

  const path = isBezierEditable
    ? `M${p0.x},${p0.y} C${p1.x},${p1.y} ${p2.x},${p2.y} ${p3.x},${p3.y}`
    : `M${p0.x},${p0.y} H${p3.x} V${p3.y}`;

  const cancel = () => {
    setDragRange(null);
    setDragging(null);
    setDraft(null);
  };
  const commitDraft = (value: KeyframeSegmentHandles | null) => {
    setDragRange(null);
    setDragging(null);
    setDraft(null);
    if (readOnly || value === null) return;
    if (Math.abs(value.p1y - committed.p1y) < 1e-6 && Math.abs(value.p2y - committed.p2y) < 1e-6) return;
    commit(applySegmentHandles(clip, segment, value));
  };

  useEffect(() => {
    if (dragging === null) return;
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      cancel();
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [dragging]);

  const svgYFromPointer = (event: PointerEvent<SVGElement>) => {
    const rect = svgRef.current?.getBoundingClientRect();
    if (rect === undefined || rect.height <= 0) return null;
    return ((event.clientY - rect.top) / rect.height) * VIEW;
  };

  const onPointerDown = (key: HandleKey, event: PointerEvent<SVGCircleElement>) => {
    if (readOnly || dragging !== null || event.button > 0) return;
    event.preventDefault();
    event.stopPropagation();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    setDragRange([low, high]);
    setDragging({ key, pointerId: event.pointerId });
    setDraft(handles);
  };
  const onPointerMove = (key: HandleKey, event: PointerEvent<SVGCircleElement>) => {
    if (dragging?.key !== key || dragging.pointerId !== event.pointerId) return;
    const svgY = svgYFromPointer(event);
    if (svgY === null) return;
    const next = round3(clampDrag(fromY(svgY)));
    setDraft((current) => ({ ...(current ?? handles), [key]: next }));
  };
  const onPointerUp = (key: HandleKey, event: PointerEvent<SVGCircleElement>) => {
    if (dragging?.key !== key || dragging.pointerId !== event.pointerId) return;
    commitDraft(draft);
  };

  const onHandleKeyDown = (key: HandleKey, event: KeyboardEvent<SVGCircleElement>) => {
    if (readOnly) return;
    if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
      event.preventDefault();
      event.stopPropagation();
      const step = (event.shiftKey ? KEY_STEP_LARGE : KEY_STEP) * (event.key === 'ArrowUp' ? 1 : -1);
      setDraft((current) => {
        const base = current ?? handles;
        return { ...base, [key]: round3(clampDrag(base[key] + step)) };
      });
    } else if (event.key === 'Enter') {
      event.preventDefault();
      event.stopPropagation();
      commitDraft(draft);
    } else if (event.key === 'Escape' && draft !== null) {
      event.preventDefault();
      event.stopPropagation();
      cancel();
    }
  };

  const presets = curvePresets().map((preset) => ({
    ...preset,
    handles: preset.apply.kind === 'handles' ? preset.apply.value : segmentHandles({
      left: { ...segment.left, value: 0, interpolation: preset.apply.value },
      right: { ...segment.right, value: 1 },
    }),
  }));
  const activePreset = draft !== null || segment.left.interpolation === 'bezier'
    ? presets.find((preset) => preset.apply.kind === 'handles'
      && Math.abs(preset.apply.value.p1y - handles.p1y) < 1e-3
      && Math.abs(preset.apply.value.p2y - handles.p2y) < 1e-3)?.id ?? 'custom'
    : segment.left.interpolation;
  const handleLabels: Record<HandleKey, string> = { p1y: t`出点控制柄`, p2y: t`入点控制柄` };

  return (
    <div className="col-span-2 mt-1 min-w-0 rounded-sm border border-divider p-2">
      <div className="mb-1 grid grid-cols-4 gap-1 @min-[248px]/clip-inspector:grid-cols-7" role="radiogroup" aria-label={t`曲线预设`}>
        {presets.map((preset) => (
          <Button
            key={preset.id}
            aria-label={preset.label}
            title={preset.label}
            variant="ghost"
            size="xs"
            role="radio"
            aria-checked={activePreset === preset.id}
            disabled={readOnly}
            className={cn(
              'h-7 rounded-sm border border-divider px-0 text-xs',
              activePreset === preset.id && 'border-accent-300 bg-accent-100 text-accent-700 hover:not-disabled:bg-accent-100',
            )}
            onClick={() => {
              cancel();
              commit(preset.apply.kind === 'interpolation'
                ? applySegmentInterpolation(clip, segment.left.id, preset.apply.value)
                : applySegmentHandles(clip, segment, preset.apply.value));
            }}
          >
            <svg className="h-4 w-6" viewBox="0 0 24 20" fill="none" stroke="currentColor" strokeWidth={1.6} aria-hidden="true">
              <path d={preset.id === 'hold' ? 'M2 16 H22 V4' : `M2 16 C8.67 ${16 - 12 * preset.handles.p1y} 15.33 ${16 - 12 * preset.handles.p2y} 22 4`} />
            </svg>
          </Button>
        ))}
      </div>
      <svg
        ref={svgRef}
        viewBox={`0 0 ${VIEW} ${VIEW}`}
        className="mx-auto block aspect-square w-full max-w-56 touch-none select-none text-accent-600"
        role="group"
        aria-label={t`关键帧曲线：${segment.left.time.toFixed(2)}s 至 ${segment.right.time.toFixed(2)}s`}
        data-testid="keyframe-curve-svg"
      >
        <rect x={PAD} y={PAD} width={inner} height={inner} className="fill-neutral-50 stroke-neutral-200" strokeWidth={0.5} />
        {[0.25, 0.5, 0.75].map((grid) => (
          <line key={grid} x1={toX(grid)} x2={toX(grid)} y1={PAD} y2={VIEW - PAD} className="stroke-neutral-200" strokeWidth={0.4} />
        ))}
        <line x1={PAD} x2={VIEW - PAD} y1={toY(0)} y2={toY(0)} className="stroke-neutral-300" strokeWidth={0.4} strokeDasharray="2 2" />
        <line x1={PAD} x2={VIEW - PAD} y1={toY(1)} y2={toY(1)} className="stroke-neutral-300" strokeWidth={0.4} strokeDasharray="2 2" />
        {isBezierEditable ? (
          <>
            <line x1={p0.x} y1={p0.y} x2={p1.x} y2={p1.y} stroke="currentColor" strokeOpacity={0.45} strokeWidth={0.8} />
            <line x1={p3.x} y1={p3.y} x2={p2.x} y2={p2.y} stroke="currentColor" strokeOpacity={0.45} strokeWidth={0.8} />
          </>
        ) : null}
        {progress > 0 && progress < 1 && (
          <line x1={toX(progress)} x2={toX(progress)} y1={PAD} y2={VIEW - PAD} stroke="currentColor" strokeWidth={0.7} strokeDasharray="2 1" />
        )}
        <path d={path} fill="none" stroke="currentColor" strokeWidth={1.6} strokeLinecap="round" strokeLinejoin="round" data-testid="keyframe-curve-path" />
        <circle cx={p0.x} cy={p0.y} r={2.5} fill="currentColor" />
        <circle cx={p3.x} cy={p3.y} r={2.5} fill="currentColor" />
        {isBezierEditable ? (['p1y', 'p2y'] as const).map((key) => {
          const point = key === 'p1y' ? p1 : p2;
          const valueNow = round3(handles[key]);
          return (
            <circle
              key={key}
              cx={point.x}
              cy={point.y}
              r={dragging?.key === key ? 5 : 4}
              role="slider"
              tabIndex={readOnly ? -1 : 0}
              aria-label={handleLabels[key]}
              aria-orientation="vertical"
              aria-valuemin={DRAG_MIN}
              aria-valuemax={DRAG_MAX}
              aria-valuenow={valueNow}
              aria-valuetext={draft === null ? `${valueNow}` : t`${valueNow}（预览，按 Enter 提交，Esc 取消）`}
              aria-disabled={readOnly || undefined}
              className={cn(
                'fill-bg stroke-current outline-none focus-visible:stroke-accent-800',
                readOnly ? 'cursor-not-allowed opacity-60' : 'cursor-ns-resize',
              )}
              strokeWidth={1.5}
              onPointerDown={(event) => onPointerDown(key, event)}
              onPointerMove={(event) => onPointerMove(key, event)}
              onPointerUp={(event) => onPointerUp(key, event)}
              onPointerCancel={cancel}
              onLostPointerCapture={cancel}
              onKeyDown={(event) => onHandleKeyDown(key, event)}
              onBlur={() => { if (dragging === null && draft !== null) commitDraft(draft); }}
            />
          );
        }) : null}
      </svg>
      <p className="mt-1 text-xs text-neutral-500" aria-live="polite">
        {draft === null
          ? <Trans>拖动控制柄或用方向键微调</Trans>
          : <Trans>松开或按 Enter 应用，Esc 取消</Trans>}
      </p>
    </div>
  );
}
