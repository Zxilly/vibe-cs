/*
 * Design system, layer 1 of 3 — layout.
 *
 * The 「更多 ▾」 disclosure, drawn once and shared by `Toolbar` (secondary
 * actions past the fold), `SubNav` (view tabs past the fold) and the library's
 * 「地图：Mirage ▾」 filters. The design reference draws it in the 1100 × 700
 * artboard as a plain 38px-tall label in `--color-neutral-600` at the end of
 * the tab row.
 *
 * What it may never contain is the page's main action — see `Toolbar`, where
 * the `primary` slot is rendered outside this component by construction.
 *
 * ── shadcn's DropdownMenu, and the two bugs it retires ────────────────────
 *
 * The keyboard contract (↓/↑ wrapping and skipping disabled items, Home/End,
 * Esc back to the trigger, Tab closing on the way out) was hand-written, and
 * spec §6.2 tests it — so that part was already honest. Two things it could
 * not answer for:
 *
 *   · **The menu was clipped.** It was `position: absolute` inside the
 *     trigger's own box, and its two heaviest callers put it inside a bar that
 *     scrolls its overflow (`Toolbar`, `SubNav`). A menu longer than the bar
 *     was cut off at the bar's edge with no scroll of its own. Radix portals
 *     it to the body and positions it against the viewport, so it also flips
 *     and shifts near an edge instead of running off screen. A list taller
 *     than the space on either side of the trigger (the Timeline's 28-item
 *     「剪辑」 menu in a 900px window) is capped at Radix's measured
 *     `--radix-dropdown-menu-content-available-height` and scrolls inside,
 *     so no item is ever positioned outside the viewport.
 *   · **No typeahead.** Ten folded views and no way to jump to 「阵容」 by
 *     typing it — the one menu affordance users reach for without being told.
 *
 * `align` maps onto Radix's own; the menu hangs from the trigger's start or
 * end edge as the artboard draws it.
 */

import { DropdownMenu as DropdownMenuPrimitive } from 'radix-ui';
import { Trans } from '@lingui/react/macro';
import { ChevronDown } from 'lucide-react';
import { Fragment, useState, type ReactNode } from 'react';

import { anchoredCollisionPadding, titleBarHeightPx } from '../feedback/titleBar';
import { cn } from '../cn';

export type OverflowMenuItemTone = 'default' | 'destructive';

export interface OverflowMenuItem {
  id: string;
  /** What the item reads as inside the menu. */
  label: ReactNode;
  onSelect?: (() => void) | undefined;
  disabled?: boolean | undefined;
  /** Why the item cannot run right now; rendered inline beside the label when disabled. */
  disabledReason?: string | undefined;
  /** Destructive actions (delete, clear) render in the fail palette. */
  tone?: OverflowMenuItemTone | undefined;
  /** Draws a divider rule above this item to separate groups (e.g. before destructive actions). */
  separatorBefore?: boolean | undefined;
  /** Marks the item as the current view — `SubNav` uses it. */
  current?: boolean | undefined;
}

export interface OverflowMenuProps {
  items: readonly OverflowMenuItem[];
  /** Accessible name of both the trigger and the menu it opens. */
  label: string;
  /** Trigger copy. Defaults to 「更多」. */
  triggerLabel?: ReactNode;
  /** Square trigger with an explicit icon label and no duplicate caret. */
  iconOnly?: boolean | undefined;
  /** Which edge of the trigger the menu hangs from. */
  align?: 'start' | 'end' | undefined;
  /** Which side of the trigger the menu opens on; a vertical rail opens to the right. */
  side?: 'bottom' | 'right' | undefined;
  className?: string | undefined;
  triggerClassName?: string | undefined;
}

const TRIGGER_CLASS =
  'flex h-[var(--h-row-compact)] items-center gap-2 px-3 text-sm text-neutral-600 transition-colors hover:bg-action-hover hover:text-text';

