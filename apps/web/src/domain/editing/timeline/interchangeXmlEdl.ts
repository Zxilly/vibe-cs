import type { MediaAsset, Project } from '../../../shared/desktop/dto';
import {
  boundedName,
  byTimelineStart,
  clipAssetId,
  fileUrl,
  finiteNumber,
  nonStoryWarnings,
  positiveNumber,
  storyTrack,
  targetPath,
  type ImportedClip,
  type ImportedTrack,
  type TimelineInterchangeExport,
} from './interchangeTypes';

export function exportFcpXml(project: Project, assets: readonly MediaAsset[]): TimelineInterchangeExport {
  const story = storyTrack(project.document);
  const assetsById = new Map(assets.map((asset) => [asset.id, asset] as const));
  const fps = project.document.fps;
  const clips = story.clips.filter((clip) => clip.placement.enabled).toSorted(byTimelineStart);
  const warnings = nonStoryWarnings(project.document, 'Final Cut Pro XML');
  const clipItems = clips.map((clip, index) => {
    const assetId = clipAssetId(clip);
    const asset = assetId === null ? null : assetsById.get(assetId) ?? null;
    if (asset === null) warnings.push(`Unlinked clip ${clip.name} exports without a file path.`);
    return `<clipitem id="clipitem-${index + 1}"><name>${xml(clip.name)}</name><enabled>${clip.placement.enabled ? 'TRUE' : 'FALSE'}</enabled><start>${frames(clip.placement.start, fps)}</start><end>${frames(clip.placement.start + clip.placement.duration, fps)}</end><in>${frames(clip.placement.source_in, fps)}</in><out>${frames(clip.placement.source_out, fps)}</out><file id="file-${index + 1}"><name>${xml(asset?.name ?? clip.name)}</name><pathurl>${xml(asset === null ? '' : fileUrl(asset.path))}</pathurl><rate><timebase>${fps}</timebase><ntsc>FALSE</ntsc></rate></file><logginginfo><lognote>${xml(assetId === null ? '' : `vibe-cs-asset-id:${assetId}`)}</lognote></logginginfo></clipitem>`;
  }).join('');
  return {
    text: `<?xml version="1.0" encoding="UTF-8"?>\n<xmeml version="5"><sequence id="sequence-1"><name>${xml(project.name)}</name><duration>${frames(project.document.duration_seconds, fps)}</duration><rate><timebase>${fps}</timebase><ntsc>FALSE</ntsc></rate><media><video><format><samplecharacteristics><width>${project.document.width}</width><height>${project.document.height}</height></samplecharacteristics></format><track>${clipItems}</track></video></media></sequence></xmeml>\n`,
    warnings,
  };
}

export function exportCmxEdl(project: Project, assets: readonly MediaAsset[]): TimelineInterchangeExport {
  const story = storyTrack(project.document);
  const assetsById = new Map(assets.map((asset) => [asset.id, asset] as const));
  const fps = project.document.fps;
  const warnings = nonStoryWarnings(project.document, 'CMX3600 EDL');
  const events: string[] = [`TITLE: ${project.name}`, 'FCM: NON-DROP FRAME', ''];
  story.clips.filter((clip) => clip.placement.enabled).toSorted(byTimelineStart).forEach((clip, index) => {
    const assetId = clipAssetId(clip);
    const asset = assetId === null ? null : assetsById.get(assetId) ?? null;
    const reel = reelName(asset?.name ?? clip.name);
    events.push(`${String(index + 1).padStart(3, '0')}  ${reel.padEnd(8)} V     C        ${timecode(clip.placement.source_in, fps)} ${timecode(clip.placement.source_out, fps)} ${timecode(clip.placement.start, fps)} ${timecode(clip.placement.start + clip.placement.duration, fps)}`);
    events.push(`* FROM CLIP NAME: ${clip.name}`);
    if (assetId !== null) events.push(`* VIBE-CS-ASSET-ID: ${assetId}`);
    if (asset !== null) events.push(`* SOURCE FILE: ${asset.path}`);
    events.push('');
  });
  return { text: `${events.join('\r\n')}\r\n`, warnings };
}

