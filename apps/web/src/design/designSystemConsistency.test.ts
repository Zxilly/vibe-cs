import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const SRC_ROOT = fileURLToPath(new URL('..', import.meta.url));
const SCANNED_LAYERS = ['app', 'pages', 'domain'] as const;
const TEST_OR_STORY_FILE = /\.(?:test|spec|stories)\.tsx$/u;

type RawControlTag = 'select' | 'textarea' | 'input' | 'button';

interface RawControlMatch {
  readonly file: string;
  readonly line: number;
  readonly tag: RawControlTag;
  readonly openingTag: string;
}

/**
 * Semantic native `<input>` elements outside `design/` that do not have a
 * direct 1:1 replacement in `design/primitives` (2 color pickers, 1 sr-only
 * radio inside a `Surface` option card, and 5 specialized range inputs).
 *
 * Every text, search, number, or checkbox input must use `Input` or `Checkbox`.
 */
const ALLOWED_RAW_INPUTS: Readonly<Record<string, number>> = {
  'domain/editing/AudioTrackMixer.tsx': 1,
  'domain/editing/CommitInput.tsx': 1,
  'domain/editing/MarkerEditorFields.tsx': 1,
  'domain/editing/mediaWorkspace/SourceMonitor.tsx': 1,
  'domain/editing/programMonitor/ProgramTransportBar.tsx': 1,
  'domain/editing/timeline/TimelineZoomNavigator.tsx': 1,
  'pages/editing/editor/workspace/ProjectWorkspaceDialogs.tsx': 2,
};

/**
 * Semantic non-button geometric hit-targets, data-visualization cells, and
 * Radix `Slot` (`Badge asChild`) children outside `design/`:
 * - 6 NLE canvas hit-targets in `domain/editing/timeline` (playhead scrubber,
 *   track gap, clip drag cell, automation keyframe diamond, marker, event)
 * - 10 semantic hit-targets / Radix-Slot children across analysis, match,
 *   media, and library card surfaces.
 *
 * Every standard UI action button must use `Button`, `NavItem`, or `MenuItem`.
 */
const ALLOWED_RAW_BUTTONS: Readonly<Record<string, number>> = {
  'domain/editing/timeline/TimelineClipCell.tsx': 1,
  'domain/editing/timeline/TimelineMarkerAndEventRows.tsx': 2,
  'domain/editing/timeline/TimelineRulerAndOverlay.tsx': 1,
  'domain/editing/timeline/TimelineTrackAudio.tsx': 1,
  'domain/editing/timeline/TimelineTrackLaneOverlays.tsx': 1,
  'domain/match/EvidenceRow.tsx': 1,
  'domain/match/HighlightRow.tsx': 1,
  'domain/match/MatchContextBar.tsx': 2,
  'domain/match/RoundTimeline.tsx': 1,
  'domain/media/ClipStrip.tsx': 1,
  'domain/media/FilmStrip.tsx': 1,
  'pages/analysis/match/views/duelsTables.tsx': 1,
  'pages/analysis/match/views/EquipmentChart.tsx': 1,
  'pages/shared/library/LibraryCards.tsx': 1,
};

function collectProductionTsxFiles(dir: string, out: string[] = []): string[] {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const fullPath = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === '__tests__' || entry.name === 'node_modules') continue;
      collectProductionTsxFiles(fullPath, out);
      continue;
    }
    if (entry.name.endsWith('.tsx') && !TEST_OR_STORY_FILE.test(entry.name)) {
      out.push(fullPath);
    }
  }
  return out;
}

/**
 * Replace JS/TS comments with spaces (preserving newlines for accurate line
 * numbers) while leaving single-, double-, and template-quoted strings intact.
 */
function stripCommentsPreservingLines(source: string): string {
  let out = '';
  let i = 0;
  const len = source.length;
  let quote: '"' | "'" | '`' | null = null;

  while (i < len) {
    const ch = source[i]!;
    const next = source[i + 1];

    if (quote !== null) {
      out += ch;
      if (ch === '\\' && i + 1 < len) {
        out += next!;
        i += 2;
        continue;
      }
      if (ch === quote || (ch === '\n' && quote !== '`')) quote = null;
      i += 1;
      continue;
    }

    if (ch === '/' && next === '*') {
      out += '  ';
      i += 2;
      while (i < len && !(source[i] === '*' && source[i + 1] === '/')) {
        out += source[i] === '\n' ? '\n' : ' ';
        i += 1;
      }
      if (i < len) {
        out += '  ';
        i += 2;
      }
      continue;
    }

    if (ch === '/' && next === '/') {
      while (i < len && source[i] !== '\n') {
        out += ' ';
        i += 1;
      }
      continue;
    }

    if (ch === '"' || ch === "'" || ch === '`') {
      quote = ch;
    }

    out += ch;
    i += 1;
  }

  return out;
}

