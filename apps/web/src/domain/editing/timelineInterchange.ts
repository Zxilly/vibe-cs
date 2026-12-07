import type { EditingDocument, MediaAsset, Project } from '../../shared/desktop/dto';
import { exportOtio, importOtio } from './timeline/interchangeOtio';
import {
  interchangeOperations,
  type TimelineInterchangeExport,
  type TimelineInterchangeFormat,
  type TimelineInterchangeImport,
} from './timeline/interchangeTypes';
import { exportCmxEdl, exportFcpXml, importCmxEdl, importFcpXml } from './timeline/interchangeXmlEdl';

export type {
  TimelineInterchangeExport,
  TimelineInterchangeFormat,
  TimelineInterchangeImport,
} from './timeline/interchangeTypes';

export function exportTimelineInterchange(
  project: Project,
  assets: readonly MediaAsset[],
  format: TimelineInterchangeFormat,
): TimelineInterchangeExport {
  if (format === 'otio') return exportOtio(project, assets);
  if (format === 'xml') return exportFcpXml(project, assets);
  return exportCmxEdl(project, assets);
}

export function importTimelineInterchange(
  text: string,
  format: TimelineInterchangeFormat,
  document: EditingDocument,
  assets: readonly MediaAsset[],
  createId: () => string,
): TimelineInterchangeImport {
  const parsed = format === 'otio'
    ? importOtio(text)
    : format === 'xml'
      ? importFcpXml(text, document.fps)
      : importCmxEdl(text, document.fps);
  return {
    operations: interchangeOperations(parsed.tracks, document, assets, createId),
    warnings: parsed.warnings,
    trackCount: parsed.tracks.length,
    clipCount: parsed.tracks.reduce((count, track) => count + track.clips.length, 0),
  };
}

export function interchangeFormatFromPath(path: string): TimelineInterchangeFormat | null {
  const extension = path.trim().toLowerCase().split('.').at(-1);
  if (extension === 'otio') return 'otio';
  if (extension === 'xml') return 'xml';
  if (extension === 'edl') return 'edl';
  return null;
}