export function importFcpXml(text: string, fallbackFps: number): { tracks: ImportedTrack[]; warnings: string[] } {
  const xmlDocument = new DOMParser().parseFromString(text, 'application/xml');
  if (xmlDocument.querySelector('parsererror') !== null) throw new Error('Final Cut Pro XML is invalid.');
  const sequence = xmlDocument.querySelector('xmeml > sequence');
  if (sequence === null) throw new Error('Final Cut Pro XML has no sequence.');
  const fps = positiveNumber(sequence.querySelector(':scope > rate > timebase')?.textContent) ?? fallbackFps;
  const clips: ImportedClip[] = [...sequence.querySelectorAll(':scope > media > video > track > clipitem')].map((item) => {
    const startFrame = number(item, ':scope > start');
    const endFrame = number(item, ':scope > end');
    const sourceIn = number(item, ':scope > in') / fps;
    const sourceOut = number(item, ':scope > out') / fps;
    const note = item.querySelector(':scope > logginginfo > lognote')?.textContent ?? '';
    const assetId = note.match(/vibe-cs-asset-id:([0-9a-f-]{36})/iu)?.[1] ?? null;
    return {
      name: boundedName(item.querySelector(':scope > name')?.textContent),
      start: startFrame / fps,
      duration: Math.max(1 / fps, (endFrame - startFrame) / fps),
      sourceIn,
      sourceOut: Math.max(sourceIn + 1 / fps, sourceOut),
      assetId,
      sourcePath: targetPath(item.querySelector(':scope > file > pathurl')?.textContent),
      enabled: item.querySelector(':scope > enabled')?.textContent?.trim().toUpperCase() !== 'FALSE',
      text: null,
    };
  });
  return { tracks: [{ name: 'Story', kind: 'video', clips }], warnings: [] };
}

export function importCmxEdl(text: string, fps: number): { tracks: ImportedTrack[]; warnings: string[] } {
  const lines = text.replaceAll('\r\n', '\n').split('\n');
  const clips: ImportedClip[] = [];
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index] ?? '';
    const match = line.match(/^\s*\d+\s+\S+\s+V\s+C\s+(\d{2}:\d{2}:\d{2}:\d{2})\s+(\d{2}:\d{2}:\d{2}:\d{2})\s+(\d{2}:\d{2}:\d{2}:\d{2})\s+(\d{2}:\d{2}:\d{2}:\d{2})/u);
    if (match === null) continue;
    const comments: string[] = [];
    while ((lines[index + 1] ?? '').startsWith('*')) comments.push(lines[index += 1] ?? '');
    const sourceIn = parseTimecode(match[1]!, fps);
    const sourceOut = parseTimecode(match[2]!, fps);
    const start = parseTimecode(match[3]!, fps);
    const end = parseTimecode(match[4]!, fps);
    clips.push({
      name: commentValue(comments, '* FROM CLIP NAME:') || `EDL ${clips.length + 1}`,
      start,
      duration: Math.max(1 / fps, end - start),
      sourceIn,
      sourceOut: Math.max(sourceIn + 1 / fps, sourceOut),
      assetId: commentValue(comments, '* VIBE-CS-ASSET-ID:') || null,
      sourcePath: commentValue(comments, '* SOURCE FILE:') || null,
      enabled: true,
      text: null,
    });
  }
  if (clips.length === 0) throw new Error('CMX3600 EDL contains no supported video events.');
  return { tracks: [{ name: 'Story', kind: 'video', clips }], warnings: [] };
}

function commentValue(comments: readonly string[], prefix: string): string {
  const comment = comments.find((candidate) => candidate.startsWith(prefix));
  return comment?.slice(prefix.length).trim() ?? '';
}

function timecode(seconds: number, fps: number): string {
  const total = Math.max(0, Math.round(seconds * fps));
  const framesValue = total % fps;
  const totalSeconds = Math.floor(total / fps);
  const secs = totalSeconds % 60;
  const minutes = Math.floor(totalSeconds / 60) % 60;
  const hours = Math.floor(totalSeconds / 3_600);
  return [hours, minutes, secs, framesValue].map((part) => String(part).padStart(2, '0')).join(':');
}

function parseTimecode(value: string, fps: number): number {
  const [hours, minutes, seconds, frame] = value.split(':').map(Number);
  return ((hours ?? 0) * 3_600 + (minutes ?? 0) * 60 + (seconds ?? 0)) + (frame ?? 0) / fps;
}

function frames(seconds: number, fps: number): number {
  return Math.max(0, Math.round(seconds * fps));
}

function reelName(name: string): string {
  return name.toUpperCase().replace(/[^A-Z0-9]/gu, '').slice(0, 8) || 'AX';
}

function xml(value: string): string {
  return value.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;');
}

function number(parent: Element, selector: string): number {
  return finiteNumber(Number(parent.querySelector(selector)?.textContent)) ?? 0;
}
