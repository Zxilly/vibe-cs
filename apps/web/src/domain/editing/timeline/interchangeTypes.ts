import type {
  EditingDocument,
  MediaAsset,
  ProjectEditOperation,
  TextStyle,
  TimelineClip,
  TimelineTrack,
} from '../../../shared/desktop/dto';
import { DEFAULT_EDITOR_TEXT_BACKGROUND, DEFAULT_EDITOR_TEXT_COLOR } from '../../../design/timeline';

export type TimelineInterchangeFormat = 'otio' | 'xml' | 'edl';

export interface TimelineInterchangeExport {
  readonly text: string;
  readonly warnings: readonly string[];
}

export interface TimelineInterchangeImport {
  readonly operations: readonly ProjectEditOperation[];
  readonly warnings: readonly string[];
  readonly trackCount: number;
  readonly clipCount: number;
}

export interface ImportedClip {
  readonly name: string;
  readonly start: number;
  readonly duration: number;
  readonly sourceIn: number;
  readonly sourceOut: number;
  readonly assetId: string | null;
  readonly sourcePath: string | null;
  readonly enabled: boolean;
  readonly text: TextStyle | null;
}

export interface ImportedTrack {
  readonly name: string;
  readonly kind: TimelineTrack['kind'];
  readonly clips: readonly ImportedClip[];
}

export function interchangeOperations(
  imported: readonly ImportedTrack[],
  document: EditingDocument,
  assets: readonly MediaAsset[],
  createId: () => string,
): ProjectEditOperation[] {
  const firstVideo = imported.find((track) => track.kind === 'video' || track.kind === 'overlay') ?? null;
  const tracks = [
    firstVideo === null ? { name: 'Story', kind: 'video' as const, clips: [] } : firstVideo,
    ...imported.filter((track) => track !== firstVideo),
  ].map((track, order) => materializeTrack(track, order === 0 ? document.story_track_id : createId(), order, assets, createId));
  const operations: ProjectEditOperation[] = [{
    op: 'replace_track',
    track_id: document.story_track_id,
    track: { ...tracks[0]!, id: document.story_track_id, kind: 'video', order: 0 },
  }];
  for (const track of document.tracks.filter((track) => track.id !== document.story_track_id)) {
    operations.push({ op: 'remove_track', track_id: track.id });
  }
  tracks.slice(1).forEach((track, index) => operations.push({ op: 'insert_track', index: index + 1, track }));
  operations.push({ op: 'replace_markers', markers: [] });
  return operations;
}

function materializeTrack(
  track: ImportedTrack,
  id: string,
  order: number,
  assets: readonly MediaAsset[],
  createId: () => string,
): TimelineTrack {
  return {
    id,
    name: track.name || (order === 0 ? 'Story' : `Track ${order + 1}`),
    kind: track.kind,
    order,
    muted: false, solo: false, volume: 1, pan: 0, keyframes: [], locked: false, hidden: false,
    clips: track.clips.map((clip) => materializeClip(clip, track.kind, assets, createId)),
  };
}

function materializeClip(
  clip: ImportedClip,
  kind: TimelineTrack['kind'],
  assets: readonly MediaAsset[],
  createId: () => string,
): TimelineClip {
  const asset = resolveAsset(clip.assetId, clip.sourcePath, assets);
  const text = kind === 'text' || kind === 'caption'
    ? clip.text ?? {
        content: clip.name,
        font_family: 'Arial',
        font_asset_id: null,
        font_size: kind === 'caption' ? 48 : 72,
        color: DEFAULT_EDITOR_TEXT_COLOR,
        background: DEFAULT_EDITOR_TEXT_BACKGROUND,
        align: 'center',
      }
    : clip.text;
  return {
    id: createId(),
    name: clip.name,
    capture_intent: null,
    material: asset === null || text !== null
      ? { kind: 'planned' }
      : { kind: 'asset', asset_id: asset.id, media_duration_seconds: asset.duration_seconds ?? clip.sourceOut },
    placement: {
      start: clip.start,
      duration: clip.duration,
      source_in: clip.sourceIn,
      source_out: clip.sourceOut,
      speed: 1,
      reverse: false,
      frame_hold_source_time: null,
      volume: 1,
      pan: 0,
      enabled: clip.enabled,
    },
    transform: { x: 0, y: kind === 'caption' ? 360 : 0, scale_x: 1, scale_y: 1, rotation: 0, opacity: 1 },
    effects: [],
    transitions: { video_in: null, video_out: null, audio_in: null, audio_out: null },
    text,
    metadata: asset === null && clip.sourcePath !== null
      ? { interchange_source_path: clip.sourcePath, interchange_unlinked: true }
      : {},
    group_id: null,
    link_group_id: null,
    keyframes: [],
    speed_segments: [],
  };
}

