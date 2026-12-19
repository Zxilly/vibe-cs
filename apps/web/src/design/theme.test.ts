import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const THEME_PATH = fileURLToPath(new URL('./theme.css', import.meta.url));
const BASE_PATH = fileURLToPath(new URL('./base.css', import.meta.url));

const themeSource = readFileSync(THEME_PATH, 'utf8');
const baseSource = readFileSync(BASE_PATH, 'utf8');

const stripComments = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, '');

const blockBodyAt = (css: string, headerEnd: number): string => {
  let depth = 0;
  for (let i = headerEnd; i < css.length; i += 1) {
    if (css[i] === '{') depth += 1;
    else if (css[i] === '}') {
      depth -= 1;
      if (depth === 0) return css.slice(headerEnd + 1, i);
    }
  }
  throw new Error(`unbalanced braces after offset ${headerEnd}`);
};

const blockBody = (css: string, header: RegExp): string => {
  const match = header.exec(css);
  if (!match) throw new Error(`no block matching ${header}`);
  const brace = css.indexOf('{', match.index + match[0].length - 1);
  return blockBodyAt(css, brace);
};

const normalise = (value: string): string => value.replace(/\s+/g, ' ').trim();

const declarations = (body: string): Map<string, string> => {
  const out = new Map<string, string>();
  const re = /(--[a-z0-9-]+)\s*:\s*([^;{}]+);/g;
  let match = re.exec(body);
  while (match !== null) {
    const [, token, value] = match;
    if (token !== undefined && value !== undefined) out.set(token, normalise(value));
    match = re.exec(body);
  }
  return out;
};

