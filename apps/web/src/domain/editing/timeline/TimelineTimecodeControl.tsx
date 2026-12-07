import { t } from '@lingui/core/macro';
import { MoveHorizontal } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';

import { Tooltip } from '../../../design/feedback';
import { Button, Input } from '../../../design/primitives';
import {
  formatTimelinePosition,
  parseTimelinePosition,
  type TimelineTimeDisplayMode,
} from '../../../design/timeline/timelineTimecode';

export function TimelineTimecodeControl({ seconds, durationSeconds, fps, mode, onModeChange, onSeek }: {
  readonly seconds: number;
  readonly durationSeconds: number;
  readonly fps: number;
  readonly mode: TimelineTimeDisplayMode;
  readonly onModeChange: (mode: TimelineTimeDisplayMode) => void;
  readonly onSeek: (seconds: number) => void;
}) {
  const formatted = formatTimelinePosition(seconds, fps, mode);
  const [draft, setDraft] = useState(formatted);
  const [editing, setEditing] = useState(false);
  const cancelCommitRef = useRef(false);
  const gesture = useRef<{ readonly pointerId: number; readonly clientX: number; readonly seconds: number } | null>(null);
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- shows the formatted value again whenever the field is not being edited
    if (!editing) setDraft(formatted);
  }, [editing, formatted]);
  const commit = () => {
    if (cancelCommitRef.current) {
      cancelCommitRef.current = false;
      setEditing(false);
      setDraft(formatted);
      return;
    }
    const parsed = parseTimelinePosition(draft, fps, mode);
    setEditing(false);
    if (parsed === null) setDraft(formatted);
    else onSeek(Math.min(durationSeconds, Math.max(0, parsed)));
  };
  return (
    <span className="flex h-[var(--h-ctl-sm)] items-center overflow-hidden rounded-sm border border-divider bg-bg">
      <Tooltip content={mode === 'timecode' ? t`切换为总帧计数` : t`切换为 HH:MM:SS:FF 时间码`} side="top">
        <Button
          variant="ghost"
          size="xs"
          className="h-full rounded-none border-0 border-r border-divider px-1.5 font-mono text-text"
          aria-label={t`切换时间显示模式`}
          onClick={() => onModeChange(mode === 'timecode' ? 'frames' : 'timecode')}
        >{mode === 'timecode' ? 'TC' : 'F'}</Button>
      </Tooltip>
      <Input
        variant="plain"
        size="xs"
        mono
        className="h-full flex-1 px-1.5 text-center text-text outline-none focus:bg-accent-100"
        aria-label={mode === 'timecode' ? t`播放头时间码` : t`播放头帧计数`}
        inputMode="numeric"
        value={draft}
        onFocus={(event) => {
          cancelCommitRef.current = false;
          setEditing(true);
          event.currentTarget.select();
        }}
        onChange={(event) => setDraft(event.currentTarget.value)}
        onBlur={commit}
        onKeyDown={(event) => {
          if (event.key === 'Enter') {
            event.preventDefault();
            commit();
            event.currentTarget.blur();
          }
          else if (event.key === 'Escape') {
            cancelCommitRef.current = true;
            event.currentTarget.blur();
          }
        }}
      />
      <Tooltip content={t`水平拖动预览；方向键调整 1 帧，Shift 调整 5 帧`} side="top">
        <Button
          variant="ghost"
          size="xs"
          icon
          role="slider"
          className="h-full w-7 touch-none rounded-none border-0 border-l border-divider text-text"
          aria-label={t`拖动播放头时间码`}
          aria-valuemin={0}
          aria-valuemax={durationSeconds}
          aria-valuenow={seconds}
          onPointerDown={(event) => {
            if (event.button !== 0) return;
            event.preventDefault();
            event.currentTarget.setPointerCapture?.(event.pointerId);
            gesture.current = { pointerId: event.pointerId, clientX: event.clientX, seconds };
          }}
          onPointerMove={(event) => {
            const active = gesture.current;
            if (active === null || active.pointerId !== event.pointerId) return;
            event.preventDefault();
            const pixelsPerFrame = event.shiftKey ? 12 : 4;
            const frameDelta = Math.round((event.clientX - active.clientX) / pixelsPerFrame);
            onSeek(Math.min(durationSeconds, Math.max(0, active.seconds + frameDelta / fps)));
          }}
          onPointerUp={(event) => {
            if (gesture.current?.pointerId !== event.pointerId) return;
            gesture.current = null;
            event.currentTarget.releasePointerCapture?.(event.pointerId);
          }}
          onPointerCancel={() => { gesture.current = null; }}
          onKeyDown={(event) => {
            if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
            event.preventDefault();
            const direction = event.key === 'ArrowRight' ? 1 : -1;
            onSeek(seconds + direction * (event.shiftKey ? 5 : 1) / fps);
          }}
        >
          <MoveHorizontal className="size-3" aria-hidden="true" />
        </Button>
      </Tooltip>
    </span>
  );
}
