/**
 * Design system, layer 1 of 3 — Input.
 *
 * shadcn's Input over Industry's `.input`, retuned to what the design
 * reference draws. The reference mocks text inputs as static boxes, so the
 * shape is read off those:
 *
 *   height   32px on the settings and dialog fields, 26–28px in the command
 *            palette and session drawer — all of which §3.3 raises to
 *            `--h-ctl-sm` (32); 34 on the top-bar filters
 *   border   `1px solid var(--color-divider)`, and
 *            `1px solid var(--color-accent)` on the focused / edited box
 *   padding  `0 10px` (3× the 3.4px `--spacing` base = 10.2px)
 *   type     13px in dialogs and drawers, 14px in the shot inspector
 *   ground   transparent over the surrounding panel, except in the session
 *            drawer where the row sits on `--color-surface-chrome` and the box
 *            takes `var(--color-bg)` to separate itself
 *
 * Industry's `background: var(--color-surface)` is dropped for that last
 * reason: the reference paints the box from the ground it sits on, and a fixed
 * surface fill would be wrong in more places than it is right. Callers that
 * need the drawer treatment pass `ground="bg"`.
 *
 * The bordered box is the `<input>` itself rather than a wrapper, so the
 * `:focus-visible` ring base.css defines lands outside the border — base.css
 * is explicit that no primitive may remove that ring.
 *
 * ── Adornments live in `InputGroup` ───────────────────────────────────────
 *
 * This used to carry `leading` and `trailing` props that absolutely positioned
 * a glyph over the box's own padding. shadcn splits that into `InputGroup`,
 * and so does this: an addon is a sibling with a layout of its own, which is
 * the only version that can also hold a button or a unit that the caret must
 * not run under. See `./InputGroup`.
 */

import { cva, type VariantProps } from 'class-variance-authority';
import type { InputHTMLAttributes, Ref } from 'react';

import {
  COMPACT_CONTROL_HEIGHT_CLASS,
  COMPACT_CONTROL_PADDING_CLASS,
  COMPACT_CONTROL_TEXT_CLASS,
  type CompactControlSize,
} from './controlSize';
import { cn } from '../cn';

export type InputType = 'text' | 'search' | 'email' | 'password' | 'url' | 'tel' | 'number';
export type InputVariant = 'default' | 'plain';
export type InputSize = CompactControlSize;

export const INPUT_BASE_CLASS =
  'w-full min-w-0 rounded-md border caret-accent transition-colors ' +
  'placeholder:text-neutral-600 ' +
  'px-3 ' +
  'hover:not-disabled:not-focus:border-neutral-600 ' +
  'focus:border-accent ' +
  'disabled:opacity-45';

export const inputVariants = cva(
  'w-full min-w-0 caret-accent transition-colors placeholder:text-neutral-600 disabled:opacity-45',
  {
    variants: {
      variant: {
        default:
          'rounded-md border px-3 hover:not-disabled:not-focus:border-neutral-600 focus:border-accent',
        plain: 'rounded-none border-0 bg-transparent px-0 focus-visible:outline-none',
      },
      size: {
        xs: cn(COMPACT_CONTROL_HEIGHT_CLASS.xs, COMPACT_CONTROL_TEXT_CLASS.xs),
        sm: cn(COMPACT_CONTROL_HEIGHT_CLASS.sm, COMPACT_CONTROL_TEXT_CLASS.sm),
        md: cn(COMPACT_CONTROL_HEIGHT_CLASS.md, COMPACT_CONTROL_TEXT_CLASS.md),
        lg: cn(COMPACT_CONTROL_HEIGHT_CLASS.lg, COMPACT_CONTROL_TEXT_CLASS.lg),
        hero: cn(COMPACT_CONTROL_HEIGHT_CLASS.hero, COMPACT_CONTROL_TEXT_CLASS.hero),
      },
      ground: {
        transparent: 'bg-transparent',
        bg: 'bg-bg',
      },
      invalid: {
        true: '',
        false: '',
      },
      mono: {
        true: 'font-mono',
        false: '',
      },
    },
    compoundVariants: [
      { variant: 'default', size: 'xs', class: COMPACT_CONTROL_PADDING_CLASS.xs },
      { variant: 'default', invalid: false, class: 'border-neutral-400' },
      { variant: 'default', invalid: true, class: 'border-fail' },
    ],
    defaultVariants: {
      variant: 'default',
      size: 'sm',
      ground: 'transparent',
      invalid: false,
      mono: false,
    },
  },
);

export interface InputProps
  extends Omit<InputHTMLAttributes<HTMLInputElement>, 'className' | 'size' | 'type' | 'children'>,
    Omit<VariantProps<typeof inputVariants>, 'variant' | 'size'> {
  variant?: InputVariant;
  size?: InputSize;
  type?: InputType;
  /** Paint the box on `--color-bg` instead of leaving it transparent. */
  ground?: 'transparent' | 'bg';
  /** Tabular data — tick numbers, checksums, paths. */
  mono?: boolean;
  invalid?: boolean;
  className?: string;
  ref?: Ref<HTMLInputElement>;
}

export function Input({
  variant = 'default',
  size = 'sm',
  type = 'text',
  ground = 'transparent',
  mono = false,
  invalid = false,
  className,
  ref,
  ...rest
}: InputProps) {
  return (
    <input
      {...rest}
      ref={ref}
      type={type}
      {...(invalid ? { 'aria-invalid': true } : {})}
      className={cn(
        inputVariants({
          variant,
          size,
          ground: variant === 'plain' ? 'transparent' : ground,
          invalid,
          mono,
        }),
        className,
      )}
    />
  );
}
