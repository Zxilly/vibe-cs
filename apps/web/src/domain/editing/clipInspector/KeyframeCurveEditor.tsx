import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';

import { Button, cn } from '../../../design/primitives';
import type { EditorKeyframe, TimelineClip } from '../../../shared/desktop/dto';
import { CommitInput, type CommitResult } from '../CommitInput';
import {
  applySegmentBezier,
  applySegmentInterpolation,
  keyframeSegmentStartingAt,
  segmentCubicBezier,
  type CubicBezierHandles,
  type KeyframeSegment,
} from '../keyframeEditing';

// Square unit plot [0,1]×[0,1] with fixed overshoot headroom above 1 and below 0 (modeled on HyperFrames EaseCurveSection).
const PLOT_SIZE = 120;
const HEADROOM = 28;
const PAD_X = 12;
const VIEW_W = PLOT_SIZE + PAD_X * 2;
const VIEW_H = PLOT_SIZE + HEADROOM * 2;
const VIEW_Y_MAX = 1 + HEADROOM / PLOT_SIZE;
const VIEW_Y_MIN = -HEADROOM / PLOT_SIZE;
const DRAG_Y_MIN = -1;
const DRAG_Y_MAX = 2;
const KEY_STEP = 0.05;
const KEY_STEP_LARGE = 0.2;

type HandleId = 'p1' | 'p2';

type CurvePreset = {
  readonly id: string;
  readonly label: string;
  readonly apply:
    | { readonly kind: 'interpolation'; readonly value: EditorKeyframe['interpolation'] }
    | { readonly kind: 'bezier'; readonly value: CubicBezierHandles };
};

function curvePresets(): CurvePreset[] {
  return [
    { id: 'linear', label: t`线性`, apply: { kind: 'interpolation', value: 'linear' } },
    { id: 'ease_in', label: t`缓入`, apply: { kind: 'interpolation', value: 'ease_in' } },
    { id: 'ease_out', label: t`缓出`, apply: { kind: 'interpolation', value: 'ease_out' } },
    { id: 'ease_in_out', label: t`缓入缓出`, apply: { kind: 'interpolation', value: 'ease_in_out' } },
    { id: 'hold', label: t`保持`, apply: { kind: 'interpolation', value: 'hold' } },
    { id: 'overshoot', label: t`回弹`, apply: { kind: 'bezier', value: { x1: 0.34, y1: 1.56, x2: 0.64, y2: 1 } } },
    { id: 'anticipate', label: t`预备`, apply: { kind: 'bezier', value: { x1: 0.36, y1: 0, x2: 0.66, y2: -0.56 } } },
  ];
}

const clampX = (value: number) => Math.min(1, Math.max(0, value));
const clampDragY = (value: number) => Math.min(DRAG_Y_MAX, Math.max(DRAG_Y_MIN, value));
const clampViewY = (value: number) => Math.min(VIEW_Y_MAX, Math.max(VIEW_Y_MIN, value));
const round3 = (value: number) => Math.round(value * 1000) / 1000;
const format2 = (value: number) => Number(value.toFixed(2));