/** Extract the JSX opening tag starting at `startIndex`, respecting `{...}` and quotes. */
function readOpeningTag(source: string, startIndex: number): string {
  let braceDepth = 0;
  let quote: '"' | "'" | '`' | null = null;

  for (let i = startIndex; i < source.length; i += 1) {
    const ch = source[i]!;
    if (quote !== null) {
      if (ch === '\\') {
        i += 1;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') {
      quote = ch;
      continue;
    }
    if (ch === '{') {
      braceDepth += 1;
      continue;
    }
    if (ch === '}' && braceDepth > 0) {
      braceDepth -= 1;
      continue;
    }
    if (ch === '>' && braceDepth === 0) {
      return source.slice(startIndex, i + 1);
    }
  }
  return source.slice(startIndex, Math.min(source.length, startIndex + 200));
}

function lineNumberAt(source: string, index: number): number {
  let line = 1;
  for (let i = 0; i < index; i += 1) {
    if (source[i] === '\n') line += 1;
  }
  return line;
}

const RAW_CONTROL_RE = /<(select|textarea|input|button)(?=[\s>/])/g;

function scanRawControls(): readonly RawControlMatch[] {
  const files = SCANNED_LAYERS.flatMap((layer) =>
    collectProductionTsxFiles(path.join(SRC_ROOT, layer)),
  ).toSorted();

  const matches: RawControlMatch[] = [];

  for (const fullPath of files) {
    const relPath = path.relative(SRC_ROOT, fullPath).split(path.sep).join('/');
    const source = stripCommentsPreservingLines(readFileSync(fullPath, 'utf8'));

    for (const match of source.matchAll(RAW_CONTROL_RE)) {
      const tag = match[1] as RawControlTag;
      const index = match.index;
      // Ignore TypeScript generic type arguments such as `Foo<button>`
      const prevChar = index > 0 ? source[index - 1] : '';
      if (prevChar !== undefined && /[A-Za-z0-9_$]/.test(prevChar)) continue;

      matches.push({
        file: relPath,
        line: lineNumberAt(source, index),
        tag,
        openingTag: readOpeningTag(source, index),
      });
    }
  }

  return matches;
}

function countByFile(matches: readonly RawControlMatch[]): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const match of matches) {
    counts[match.file] = (counts[match.file] ?? 0) + 1;
  }
  return counts;
}

const allRawControls = scanRawControls();

describe('design system consistency guardrail (app/, pages/, domain/)', () => {
  it('forbids raw <select> elements outside design/', () => {
    const rawSelects = allRawControls
      .filter((m) => m.tag === 'select')
      .map((m) => `${m.file}:${m.line}`);
    expect(rawSelects).toEqual([]);
  });

  it('forbids raw <textarea> elements outside design/', () => {
    const rawTextareas = allRawControls
      .filter((m) => m.tag === 'textarea')
      .map((m) => `${m.file}:${m.line}`);
    expect(rawTextareas).toEqual([]);
  });

  it('forbids ad-hoc raw <button role="menuitem"> outside design/', () => {
    const rawMenuItems = allRawControls
      .filter(
        (m) =>
          m.tag === 'button' &&
          /\brole\s*=\s*(?:["']menuitem["']|\{\s*["']menuitem["']\s*\})/u.test(m.openingTag),
      )
      .map((m) => `${m.file}:${m.line}`);
    expect(rawMenuItems).toEqual([]);
  });

  it('limits raw <input> elements to the exact allowlist of specialized native inputs', () => {
    const rawInputs = allRawControls.filter((m) => m.tag === 'input');
    expect(countByFile(rawInputs)).toEqual(ALLOWED_RAW_INPUTS);

    const nonSpecializedInputs = rawInputs
      .filter(
        (m) =>
          !/\btype\s*=\s*(?:["'](?:color|radio|range)["']|\{\s*["'](?:color|radio|range)["']\s*\})/u.test(
            m.openingTag,
          ),
      )
      .map((m) => `${m.file}:${m.line}`);
    expect(nonSpecializedInputs).toEqual([]);
  });

  it('limits raw <button> elements to the exact allowlist of geometric/data-viz/Slot targets', () => {
    const rawButtons = allRawControls.filter((m) => m.tag === 'button');
    expect(countByFile(rawButtons)).toEqual(ALLOWED_RAW_BUTTONS);
  });
});
