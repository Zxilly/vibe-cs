import { t } from '@lingui/core/macro';

import { toast } from '../../../../design/feedback';
import type { NativeShell } from '../../../../data/nativeShell';
import type { ProjectSourcePatch, ProjectSourceRange } from '../../../../domain/editing/ProjectMediaWorkspace';
import {
  exportTimelineInterchange,
  importTimelineInterchange,
  interchangeFormatFromPath,
  type TimelineInterchangeFormat,
} from '../../../../domain/editing/timelineInterchange';
import type {
  MediaAsset,
  Project,
  ProjectEditOperation,
  ProjectPatchResult,
  ProjectPatchScope,
  TimelineClip,
} from '../../../../shared/desktop/dto';

export type EditingLens = 'quick' | 'multitrack';

export interface ProjectExportDraft {
  readonly encoder: 'auto' | 'libopenh264';
  readonly quality: number;
  readonly sourceRange: 'sequence' | 'in_out';
}

export type ExternalConfirmation =
  | { readonly kind: 'export'; readonly draft: ProjectExportDraft };

export interface PendingFitEdit {
  readonly asset: MediaAsset;
  readonly mode: 'insert' | 'overwrite';
  readonly sourceRange: ProjectSourceRange;
  readonly sourcePatch: ProjectSourcePatch;
}

export interface MediaTargetTrackIds {
  readonly video: string | null;
  readonly audio: string | null;
}

export interface TrimPlaybackRange {
  readonly start: number;
  readonly end: number;
}

export interface MatchedSourceFrame {
  readonly clipId: string;
  readonly sourceTime: number;
}

export function projectWithPreviewClips(project: Project, clips: readonly TimelineClip[]): Project {
  if (clips.length === 0) return project;
  const previews = new Map(clips.map((clip) => [clip.id, clip]));
  const tracks = project.document.tracks.map((track) => ({
    ...track,
    clips: track.clips.map((clip) => previews.get(clip.id) ?? clip),
  }));
  return {
    ...project,
    document: {
      ...project.document,
      duration_seconds: tracks.flatMap((track) => track.clips)
        .filter((clip) => clip.placement.enabled)
        .reduce((duration, clip) => Math.max(duration, clip.placement.start + clip.placement.duration), 0),
      tracks,
    },
  };
}

export function findClip(project: Project, clipId: string | null) {
  if (clipId === null) return null;
  for (const track of project.document.tracks) {
    const clip = track.clips.find((candidate) => candidate.id === clipId);
    if (clip !== undefined) return { track, clip };
  }
  return null;
}

const NON_TEXT_INPUT_TYPES = new Set([
  'range',
  'checkbox',
  'radio',
  'button',
  'submit',
  'reset',
  'color',
  'file',
  'image',
]);

export function isWorkspaceTextEditingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target instanceof HTMLInputElement) return !NON_TEXT_INPUT_TYPES.has(target.type);
  return target.isContentEditable || target.matches('textarea, select, [role="textbox"]');
}

export function expandClipSelection(
  project: Project,
  clipIds: readonly string[],
  includeLinks: boolean,
): readonly string[] {
  const selected = new Set(clipIds);
  const anchor = clipIds[clipIds.length - 1];
  const clips = project.document.tracks.flatMap((track) => track.clips);
  let changed = true;
  while (changed) {
    changed = false;
    const groups = new Set(clips.filter((clip) => selected.has(clip.id) && clip.group_id !== null).map((clip) => clip.group_id!));
    const links = includeLinks
      ? new Set(clips.filter((clip) => selected.has(clip.id) && clip.link_group_id !== null).map((clip) => clip.link_group_id!))
      : new Set<string>();
    for (const clip of clips) {
      if (selected.has(clip.id)) continue;
      if ((clip.group_id !== null && groups.has(clip.group_id))
        || (clip.link_group_id !== null && links.has(clip.link_group_id))) {
        selected.add(clip.id);
        changed = true;
      }
    }
  }
  const expanded = [...selected];
  return anchor === undefined
    ? expanded
    : [...expanded.filter((clipId) => clipId !== anchor), anchor];
}

export async function exportTimelineInterchangeFile({
  nativeShell,
  current,
  assets,
  format,
}: {
  readonly nativeShell: NativeShell;
  readonly current: Project;
  readonly assets: readonly MediaAsset[];
  readonly format: TimelineInterchangeFormat;
}): Promise<void> {
  if (!nativeShell.available) return;
  const result = exportTimelineInterchange(current, assets, format);
  // Windows forbids these characters, the C0 controls included, in file names.
  // oxlint-disable-next-line eslint/no-control-regex -- the control range is the point of the pattern
  const baseName = current.name.trim().replace(/[<>:"/\\|?*\u0000-\u001F]/gu, '-').slice(0, 100) || 'timeline';
  const path = await nativeShell.saveBytes({
    title: t`导出时间轴互换文件`,
    defaultFileName: `${baseName}.${format}`,
    filters: [{ name: format === 'otio' ? 'OpenTimelineIO' : format === 'xml' ? 'Final Cut Pro XML' : 'CMX3600 EDL', extensions: [format] }],
    bytes: new TextEncoder().encode(result.text),
  });
  if (path !== null) {
    toast.success(t`时间轴互换文件已导出`, {
      description: result.warnings.length === 0 ? path : `${path}\n${result.warnings.join('\n')}`,
    });
  }
}

export async function importTimelineInterchangeFile({
  nativeShell,
  current,
  assets,
  mutate,
}: {
  readonly nativeShell: NativeShell;
  readonly current: Project;
  readonly assets: readonly MediaAsset[];
  readonly mutate: (
    summary: string,
    scope: ProjectPatchScope,
    operations: ProjectEditOperation[],
    onSuccess?: (result: ProjectPatchResult) => void,
  ) => void;
}): Promise<void> {
  if (!nativeShell.available) return;
  const path = await nativeShell.chooseFile({
    title: t`导入时间轴互换文件`,
    filters: [
      { name: 'Timeline interchange', extensions: ['otio', 'xml', 'edl'] },
    ],
  });
  if (path === null) return;
  const format = interchangeFormatFromPath(path);
  if (format === null) throw new Error('Unsupported timeline interchange extension.');
  const bytes = await nativeShell.readBytes(path);
  const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes).replace(/^\uFEFF/u, '');
  const result = importTimelineInterchange(
    text,
    format,
    current.document,
    assets,
    () => globalThis.crypto.randomUUID(),
  );
  mutate(
    `导入 ${format.toUpperCase()} 时间轴`,
    { kind: 'project' },
    [...result.operations],
    () => toast.success(t`时间轴互换文件已导入`, {
      description: result.warnings.length === 0
        ? `${result.trackCount} tracks · ${result.clipCount} clips`
        : result.warnings.join('\n'),
    }),
  );
}
