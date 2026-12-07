/**
 * Approved visual contract for both Vibe CS work modes (2026-09-06).
 * Figma variables/styles are the design authority; theme.css is their CSS projection.
 * Numeric timeline geometry is intentionally outside this visual contract.
 */
export const DESIGN_SYSTEM = {
  fileKey: 'N05FPVtPTwWV3ONlE48Fwv',
  foundationsNode: '493:3223',
  editingNode: '532:3157',
  analysisNode: '533:5737',
  approvedOn: '2026-09-06',
  bodyFont: 'Noto Sans SC',
  monoFont: 'Roboto Mono',
} as const;

export { FIGMA_BINDINGS } from './tokens.figma';
export { COLOR_TOKENS, LIGHT_TOKENS } from './tokens.colors';

/** Structural widths consumed by the design-layer boundary checker. */
export const PANEL_WIDTH_PX = {
  '--w-agent-drawer': 360,
  '--w-nav': 216,
  '--w-nav-collapsed': 56,
  '--w-agent-rail': 46,
  '--w-subnav': 190,
  '--w-panel': 340,
  '--w-inspector': 380,
  '--w-inspector-wide': 440,
  '--w-split': 520,
  '--w-track-head': 190,
  '--w-overlay': 600,
  '--w-output-preview': 144,
};

export const TYPE_ROLES = {
  "xs": [12, 18],
  "sm": [13, 20],
  "base": [14, 22],
  "md": [16, 26],
  "lg": [18, 26],
  "xl": [20, 28],
  "2xl": [24, 32],
  "3xl": [28, 36],
  "4xl": [32, 40],
} as const;
