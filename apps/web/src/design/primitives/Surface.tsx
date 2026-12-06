/**
 * Design system, layer 1 of 3 — Surface.
 *
 * Shared card and panel container primitive built on `cva` + Radix `Slot`
 * (`asChild`), drawing strictly from the approved Figma surface, divider,
 * hover, and selection (`--color-accent-100` + `--color-accent`) tokens.
 */

import { Slot as SlotPrimitive } from 'radix-ui';
import { cva, type VariantProps } from 'class-variance-authority';
import type { ComponentPropsWithoutRef, ReactNode, Ref } from 'react';

import { cn } from '../cn';

export type SurfaceTone = 'default' | 'subtle' | 'chrome';
export type SurfacePadding = 'none' | 'sm' | 'md' | 'lg';

export const surfaceVariants = cva('rounded-lg border', {
  variants: {
    tone: {
      default: '',
      subtle: '',
      chrome: '',
    },
    interactive: {
      true: 'cursor-pointer transition-colors hover:bg-action-hover',
      false: '',
    },
    selected: {
      true: 'border-accent bg-accent-100',
      false: '',
    },
    padding: {
      none: '',
      sm: 'p-3',
      md: 'p-4',
      lg: 'p-6',
    },
  },
  compoundVariants: [
    { selected: false, tone: 'default', class: 'border-divider bg-bg' },
    { selected: false, tone: 'subtle', class: 'border-divider bg-surface' },
    { selected: false, tone: 'chrome', class: 'border-divider bg-surface-chrome' },
  ],
  defaultVariants: {
    tone: 'default',
    interactive: false,
    selected: false,
    padding: 'none',
  },
});

export interface SurfaceProps
  extends Omit<ComponentPropsWithoutRef<'div'>, 'className' | 'children'>,
    Omit<VariantProps<typeof surfaceVariants>, 'tone' | 'interactive' | 'selected' | 'padding'> {
  tone?: SurfaceTone;
  interactive?: boolean;
  selected?: boolean;
  padding?: SurfacePadding;
  /** Render the child element instead of a `<div>`, keeping these classes. */
  asChild?: boolean;
  className?: string;
  children?: ReactNode;
  ref?: Ref<HTMLDivElement>;
}

export function Surface({
  tone = 'default',
  interactive = false,
  selected = false,
  padding = 'none',
  asChild = false,
  className,
  children,
  ref,
  ...rest
}: SurfaceProps) {
  const Root = asChild ? SlotPrimitive.Root : 'div';

  return (
    <Root
      {...rest}
      ref={ref}
      className={cn(surfaceVariants({ tone, interactive, selected, padding }), className)}
    >
      {children}
    </Root>
  );
}
