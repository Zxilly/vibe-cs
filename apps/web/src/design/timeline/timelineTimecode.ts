import { formatFrameTimecode } from './timeScale';

export type TimelineTimeDisplayMode = 'timecode' | 'frames';

export function formatTimelinePosition(seconds: number, fps: number, mode: TimelineTimeDisplayMode): string {
  const frames = Math.max(0, Math.round(seconds * fps));
  return mode === 'frames' ? String(frames) : formatFrameTimecode(frames / fps, fps);
}

interface FrameTimecode {
  readonly hours: number;
  readonly minutes: number;
  readonly seconds: number;
  readonly frames: number;
}

function parseFrameTimecode(input: string): FrameTimecode | null {
  const parts = input.split(':');
  if (parts.length !== 4 || parts.some((part) => !/^\d+$/u.test(part))) return null;
  return {
    hours: Number(parts[0]),
    minutes: Number(parts[1]),
    seconds: Number(parts[2]),
    frames: Number(parts[3]),
  };
}

export function parseTimelinePosition(value: string, fps: number, mode: TimelineTimeDisplayMode): number | null {
  const input = value.trim();
  if (mode === 'frames') {
    if (!/^\d+$/u.test(input)) return null;
    return Number(input) / fps;
  }
  const tc = parseFrameTimecode(input);
  if (tc === null || tc.minutes >= 60 || tc.seconds >= 60 || tc.frames >= fps) return null;
  return tc.hours * 3_600 + tc.minutes * 60 + tc.seconds + tc.frames / fps;
}
