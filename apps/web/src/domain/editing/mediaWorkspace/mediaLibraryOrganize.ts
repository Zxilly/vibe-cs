import type { ProjectMediaItem } from './types';

export type MediaKindCategory = 'video' | 'audio' | 'image';
export type MediaKindFilter = 'all' | MediaKindCategory;
/** `project` keeps the Project order the workspace derived, so default navigation is unchanged. */
export type MediaSortKey = 'project' | 'name' | 'duration' | 'usage';
export type MediaGroupBy = 'state' | 'kind';

export const MEDIA_KIND_FILTERS: readonly MediaKindFilter[] = ['all', 'video', 'audio', 'image'];
const MEDIA_KIND_ORDER: readonly MediaKindCategory[] = ['video', 'audio', 'image'];
const NAME_COLLATOR = new Intl.Collator('zh-CN', { numeric: true, sensitivity: 'base' });

export function mediaKindCategory(item: ProjectMediaItem): MediaKindCategory {
  return item.isStillImage ? 'image' : item.kind;
}

export function mediaKindCounts(items: readonly ProjectMediaItem[]): Readonly<Record<MediaKindFilter, number>> {
  const counts: Record<MediaKindFilter, number> = { all: items.length, video: 0, audio: 0, image: 0 };
  for (const item of items) counts[mediaKindCategory(item)] += 1;
  return counts;
}

function compareMediaItems(left: ProjectMediaItem, right: ProjectMediaItem, sort: Exclude<MediaSortKey, 'project'>): number {
  switch (sort) {
    case 'name':
      return NAME_COLLATOR.compare(left.name, right.name);
    case 'duration':
      return (right.durationSeconds ?? -1) - (left.durationSeconds ?? -1);
    case 'usage':
      return Number(right.timelineClip !== null) - Number(left.timelineClip !== null);
  }
}

/** Applies the quick type filter and a stable sort without changing item identity. */
export function organizeMediaItems(
  items: readonly ProjectMediaItem[],
  kind: MediaKindFilter,
  sort: MediaSortKey,
): readonly ProjectMediaItem[] {
  const kept = kind === 'all' ? items : items.filter((item) => mediaKindCategory(item) === kind);
  if (sort === 'project') return kept;
  return kept.toSorted((left, right) => compareMediaItems(left, right, sort));
}

export function groupMediaItemsByKind(
  items: readonly ProjectMediaItem[],
): readonly { readonly kind: MediaKindCategory; readonly items: readonly ProjectMediaItem[] }[] {
  return MEDIA_KIND_ORDER
    .map((kind) => ({ kind, items: items.filter((item) => mediaKindCategory(item) === kind) }))
    .filter((group) => group.items.length > 0);
}

/** Quantizes hover-scrub time so pointer movement requests at most `steps` distinct thumbnails. */
export function hoverScrubTime(
  range: { readonly start: number; readonly end: number },
  fraction: number,
  steps = 8,
): number {
  const span = Math.max(0, range.end - range.start);
  const clamped = Math.min(1, Math.max(0, fraction));
  const step = Math.min(steps - 1, Math.floor(clamped * steps));
  return range.start + (span * step) / steps;
}
