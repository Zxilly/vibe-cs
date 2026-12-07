import type { MediaAsset, Project, TextStyle, TimelineTrack } from '../../../shared/desktop/dto';
import {
  boundedName,
  byTimelineStart,
  clipAssetId,
  fileUrl,
  finiteNonNegative,
  finiteNumber,
  finitePositive,
  isRecord,
  positiveNumber,
  stringOrNull,
  targetPath,
  type ImportedClip,
  type ImportedTrack,
  type TimelineInterchangeExport,
} from './interchangeTypes';

export function exportOtio(project: Project, assets: readonly MediaAsset[]): TimelineInterchangeExport {
  const assetsById = new Map(assets.map((asset) => [asset.id, asset] as const));
  const warnings: string[] = [];
  const tracks = [...project.document.tracks]
    .filter((track) => !track.hidden)
    .toSorted((left, right) => left.order - right.order)
    .map((track) => {
      let cursor = 0;
      const children: unknown[] = [];
      for (const clip of [...track.clips].filter((item) => item.placement.enabled).toSorted(byTimelineStart)) {
        if (clip.placement.start > cursor + 1e-6) {
          children.push({
            OTIO_SCHEMA: 'Gap.1',
            name: '',
            source_range: otioTimeRange(0, clip.placement.start - cursor, project.document.fps),
            effects: [], markers: [], metadata: {}, enabled: true,
          });
        } else if (clip.placement.start < cursor - 1e-6) {
          warnings.push(`Track ${track.name}: overlapping clip ${clip.name} relies on Vibe CS timeline_start metadata.`);
        }
        const assetId = clipAssetId(clip);
        const asset = assetId === null ? null : assetsById.get(assetId) ?? null;
        children.push({
          OTIO_SCHEMA: 'Clip.2',
          name: clip.name,
          source_range: otioTimeRange(
            clip.placement.source_in,
            clip.placement.source_out - clip.placement.source_in,
            project.document.fps,
          ),
          effects: [],
          markers: [],
          enabled: clip.placement.enabled,
          metadata: {
            vibe_cs: {
              timeline_start_seconds: clip.placement.start,
              timeline_duration_seconds: clip.placement.duration,
              track_kind: track.kind,
              asset_id: assetId,
              speed: clip.placement.speed,
              reverse: clip.placement.reverse,
              text: clip.text,
            },
          },
          media_reference: asset === null
            ? { OTIO_SCHEMA: 'MissingReference.1', name: clip.name, metadata: {} }
            : {
                OTIO_SCHEMA: 'ExternalReference.1',
                name: asset.name,
                target_url: fileUrl(asset.path),
                available_range: asset.duration_seconds === null
                  ? null
                  : otioTimeRange(0, asset.duration_seconds, project.document.fps),
                metadata: { vibe_cs: { asset_id: asset.id } },
              },
        });
        cursor = Math.max(cursor, clip.placement.start + clip.placement.duration);
      }
      return {
        OTIO_SCHEMA: 'Track.1',
        name: track.name,
        kind: track.kind === 'audio' ? 'Audio' : 'Video',
        children,
        source_range: null,
        effects: [], markers: [],
        metadata: { vibe_cs: { track_kind: track.kind } },
        enabled: true,
      };
    });
  return {
    text: `${JSON.stringify({
      OTIO_SCHEMA: 'Timeline.1',
      name: project.name,
      global_start_time: null,
      metadata: { vibe_cs: { width: project.document.width, height: project.document.height, fps: project.document.fps } },
      tracks: { OTIO_SCHEMA: 'Stack.1', name: 'tracks', children: tracks, source_range: null, effects: [], markers: [], metadata: {}, enabled: true },
    }, null, 2)}\n`,
    warnings,
  };
}

