/**
 * Design system, layer 1 of 3 — MenuItem & menu surface primitives.
 *
 * Shared `cva` variants and Radix `Slot` primitive so `OverflowMenu`,
 * Radix `DropdownMenu.Item` / `DropdownMenu.RadioItem`, `CommandPalette`
 * rows, and portaled right-click context menus share identical surface,
 * row geometry, highlight, disabled, and destructive styling.
 */

import { Slot as SlotPrimitive } from 'radix-ui';
import { cva, type VariantProps } from 'class-variance-authority';
import type { ButtonHTMLAttributes, ReactNode, Ref } from 'react';

import { cn } from '../cn';

export type MenuItemTone = 'default' | 'destructive';
export type MenuItemSize = 'default' | 'compact';
export type MenuSurfaceWidth = 'auto' | 'subnav';

/** Shared popover / dropdown / context-menu container surface. */
export const menuSurfaceVariants = cva(
  'flex flex-col rounded-md border border-divider bg-bg py-1 shadow-[var(--shadow-md)]',
  {
    variants: {
      width: {
        auto: '',
        subnav: 'min-w-[var(--w-subnav)]',
      },
    },
    defaultVariants: {
      width: 'auto',
    },
  },
);

/** Hairline divider between menu sections (e.g. before destructive actions). */
export const menuSeparatorClass = 'my-1 h-px flex-none bg-divider';

/**
 * Shared row styling for Radix menu items (`data-highlighted` / `data-disabled`)
 * and standard button-backed context menu rows (`:hover` / `:disabled`).
 */
export const menuItemVariants = cva(
  'flex w-full flex-none cursor-pointer items-center whitespace-nowrap text-left outline-none transition-colors ' +
    'disabled:cursor-not-allowed disabled:opacity-45 ' +
    'data-[disabled]:cursor-not-allowed data-[disabled]:opacity-45',
  {
    variants: {
      tone: {
        default: 'text-text hover:bg-accent-100 data-[highlighted]:bg-accent-100',
        destructive: 'text-fail-text hover:bg-fail-surface data-[highlighted]:bg-fail-surface',
      },
      size: {
        default: 'h-[var(--h-row-compact)] gap-3 px-4 text-sm',
        compact: 'h-7 gap-2 px-2.5 text-xs',
      },
      active: {
        true: '',
        false: '',
      },
    },
    compoundVariants: [
      { tone: 'default', active: true, class: 'bg-accent-100 text-accent-800' },
      { tone: 'destructive', active: true, class: 'bg-fail-surface' },
    ],
    defaultVariants: {
      tone: 'default',
      size: 'default',
      active: false,
    },
  },
);

export interface MenuItemProps
  extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'className' | 'type'>,
    Omit<VariantProps<typeof menuItemVariants>, 'tone' | 'size' | 'active'> {
  tone?: MenuItemTone;
  size?: MenuItemSize;
  active?: boolean;
  /** Render the child element instead of a `<button>`, keeping these classes. */
  asChild?: boolean;
  type?: 'button' | 'submit' | 'reset';
  className?: string;
  children?: ReactNode;
  ref?: Ref<HTMLButtonElement>;
}

export function MenuItem({
  tone = 'default',
  size = 'default',
  active = false,
  asChild = false,
  type = 'button',
  className,
  children,
  ref,
  ...rest
}: MenuItemProps) {
  const Root = asChild ? SlotPrimitive.Root : 'button';

  return (
    <Root
      {...rest}
      ref={ref}
      {...(asChild ? {} : { type })}
      data-tone={tone === 'destructive' ? 'destructive' : undefined}
      className={cn(menuItemVariants({ tone, size, active }), className)}
    >
      {asChild ? <SlotPrimitive.Slottable>{children}</SlotPrimitive.Slottable> : children}
    </Root>
  );
}