function resolveAsset(id: string | null, path: string | null, assets: readonly MediaAsset[]): MediaAsset | null {
  if (id !== null) {
    const exact = assets.find((asset) => asset.id.toLowerCase() === id.toLowerCase());
    if (exact !== undefined) return exact;
  }
  if (path === null) return null;
  const normalized = normalizePath(path);
  return assets.find((asset) => normalizePath(asset.path) === normalized)
    ?? assets.find((asset) => fileName(asset.path).toLowerCase() === fileName(path).toLowerCase())
    ?? null;
}

export function storyTrack(document: EditingDocument): TimelineTrack {
  const story = document.tracks.find((track) => track.id === document.story_track_id);
  if (story === undefined) throw new Error('Project has no Story track.');
  return story;
}

export function nonStoryWarnings(document: EditingDocument, format: string): string[] {
  const omitted = document.tracks.filter((track) => track.id !== document.story_track_id && !track.hidden && track.clips.some((clip) => clip.placement.enabled));
  return omitted.length === 0 ? [] : [`${format} subset exports Story video only; ${omitted.length} non-Story track(s) were omitted.`];
}

export function clipAssetId(clip: TimelineClip): string | null {
  return clip.material.kind === 'take' || clip.material.kind === 'asset' ? clip.material.asset_id : null;
}

export function targetPath(value: unknown): string | null {
  if (typeof value !== 'string' || value.trim() === '') return null;
  if (!value.toLowerCase().startsWith('file:')) return value;
  try {
    const url = new URL(value);
    const decoded = decodeURIComponent(url.pathname);
    return /^\/[A-Za-z]:/u.test(decoded) ? decoded.slice(1) : decoded;
  } catch { return value; }
}

export function fileUrl(path: string): string {
  const normalized = path.replace(/^\\\\\?\\/u, '').replaceAll('\\', '/');
  return `file:///${encodeURI(normalized).replaceAll('#', '%23')}`;
}

function normalizePath(path: string): string {
  return path.replace(/^\\\\\?\\/u, '').replaceAll('\\', '/').replace(/^\//u, '').toLowerCase();
}

function fileName(path: string): string {
  return path.replaceAll('\\', '/').split('/').at(-1) ?? path;
}

export function boundedName(value: unknown): string {
  return typeof value === 'string' && value.trim() ? value.trim().slice(0, 512) : 'Untitled';
}

export function positiveNumber(value: unknown): number | null {
  const numberValue = finiteNumber(Number(value));
  return numberValue !== null && numberValue > 0 ? numberValue : null;
}

export function finitePositive(value: unknown): number | null {
  const numberValue = finiteNumber(value);
  return numberValue !== null && numberValue > 0 ? numberValue : null;
}

export function finiteNonNegative(value: unknown): number | null {
  const numberValue = finiteNumber(value);
  return numberValue !== null && numberValue >= 0 ? numberValue : null;
}

export function finiteNumber(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

export function stringOrNull(value: unknown): string | null {
  return typeof value === 'string' && value.trim() ? value : null;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function byTimelineStart(left: TimelineClip, right: TimelineClip): number {
  return left.placement.start - right.placement.start || left.id.localeCompare(right.id);
}