export function importOtio(text: string): { tracks: ImportedTrack[]; warnings: string[] } {
  let root: unknown;
  try { root = JSON.parse(text); } catch { throw new Error('OTIO JSON is invalid.'); }
  if (!isRecord(root) || typeof root.OTIO_SCHEMA !== 'string' || !root.OTIO_SCHEMA.startsWith('Timeline.')) {
    throw new Error('OTIO root must be a Timeline.');
  }
  const stack = isRecord(root.tracks) ? root.tracks : null;
  if (stack === null || !Array.isArray(stack.children)) throw new Error('OTIO Timeline has no track stack.');
  const warnings: string[] = [];
  const tracks: ImportedTrack[] = [];
  for (const rawTrack of stack.children) {
    if (!isRecord(rawTrack) || !Array.isArray(rawTrack.children)) continue;
    const metadata = vibeMetadata(rawTrack.metadata);
    const kind = trackKind(metadata.track_kind, rawTrack.kind);
    let cursor = 0;
    const clips: ImportedClip[] = [];
    for (const child of rawTrack.children) {
      if (!isRecord(child)) continue;
      if (typeof child.OTIO_SCHEMA === 'string' && child.OTIO_SCHEMA.startsWith('Gap.')) {
        cursor += otioRange(child.source_range).duration;
        continue;
      }
      if (typeof child.OTIO_SCHEMA !== 'string' || !child.OTIO_SCHEMA.startsWith('Clip.')) {
        warnings.push(`Track ${typeof rawTrack.name === 'string' ? rawTrack.name : ''}: unsupported OTIO child was skipped.`);
        continue;
      }
      const source = otioRange(child.source_range);
      const clipMetadata = vibeMetadata(child.metadata);
      const reference = isRecord(child.media_reference) ? child.media_reference : {};
      const referenceMetadata = vibeMetadata(reference.metadata);
      const duration = finitePositive(clipMetadata.timeline_duration_seconds) ?? source.duration;
      const start = finiteNonNegative(clipMetadata.timeline_start_seconds) ?? cursor;
      clips.push({
        name: boundedName(child.name),
        start,
        duration,
        sourceIn: source.start,
        sourceOut: source.start + source.duration,
        assetId: stringOrNull(clipMetadata.asset_id) ?? stringOrNull(referenceMetadata.asset_id),
        sourcePath: targetPath(reference.target_url),
        enabled: child.enabled !== false,
        text: textStyleOrNull(clipMetadata.text),
      });
      cursor = Math.max(cursor, start + duration);
    }
    tracks.push({ name: boundedName(rawTrack.name), kind, clips });
  }
  return { tracks, warnings };
}

function otioTimeRange(start: number, duration: number, rate: number): unknown {
  return {
    OTIO_SCHEMA: 'TimeRange.1',
    start_time: { OTIO_SCHEMA: 'RationalTime.1', value: start * rate, rate },
    duration: { OTIO_SCHEMA: 'RationalTime.1', value: duration * rate, rate },
  };
}

function otioRange(value: unknown): { start: number; duration: number } {
  if (!isRecord(value)) return { start: 0, duration: 0 };
  return { start: rationalSeconds(value.start_time), duration: rationalSeconds(value.duration) };
}

function rationalSeconds(value: unknown): number {
  if (!isRecord(value)) return 0;
  const rate = positiveNumber(value.rate) ?? 1;
  return Math.max(0, (finiteNumber(value.value) ?? 0) / rate);
}

function trackKind(metadataKind: unknown, otioKind: unknown): TimelineTrack['kind'] {
  if (metadataKind === 'audio' || metadataKind === 'text' || metadataKind === 'caption' || metadataKind === 'overlay' || metadataKind === 'video') return metadataKind;
  return otioKind === 'Audio' ? 'audio' : 'video';
}

function textStyleOrNull(value: unknown): TextStyle | null {
  if (!isRecord(value)
    || typeof value.content !== 'string'
    || typeof value.font_family !== 'string'
    || typeof value.font_size !== 'number'
    || typeof value.color !== 'string'
    || typeof value.align !== 'string') return null;
  return {
    content: value.content,
    font_family: value.font_family,
    font_asset_id: typeof value.font_asset_id === 'string' ? value.font_asset_id : null,
    font_size: value.font_size,
    color: value.color,
    background: typeof value.background === 'string' ? value.background : null,
    align: value.align,
  };
}

function vibeMetadata(value: unknown): Record<string, unknown> {
  return isRecord(value) && isRecord(value.vibe_cs) ? value.vibe_cs : {};
}