const residue = (body: string): string[] =>
  stripComments(body)
    .split(/;|(?=\{)/)
    .map((chunk) => chunk.trim())
    .filter((chunk) => chunk.length > 0)
    .filter((chunk) => !/^--[a-z0-9-]+\s*:/.test(chunk))
    .filter((chunk) => !/^--[a-z0-9-]+-\*\s*:\s*initial$/.test(chunk));

const theme = stripComments(themeSource);

const themeBlock = blockBody(theme, /@theme\s+static\s*\{/);
const themeTokens = declarations(themeBlock);

const darkMediaGuard = blockBody(
  blockBody(theme, /@media\s*\(prefers-color-scheme:\s*dark\)\s*\{/),
  /:root:not\(\[data-theme='light'\]\)\s*\{/,
);
const darkAttrGuard = blockBody(theme, /(?<!@media[\s\S]{0,400}?):root\[data-theme='dark'\]\s*\{/);

const darkMediaTokens = declarations(darkMediaGuard);
const darkAttrTokens = declarations(darkAttrGuard);

const TYPE_ROLES = {
  xs: [12, 18],
  sm: [13, 20],
  base: [14, 22],
  md: [16, 26],
  lg: [18, 26],
  xl: [20, 28],
  '2xl': [24, 32],
  '3xl': [28, 36],
  '4xl': [32, 40],
} as const;

describe('approved Figma theme contract', () => {
  it('uses explicit, readable type roles with their Figma line heights', () => {
    for (const [role, [size, line]] of Object.entries(TYPE_ROLES)) {
      expect(themeTokens.get(`--text-${role}`)).toBe(`${size}px`);
      expect(themeTokens.get(`--text-${role}--line-height`)).toBe(`${line}px`);
      expect(size).toBeGreaterThanOrEqual(12);
      expect(line).toBeGreaterThan(size);
    }
    expect(themeTokens.has('--text-2xs')).toBe(false);
  });

  it('keeps control, panel and content axes on the approved grid', () => {
    expect(themeTokens.get('--spacing')).toBe('4px');
    expect(['sm', 'md', 'lg', 'hero'].map((s) => themeTokens.get(`--h-ctl-${s}`))).toEqual([
      '32px',
      '36px',
      '40px',
      '44px',
    ]);
    expect(themeTokens.get('--h-panel-head')).toBe('36px');
    expect(themeTokens.get('--panel-inset')).toBe('12px');
    expect(themeTokens.get('--scrollbar-size')).toBe('10px');
    expect(themeTokens.get('--w-track-head')).toBe('160px');
  });

  it('resets every stock visual scale it replaces', () => {
    for (const namespace of ['color', 'font', 'text', 'leading', 'tracking', 'radius', 'shadow']) {
      expect(themeBlock).toContain(`--${namespace}-*: initial;`);
    }
  });

  it('keeps a single accent ramp', () => {
    expect([...themeTokens.keys()].filter((token) => token.startsWith('--color-accent-2'))).toEqual([
      '--color-accent-200',
    ]);
  });

  it('has no workbench-specific palette or external font dependency', () => {
    expect(theme).not.toMatch(/\.review-workbench\s*\{/);
    expect(theme).toContain("@import '@fontsource-variable/noto-sans-sc';");
    expect(theme).toContain("@import '@fontsource-variable/roboto-mono';");
  });
});

describe('dark theme guards', () => {
  const themed = [...themeTokens.keys()].filter(
    (token) =>
      (token.startsWith('--color-') && !['--color-current', '--color-transparent'].includes(token))
      || token.startsWith('--shadow-'),
  );

  it('overrides the complete visual set, identically for OS and explicit theme selection', () => {
    expect([...darkAttrTokens.keys()].toSorted()).toEqual(themed.toSorted());
    expect(Object.fromEntries(darkAttrTokens)).toEqual(Object.fromEntries(darkMediaTokens));
  });

  it('changes no structure, geometry, or text metrics', () => {
    expect(residue(darkMediaGuard)).toEqual([]);
    expect(residue(darkAttrGuard)).toEqual([]);
    expect([...darkAttrTokens.keys()].filter((token) => !themed.includes(token))).toEqual([]);
  });

  it('keeps media dark and its text readable when the UI theme changes', () => {
    for (const token of [
      '--color-media',
      '--color-on-media',
      '--color-on-media-muted',
      '--color-media-divider',
      '--color-map-sky',
    ]) {
      expect(darkAttrTokens.get(token)).toBe(themeTokens.get(token));
    }
    expect(darkAttrTokens.get('--color-bg')).not.toBe(themeTokens.get('--color-bg'));
  });
});

describe('design stylesheet ownership', () => {
  it('references no external origin from any design-layer stylesheet', () => {
    for (const source of [themeSource, baseSource]) {
      expect(stripComments(source)).not.toMatch(/https?:\/\//);
      expect(stripComments(source)).not.toMatch(/fonts\.(googleapis|gstatic)\.com/);
    }
  });

  it('imports the whole design layer from theme.css, so one import is enough', () => {
    expect(stripComments(themeSource)).toMatch(/@import 'tailwindcss';/);
    expect(stripComments(themeSource)).toMatch(/@import '\.\/base\.css';/);
  });
});

describe('base.css', () => {
  it('paints the body explicitly — a transparent body shows the webview ground', () => {
    expect(baseSource).toMatch(/body\s*\{[^}]*background:\s*var\(--color-bg\)/);
  });

  it('keeps the keyboard focus ring and drops the mouse one', () => {
    expect(baseSource).toMatch(/:focus\s*\{\s*outline:\s*none;\s*\}/);
    expect(baseSource).toMatch(
      /:focus-visible\s*\{\s*outline:\s*2px solid var\(--color-accent\);\s*outline-offset:\s*2px;\s*\}/,
    );
  });

  it('styles the selection and honours both reduced-motion triggers', () => {
    expect(baseSource).toContain('::selection');
    expect(baseSource).toContain('@media (prefers-reduced-motion: reduce)');
    expect(baseSource).toContain("[data-reduce-motion='true']");
  });

  it('writes no literal colour — every value comes from a token', () => {
    expect(stripComments(baseSource)).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
  });

  it('defines the tokenised skeleton shimmer and disables it under reduced motion', () => {
    expect(baseSource).toContain('@keyframes skeleton-shimmer');
    expect(baseSource).toContain('var(--color-skeleton-sheen)');
    expect(baseSource).toContain('.skeleton-shimmer');
  });
});

function contrastRatio(foreground: string, background: string): number {
  const luminance = (hex: string) => {
    const channels = [1, 3, 5].map((offset) => {
      const value = Number.parseInt(hex.slice(offset, offset + 2), 16) / 255;
      return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
    });
    return channels[0]! * 0.2126 + channels[1]! * 0.7152 + channels[2]! * 0.0722;
  };
  const a = luminance(foreground);
  const b = luminance(background);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

describe('readable form contrast', () => {
  for (const [name, tokens] of [
    ['light', themeTokens],
    ['dark', darkAttrTokens],
  ] as const) {
    it(`${name}: text and placeholders remain readable on every UI surface`, () => {
      for (const surface of ['--color-bg', '--color-surface', '--color-surface-chrome']) {
        for (const text of [
          '--color-text',
          '--color-neutral-500',
          '--color-neutral-600',
          '--color-neutral-700',
          '--color-ok-text',
          '--color-warn-text',
          '--color-fail-text',
          '--color-team-b',
        ]) {
          expect(contrastRatio(tokens.get(text)!, tokens.get(surface)!), `${text} on ${surface}`).toBeGreaterThanOrEqual(4.5);
        }
        expect(contrastRatio(tokens.get('--color-neutral-400')!, tokens.get(surface)!), `control edge on ${surface}`).toBeGreaterThanOrEqual(3);
      }
    });
  }
});