function parseBezierInput(text: string): CubicBezierHandles | null {
  const parts = text
    .replace(/^cubic-bezier\s*\(/iu, '')
    .replace(/\)\s*$/u, '')
    .split(/[\s,]+/u)
    .filter(Boolean)
    .map(Number);
  if (parts.length !== 4 || parts.some((value) => !Number.isFinite(value))) return null;
  const [x1, y1, x2, y2] = parts as [number, number, number, number];
  if (x1 < 0 || x1 > 1 || x2 < 0 || x2 > 1 || y1 < DRAG_Y_MIN || y1 > DRAG_Y_MAX || y2 < DRAG_Y_MIN || y2 > DRAG_Y_MAX) {
    return null;
  }
  return { x1: round3(x1), y1: round3(y1), x2: round3(x2), y2: round3(y2) };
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
  const [draft, setDraft] = useState<CubicBezierHandles | null>(null);
  const draftRef = useRef<CubicBezierHandles | null>(null);
  // oxlint-disable-next-line react/refs -- latest-value ref so pointerup sees the newest drag coordinate synchronously
  draftRef.current = draft;
  const [dragging, setDragging] = useState<{ key: HandleId; pointerId: number } | null>(null);
  const [hover, setHover] = useState<HandleId | null>(null);
  const committed = segmentCubicBezier(segment, clip);
  const handles = draft ?? committed;
  const endValue = Math.abs(segment.left.value - segment.right.value) < 1e-9 ? 0 : 1;
  const progress = (localTime - segment.left.time) / (segment.right.time - segment.left.time);

  const toX = (x: number) => PAD_X + PLOT_SIZE * x;
  const toY = (y: number) => HEADROOM + PLOT_SIZE * (1 - y);
  const fromX = (svgX: number) => (svgX - PAD_X) / PLOT_SIZE;
  const fromY = (svgY: number) => 1 - (svgY - HEADROOM) / PLOT_SIZE;

  const p0 = { x: toX(0), y: toY(0) };
  const p3 = { x: toX(1), y: toY(endValue) };
  const p1 = { x: toX(handles.x1), y: toY(clampViewY(handles.y1)) };
  const p2 = { x: toX(handles.x2), y: toY(clampViewY(handles.y2)) };
  const isBezierEditable = segment.left.interpolation !== 'hold' || draft !== null;

  const path = isBezierEditable
    ? `M${p0.x},${p0.y} C${toX(handles.x1)},${toY(handles.y1)} ${toX(handles.x2)},${toY(handles.y2)} ${p3.x},${p3.y}`
    : `M${p0.x},${p0.y} H${p3.x} V${p3.y}`;

  const cancel = () => {
    setDragging(null);
    setDraft(null);
  };
  const commitDraft = (value: CubicBezierHandles | null) => {
    setDragging(null);
    setDraft(null);
    if (readOnly || value === null) return;
    if (
      Math.abs(value.x1 - committed.x1) < 1e-6
      && Math.abs(value.y1 - committed.y1) < 1e-6
      && Math.abs(value.x2 - committed.x2) < 1e-6
      && Math.abs(value.y2 - committed.y2) < 1e-6
    ) return;
    commit(applySegmentBezier(clip, segment, value));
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

  const svgPointFromPointer = (event: PointerEvent<SVGElement>) => {
    const rect = svgRef.current?.getBoundingClientRect();
    if (rect === undefined || rect.width <= 0 || rect.height <= 0) return null;
    return {
      x: ((event.clientX - rect.left) / rect.width) * VIEW_W,
      y: ((event.clientY - rect.top) / rect.height) * VIEW_H,
    };
  };

  const onPointerDown = (key: HandleId, event: PointerEvent<SVGCircleElement>) => {
    if (readOnly || dragging !== null || event.button > 0) return;
    event.preventDefault();
    event.stopPropagation();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    setDragging({ key, pointerId: event.pointerId });
    setDraft(handles);
  };
  const onPointerMove = (key: HandleId, event: PointerEvent<SVGCircleElement>) => {
    if (dragging?.key !== key || dragging.pointerId !== event.pointerId) return;
    const pt = svgPointFromPointer(event);
    if (pt === null) return;
    const nextX = round3(clampX(fromX(pt.x)));
    const nextY = round3(clampDragY(fromY(pt.y)));
    setDraft((current) => {
      const base = current ?? handles;
      return key === 'p1'
        ? { ...base, x1: nextX, y1: nextY }
        : { ...base, x2: nextX, y2: nextY };
    });
  };
  const onPointerUp = (key: HandleId, event: PointerEvent<SVGCircleElement>) => {
    if (dragging?.key !== key || dragging.pointerId !== event.pointerId) return;
    commitDraft(draftRef.current);
  };

  const onHandleKeyDown = (key: HandleId, event: KeyboardEvent<SVGCircleElement>) => {
    if (readOnly) return;
    if (event.key === 'ArrowUp' || event.key === 'ArrowDown' || event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
      event.preventDefault();
      event.stopPropagation();
      const step = event.shiftKey ? KEY_STEP_LARGE : KEY_STEP;
      const dx = event.key === 'ArrowRight' ? step : event.key === 'ArrowLeft' ? -step : 0;
      const dy = event.key === 'ArrowUp' ? step : event.key === 'ArrowDown' ? -step : 0;
      setDraft((current) => {
        const base = current ?? handles;
        if (key === 'p1') {
          return {
            ...base,
            x1: dx === 0 ? base.x1 : round3(clampX(base.x1 + dx)),
            y1: dy === 0 ? base.y1 : round3(clampDragY(base.y1 + dy)),
          };
        }
        return {
          ...base,
          x2: dx === 0 ? base.x2 : round3(clampX(base.x2 + dx)),
          y2: dy === 0 ? base.y2 : round3(clampDragY(base.y2 + dy)),
        };
      });
    } else if (event.key === 'Enter') {
      event.preventDefault();
      event.stopPropagation();
      commitDraft(draftRef.current);
    } else if (event.key === 'Escape' && draftRef.current !== null) {
      event.preventDefault();
      event.stopPropagation();
      cancel();
    }
  };

  const presets = curvePresets().map((preset) => ({
    ...preset,
    bezier: preset.apply.kind === 'bezier' ? preset.apply.value : segmentCubicBezier({
      left: { ...segment.left, value: 0, interpolation: preset.apply.value },
      right: { ...segment.right, value: 1 },
    }),
  }));
  const activePreset = draft !== null || segment.left.interpolation === 'bezier'
    ? presets.find((preset) => preset.apply.kind === 'bezier'
      && Math.abs(preset.apply.value.x1 - handles.x1) < 1e-2
      && Math.abs(preset.apply.value.y1 - handles.y1) < 1e-2
      && Math.abs(preset.apply.value.x2 - handles.x2) < 1e-2
      && Math.abs(preset.apply.value.y2 - handles.y2) < 1e-2)?.id ?? 'custom'
    : segment.left.interpolation;
  const handleLabels: Record<HandleId, string> = { p1: t`出点控制柄`, p2: t`入点控制柄` };
  const bezierSummary = `${format2(handles.x1)}, ${format2(handles.y1)}, ${format2(handles.x2)}, ${format2(handles.y2)}`;

  return (
    <div className="col-span-2 mt-1 min-w-0 rounded-sm border border-divider p-2">
      <div className="mb-1.5 grid grid-cols-4 gap-1 @min-[248px]/clip-inspector:grid-cols-7" role="radiogroup" aria-label={t`曲线预设`}>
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
                : applySegmentBezier(clip, segment, preset.apply.value));
            }}
          >
            <svg className="h-4 w-6" viewBox="0 0 24 20" fill="none" stroke="currentColor" strokeWidth={1.6} aria-hidden="true">
              <path d={preset.id === 'hold'
                ? 'M2 16 H22 V4'
                : `M2 16 C${(2 + 20 * preset.bezier.x1).toFixed(2)} ${(16 - 12 * preset.bezier.y1).toFixed(2)} ${(2 + 20 * preset.bezier.x2).toFixed(2)} ${(16 - 12 * preset.bezier.y2).toFixed(2)} 22 4`} />
            </svg>
          </Button>
        ))}
      </div>
      <div className="mx-auto overflow-hidden rounded-sm border border-divider bg-neutral-50" style={{ aspectRatio: `${VIEW_W} / ${VIEW_H}`, width: '100%', maxWidth: 216 }}>
        <svg
          ref={svgRef}
          viewBox={`0 0 ${VIEW_W} ${VIEW_H}`}
          className="block size-full touch-none select-none text-accent-600"
          role="group"
          aria-label={t`关键帧曲线：${segment.left.time.toFixed(2)}s 至 ${segment.right.time.toFixed(2)}s`}
          data-testid="keyframe-curve-svg"
        >
          {/* Unit square plot frame with overshoot headroom above & below */}
          <rect x={PAD_X} y={HEADROOM} width={PLOT_SIZE} height={PLOT_SIZE} className="fill-bg stroke-neutral-300" strokeWidth={0.75} />
          {[0.25, 0.5, 0.75].map((grid) => (
            <g key={grid}>
              <line x1={toX(grid)} x2={toX(grid)} y1={HEADROOM} y2={HEADROOM + PLOT_SIZE} className="stroke-neutral-200" strokeWidth={0.5} />
              <line x1={PAD_X} x2={PAD_X + PLOT_SIZE} y1={toY(grid)} y2={toY(grid)} className="stroke-neutral-200" strokeWidth={0.5} />
            </g>
          ))}
          <line x1={p0.x} y1={p0.y} x2={p3.x} y2={p3.y} className="stroke-neutral-300" strokeWidth={0.6} strokeDasharray="2.5 3" />
          {isBezierEditable ? (
            <>
              <line x1={p0.x} y1={p0.y} x2={p1.x} y2={p1.y} stroke="currentColor" strokeOpacity={0.55} strokeWidth={1.1} />
              <line x1={p3.x} y1={p3.y} x2={p2.x} y2={p2.y} stroke="currentColor" strokeOpacity={0.55} strokeWidth={1.1} />
            </>
          ) : null}
          {progress > 0 && progress < 1 && (
            <line x1={toX(progress)} x2={toX(progress)} y1={HEADROOM} y2={HEADROOM + PLOT_SIZE} stroke="currentColor" strokeWidth={0.8} strokeDasharray="2 1" />
          )}
          <path d={path} fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" data-testid="keyframe-curve-path" />
          <circle cx={p0.x} cy={p0.y} r={2.8} fill="currentColor" />
          <circle cx={p3.x} cy={p3.y} r={2.8} fill="currentColor" />
          {isBezierEditable ? (['p1', 'p2'] as const).map((key) => {
            const point = key === 'p1' ? p1 : p2;
            const valueX = round3(key === 'p1' ? handles.x1 : handles.x2);
            const valueY = round3(key === 'p1' ? handles.y1 : handles.y2);
            const active = dragging?.key === key || hover === key;
            return (
              <g key={key}>
                <circle
                  cx={point.x}
                  cy={point.y}
                  r={10}
                  fill="transparent"
                  role="slider"
                  tabIndex={readOnly ? -1 : 0}
                  aria-label={handleLabels[key]}
                  aria-valuemin={DRAG_Y_MIN}
                  aria-valuemax={DRAG_Y_MAX}
                  aria-valuenow={valueY}
                  aria-valuetext={draft === null
                    ? `x ${valueX}, y ${valueY}`
                    : t`x ${valueX}, y ${valueY}（预览，按 Enter 提交，Esc 取消）`}
                  aria-disabled={readOnly || undefined}
                  data-bezier-handle={key}
                  data-bezier-x={valueX}
                  data-bezier-y={valueY}
                  className={cn(
                    'outline-none focus-visible:stroke-accent-800 focus-visible:stroke-[1.5px]',
                    readOnly ? 'cursor-not-allowed' : 'cursor-grab active:cursor-grabbing',
                  )}
                  onPointerDown={(event) => onPointerDown(key, event)}
                  onPointerMove={(event) => onPointerMove(key, event)}
                  onPointerUp={(event) => onPointerUp(key, event)}
                  onPointerCancel={cancel}
                  onLostPointerCapture={cancel}
                  onPointerEnter={() => setHover(key)}
                  onPointerLeave={() => setHover((current) => current === key ? null : current)}
                  onKeyDown={(event) => onHandleKeyDown(key, event)}
                  onBlur={() => { if (dragging === null && draftRef.current !== null) commitDraft(draftRef.current); }}
                />
                <circle
                  cx={point.x}
                  cy={point.y}
                  r={active ? 5.2 : 4.2}
                  strokeWidth={1.8}
                  className={cn('pointer-events-none fill-bg stroke-current', readOnly && 'opacity-60')}
                />
              </g>
            );
          }) : null}
        </svg>
      </div>
      {isBezierEditable ? (
        <label className="mt-1.5 flex items-center gap-1.5 text-xs text-neutral-600">
          <span className="shrink-0 font-mono text-xs">bezier</span>
          <CommitInput
            mono
            ground="bg"
            className="min-w-0 flex-1 px-1.5 text-xs"
            aria-label={t`贝塞尔控制点`}
            disabled={readOnly}
            value={bezierSummary}
            onCommit={(text) => {
              const parsed = parseBezierInput(text);
              if (parsed === null) return t`请输入 4 个数字：x1, y1, x2, y2（x 在 0–1）`;
              return commit(applySegmentBezier(clip, segment, parsed));
            }}
          />
        </label>
      ) : null}
      <p className="mt-1 text-xs text-neutral-500" aria-live="polite">
        {draft === null
          ? <Trans>二维拖动控制柄或方向键微调（X/Y）</Trans>
          : <Trans>松开或按 Enter 应用，Esc 取消</Trans>}
      </p>
    </div>
  );
}
