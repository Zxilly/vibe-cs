/*
 * Design system, layer 1 of 3 — Popover.
 *
 * shadcn's Popover — Radix `PopoverPrimitive` — for the one shape the other
 * overlays do not cover: a control in a bar or a toolbar that reveals a small
 * panel of facts or settings (「比赛信息 ▾」, 「图层」).
 *
 * ── The bug this exists to close ──────────────────────────────────────────
 *
 * Those panels used to be rendered in the normal flow under (or beside) their
 * bar. Opening one pushed everything after it: the match workspace's sub-nav
 * tabs, its toolbar and the whole view dropped by the panel's height, and the
 * replay's map lost a rail's width and re-scaled. A disclosure in chrome must
 * change nothing but itself, so this panel is portaled to the body and
 * positioned against its trigger, over the content rather than inside it.
 *
 * ── Which overlay ─────────────────────────────────────────────────────────
 *
 *   · actions to pick from        `OverflowMenu` (a menu, roving focus)
 *   · a short 「为什么不能点」      `Tooltip`
 *   · detail or editing that needs the page to wait or room to work
 *                                 `Drawer` / `Dialog`
 *   · a small panel hung from its control that the page keeps working under
 *                                 this
 *
 * Non-modal on purpose: the page behind stays live (a layer switched on is
 * painted on the map while the panel is still open), nothing is hidden from
 * assistive technology and pointer events are not blocked. Esc, the trigger,
 * a press outside and focus moved outside (a click, or a script) all close
 * it. Esc and the trigger give focus back to the trigger; a press outside
 * leaves focus where the user put it. Tab does not leave the panel: Radix's
 * focus scope loops it between the panel's controls (and a panel with none
 * keeps focus on itself), so from the keyboard Esc is the way out — the panel
 * is portaled to the end of the body, where a Tab out would land nowhere
 * useful anyway. The trigger keeps `aria-expanded` / `aria-controls` from
 * Radix.
 *
 * ── Size ──────────────────────────────────────────────────────────────────
 *
 * The width is a token, not shrink-to-fit: a shrink-to-fit box lets a long
 * line (a period breakdown, a long player name) widen the panel instead of
 * wrapping inside it. Height and width are both capped at the space Radix
 * measures beside the trigger, and the panel scrolls inside past that, the
 * same rule as `OverflowMenu`'s list. The collision padding keeps the panel
 * off the self-drawn title bar, the same as `Tooltip`.
 */

import { Popover as PopoverPrimitive } from 'radix-ui';
import { useState, type ReactElement, type ReactNode } from 'react';

import { cn } from '../cn';
import { anchoredCollisionPadding, titleBarHeightPx } from './titleBar';

export type PopoverWidth = 'subnav' | 'panel' | 'inspector';

const WIDTH_CLASS: Record<PopoverWidth, string> = {
  subnav: 'w-[var(--w-subnav)]',
  panel: 'w-[var(--w-panel)]',
  inspector: 'w-[var(--w-inspector)]',
};

const CONTENT_CLASS =
  'z-[52] max-h-[var(--radix-popover-content-available-height)] max-w-[var(--radix-popover-content-available-width)] ' +
  'overflow-y-auto overscroll-contain rounded-md border border-divider bg-bg p-3 text-sm text-text ' +
  'shadow-[var(--shadow-md)] outline-none';

export interface PopoverProps {
  /**
   * The control that opens the panel — one focusable element. Radix borrows
   * it (`asChild`) and gives it `aria-expanded`, `aria-controls` and a
   * `data-state` of `open` / `closed` to style an open caret from.
   */
  readonly trigger: ReactElement;
  /** Accessible name of the panel, which is a non-modal `dialog`. */
  readonly label: string;
  readonly children: ReactNode;
  /** Which side of the trigger the panel opens on. */
  readonly side?: 'top' | 'right' | 'bottom' | 'left' | undefined;
  /** Which edge of the trigger the panel hangs from. */
  readonly align?: 'start' | 'center' | 'end' | undefined;
  readonly width?: PopoverWidth | undefined;
  /** Layout of the panel's own content. */
  readonly className?: string | undefined;
  /** `data-*` hooks land on the panel element itself. */
  readonly [dataAttribute: `data-${string}`]: string | undefined;
}

export function Popover({
  trigger,
  label,
  children,
  side = 'bottom',
  align = 'start',
  width = 'panel',
  className,
  ...data
}: PopoverProps) {
  const [titleBar] = useState(titleBarHeightPx);

  return (
    <PopoverPrimitive.Root>
      <PopoverPrimitive.Trigger asChild>{trigger}</PopoverPrimitive.Trigger>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content
          {...data}
          side={side}
          align={align}
          sideOffset={4}
          collisionPadding={anchoredCollisionPadding(titleBar)}
          aria-label={label}
          className={cn(CONTENT_CLASS, WIDTH_CLASS[width], className)}
        >
          {children}
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}
