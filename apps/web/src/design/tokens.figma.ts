/** Exact semantic bindings read back from Figma, including shared aliases. */
export const FIGMA_BINDINGS = [
  {
    "name": "color/bg/base",
    "css": "var(--color-bg)",
    "light": "#ffffff",
    "dark": "#111827"
  },
  {
    "name": "color/bg/surface",
    "css": "var(--color-surface)",
    "light": "#e9edf3",
    "dark": "#182234"
  },
  {
    "name": "color/bg/chrome",
    "css": "var(--color-surface-chrome)",
    "light": "#f2f5f9",
    "dark": "#141e30"
  },
  {
    "name": "color/text/primary",
    "css": "var(--color-text)",
    "light": "#1d1f20",
    "dark": "#e6edf7"
  },
  {
    "name": "color/text/muted",
    "css": "var(--color-neutral-600)",
    "light": "#48566a",
    "dark": "#b3c1d1"
  },
  {
    "name": "color/text/strong",
    "css": "var(--color-neutral-700)",
    "light": "#465265",
    "dark": "#c6d2e2"
  },
  {
    "name": "color/text/subtle",
    "css": "var(--color-neutral-500)",
    "light": "#48566a",
    "dark": "#a5b4c7"
  },
  {
    "name": "color/accent/default",
    "css": "var(--color-accent)",
    "light": "#3268d6",
    "dark": "#8db3f4"
  },
  {
    "name": "color/accent/hover",
    "css": "var(--color-accent-600)",
    "light": "#285abd",
    "dark": "#a3c3fa"
  },
  {
    "name": "color/accent/pressed",
    "css": "var(--color-accent-700)",
    "light": "#214b98",
    "dark": "#b8d0fa"
  },
  {
    "name": "color/bg/selected",
    "css": "var(--color-accent-100)",
    "light": "#eef4ff",
    "dark": "#243953"
  },
  {
    "name": "color/border/default",
    "css": "var(--color-divider)",
    "light": "#bdc7d5",
    "dark": "#2f4058"
  },
  {
    "name": "color/border/strong",
    "css": "var(--color-neutral-300)",
    "light": "#d8dee8",
    "dark": "#3b4d66"
  },
  {
    "name": "color/bg/neutral",
    "css": "var(--color-neutral-200)",
    "light": "#edf0f4",
    "dark": "#243449"
  },
  {
    "name": "color/status/ok",
    "css": "var(--color-ok)",
    "light": "#4d7a5a",
    "dark": "#82be92"
  },
  {
    "name": "color/status/warn",
    "css": "var(--color-warn)",
    "light": "#a8792f",
    "dark": "#e3b878"
  },
  {
    "name": "color/status/fail",
    "css": "var(--color-fail)",
    "light": "#a3453c",
    "dark": "#ec9990"
  },
  {
    "name": "color/bg/ok",
    "css": "var(--color-ok-surface)",
    "light": "#eef4ee",
    "dark": "#20382d"
  },
  {
    "name": "color/bg/warn",
    "css": "var(--color-warn-surface)",
    "light": "#f7efdd",
    "dark": "#352c1e"
  },
  {
    "name": "color/bg/fail",
    "css": "var(--color-fail-surface)",
    "light": "#f7ecea",
    "dark": "#3a2528"
  },
  {
    "name": "spacing/base",
    "css": "var(--spacing)",
    "light": 4,
    "dark": 4
  },
  {
    "name": "spacing/2",
    "css": "calc(var(--spacing) * 2)",
    "light": 8,
    "dark": 8
  },
  {
    "name": "spacing/3",
    "css": "calc(var(--spacing) * 3)",
    "light": 12,
    "dark": 12
  },
  {
    "name": "spacing/4",
    "css": "calc(var(--spacing) * 4)",
    "light": 16,
    "dark": 16
  },
  {
    "name": "spacing/6",
    "css": "calc(var(--spacing) * 6)",
    "light": 24,
    "dark": 24
  },
  {
    "name": "spacing/8",
    "css": "calc(var(--spacing) * 8)",
    "light": 32,
    "dark": 32
  },
  {
    "name": "control/sm",
    "css": "var(--h-ctl-sm)",
    "light": 32,
    "dark": 32
  },
  {
    "name": "control/md",
    "css": "var(--h-ctl-md)",
    "light": 36,
    "dark": 36
  },
  {
    "name": "control/lg",
    "css": "var(--h-ctl-lg)",
    "light": 40,
    "dark": 40
  },
  {
    "name": "control/hero",
    "css": "var(--h-ctl-hero)",
    "light": 44,
    "dark": 44
  },
  {
    "name": "radius/sm",
    "css": "var(--radius-sm)",
    "light": 4,
    "dark": 4
  },
  {
    "name": "radius/md",
    "css": "var(--radius-md)",
    "light": 6,
    "dark": 6
  },
  {
    "name": "radius/lg",
    "css": "var(--radius-lg)",
    "light": 8,
    "dark": 8
  },
  {
    "name": "row/default",
    "css": "var(--h-row)",
    "light": 44,
    "dark": 44
  },
  {
    "name": "row/evidence",
    "css": "var(--h-row-evidence)",
    "light": 56,
    "dark": 56
  },
  {
    "name": "color/state/action-hover",
    "css": "var(--color-action-hover)",
    "light": "#1d1f2012",
    "dark": "#e6edf712"
  },
  {
    "name": "color/state/action-pressed",
    "css": "var(--color-action-pressed)",
    "light": "#1d1f2024",
    "dark": "#e6edf724"
  },
  {
    "name": "color/state/danger-hover",
    "css": "var(--color-danger-hover)",
    "light": "#893f37",
    "dark": "#f0ada5"
  },
  {
    "name": "color/state/danger-pressed",
    "css": "var(--color-danger-pressed)",
    "light": "#763a34",
    "dark": "#f4c0b8"
  },
  {
    "name": "color/state/on-accent",
    "css": "var(--color-on-accent)",
    "light": "#ffffff",
    "dark": "#111827"
  },
  {
    "name": "spacing/control",
    "css": "calc(var(--spacing) * 3)",
    "light": 12,
    "dark": 12
  },
  {
    "name": "spacing/control-hero",
    "css": "calc(var(--spacing) * 6)",
    "light": 24,
    "dark": 24
  },
  {
    "name": "color/border/transparent",
    "css": "var(--color-transparent)",
    "light": "#00000000",
    "dark": "#00000000"
  },
  {
    "name": "color/bg/list-hover",
    "css": "var(--color-neutral-100)",
    "light": "#f8fafc",
    "dark": "#1c293d"
  },
  {
    "name": "color/accent/selection-marker",
    "css": "var(--color-accent-500)",
    "light": "#4f84f7",
    "dark": "#8db3f4"
  },
  {
    "name": "color/text/fail",
    "css": "var(--color-fail-text)",
    "light": "#723933",
    "dark": "#ec9990"
  },
  {
    "name": "spacing/1-5",
    "css": "calc(var(--spacing) * 1.5)",
    "light": 6,
    "dark": 6
  },
  {
    "name": "color/text/warn",
    "css": "var(--color-warn-text)",
    "light": "#74582f",
    "dark": "#e3b878"
  },
  {
    "name": "color/border/warn",
    "css": "var(--color-warn-border)",
    "light": "#d8bb86",
    "dark": "#6c5537"
  },
  {
    "name": "color/icon/subtle",
    "css": "var(--color-neutral-400)",
    "light": "#7c899b",
    "dark": "#8191a6"
  },
  {
    "name": "spacing/2-5",
    "css": "calc(var(--spacing) * 2.5)",
    "light": 10,
    "dark": 10
  },
  {
    "name": "color/border/recorded-clip",
    "css": "var(--color-accent-300)",
    "light": "#b9d1ff",
    "dark": "#3c608a"
  },
  {
    "name": "color/text/timeline-label",
    "css": "var(--color-neutral-800)",
    "light": "#303b4d",
    "dark": "#d8e2ef"
  },
  {
    "name": "color/bg/media-badge",
    "css": "var(--color-media-badge)",
    "light": "#1b2637",
    "dark": "#111827"
  },
  {
    "name": "color/border/media-badge",
    "css": "var(--color-media-badge-border)",
    "light": "#465265",
    "dark": "#3b4d66"
  },
  {
    "name": "panel/header",
    "css": "var(--h-panel-head)",
    "light": 36,
    "dark": 36
  },
  {
    "name": "window/header",
    "css": "var(--h-titlebar)",
    "light": 48,
    "dark": 48
  },
  {
    "name": "page/toolbar",
    "css": "var(--h-topbar)",
    "light": 56,
    "dark": 56
  },
  {
    "name": "panel/command",
    "css": "var(--h-bar)",
    "light": 44,
    "dark": 44
  },
  {
    "name": "table/header",
    "css": "var(--h-thead)",
    "light": 36,
    "dark": 36
  },
  {
    "name": "row/compact",
    "css": "var(--h-row-compact)",
    "light": 36,
    "dark": 36
  },
  {
    "name": "panel/inset",
    "css": "var(--panel-inset)",
    "light": 12,
    "dark": 12
  },
  {
    "name": "panel/gap",
    "css": "var(--panel-gap)",
    "light": 8,
    "dark": 8
  },
  {
    "name": "scrollbar/width",
    "css": "var(--scrollbar-size)",
    "light": 10,
    "dark": 10
  },
  {
    "name": "color/bg/media",
    "css": "var(--color-media)",
    "light": "#111827",
    "dark": "#111827"
  },
  {
    "name": "color/text/on-media",
    "css": "var(--color-on-media)",
    "light": "#f8fafc",
    "dark": "#f8fafc"
  },
  {
    "name": "color/text/on-media-muted",
    "css": "var(--color-on-media-muted)",
    "light": "#a5b4c7",
    "dark": "#a5b4c7"
  },
  {
    "name": "color/border/media",
    "css": "var(--color-media-divider)",
    "light": "#3b4d66",
    "dark": "#3b4d66"
  },
  {
    "name": "color/text/ok",
    "css": "var(--color-ok-text)",
    "light": "#3c5a44",
    "dark": "#82be92"
  },
  {
    "name": "color/border/ok",
    "css": "var(--color-ok-border)",
    "light": "#a8c3a9",
    "dark": "#42684f"
  },
  {
    "name": "color/border/fail",
    "css": "var(--color-fail-border)",
    "light": "#c9a8a3",
    "dark": "#744b50"
  },
  {
    "name": "color/team/a",
    "css": "var(--color-accent)",
    "light": "#3268d6",
    "dark": "#8db3f4"
  },
  {
    "name": "color/team/b",
    "css": "var(--color-team-b)",
    "light": "#876629",
    "dark": "#e3bd78"
  }
] as const;