const LIST_CLASS =
  'z-[52] flex max-h-[var(--radix-dropdown-menu-content-available-height)] min-w-[var(--w-subnav)] flex-col ' +
  'overflow-y-auto rounded-md border border-divider bg-bg py-1 shadow-[var(--shadow-md)]';

/**
 * `data-highlighted` is Radix's own attribute for the item the keyboard or the
 * pointer is on. It replaces a `:hover` rule, which could not paint the item
 * the arrow keys had moved to.
 *
 * `flex-none` keeps every row at `--h-row-compact` once the list hits its
 * max-height: without it the flex column squeezes 28 rows into the cap instead
 * of scrolling them.
 */
const ITEM_CLASS =
  'flex h-[var(--h-row-compact)] w-full flex-none cursor-pointer items-center gap-3 whitespace-nowrap px-4 ' +
  'text-left text-sm text-text outline-none transition-colors data-[highlighted]:bg-accent-100 ' +
  'data-[disabled]:cursor-not-allowed data-[disabled]:opacity-45';

const DESTRUCTIVE_ITEM_CLASS = 'text-fail-text data-[highlighted]:bg-fail-surface';

export function OverflowMenu({
  items,
  label,
  triggerLabel,
  iconOnly = false,
  align = 'end',
  side = 'bottom',
  className,
  triggerClassName,
}: OverflowMenuProps) {
  const [titleBar] = useState(titleBarHeightPx);

  if (items.length === 0) return null;

  return (
    <DropdownMenuPrimitive.Root modal={false}>
      <DropdownMenuPrimitive.Trigger
        aria-label={label}
        data-overflow-trigger
        data-overflow-menu
        className={cn(TRIGGER_CLASS, 'flex-none', iconOnly && 'size-[var(--h-ctl-sm)] justify-center gap-0 p-0', className, triggerClassName)}
      >
        {triggerLabel ?? <Trans>更多</Trans>}
        {iconOnly ? null : <ChevronDown className="size-3 flex-none" aria-hidden="true" />}
      </DropdownMenuPrimitive.Trigger>
      <DropdownMenuPrimitive.Portal>
        <DropdownMenuPrimitive.Content
          align={align}
          side={side}
          sideOffset={4}
          collisionPadding={anchoredCollisionPadding(titleBar)}
          /* The hand-rolled menu wrapped at both ends and spec §6.2 tests it.
             Radix does not loop by default. */
          loop
          aria-label={label}
          data-overflow-list
          className={LIST_CLASS}
        >
          {items.map((item, index) => {
            const destructive = item.tone === 'destructive';
            const disabled = item.disabled === true;
            const reason =
              disabled && item.disabledReason !== undefined && item.disabledReason !== ''
                ? item.disabledReason
                : null;
            return (
              <Fragment key={item.id}>
                {item.separatorBefore === true && index > 0 ? (
                  <DropdownMenuPrimitive.Separator className="my-1 h-px flex-none bg-divider" />
                ) : null}
                <DropdownMenuPrimitive.Item
                  disabled={disabled}
                  data-tone={destructive ? 'destructive' : undefined}
                  aria-current={item.current === true ? 'page' : undefined}
                  title={reason ?? undefined}
                  className={cn(
                    ITEM_CLASS,
                    destructive && DESTRUCTIVE_ITEM_CLASS,
                    item.current === true && !destructive && 'bg-accent-100 text-accent-800',
                  )}
                  onSelect={() => item.onSelect?.()}
                >
                  <span className="min-w-0 truncate">{item.label}</span>
                  {reason === null ? null : (
                    <span
                      data-overflow-disabled-reason=""
                      className="ml-auto max-w-[16rem] truncate text-xs text-neutral-600"
                    >
                      {reason}
                    </span>
                  )}
                </DropdownMenuPrimitive.Item>
              </Fragment>
            );
          })}
        </DropdownMenuPrimitive.Content>
      </DropdownMenuPrimitive.Portal>
    </DropdownMenuPrimitive.Root>
  );
}
