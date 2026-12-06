import { t } from '@lingui/core/macro';
import { Slot as SlotPrimitive } from 'radix-ui';
import { cva, type VariantProps } from 'class-variance-authority';
import type { ButtonHTMLAttributes, ReactNode, Ref } from 'react';
import { useId, useState } from 'react';

import {
  COMPACT_CONTROL_HEIGHT_CLASS,
  COMPACT_CONTROL_PADDING_CLASS,
  COMPACT_CONTROL_SQUARE_CLASS,
  COMPACT_CONTROL_TEXT_CLASS,
  CONTROL_HEIGHT_CLASS,
  CONTROL_PADDING_CLASS,
  CONTROL_SQUARE_CLASS,
  CONTROL_TEXT_CLASS,
  type CompactControlSize,
} from './controlSize';
import { Tooltip } from '../feedback/Tooltip';
import { cn } from '../cn';

export type ButtonVariant = 'primary' | 'secondary' | 'ghost' | 'danger' | 'media';
export type ButtonSize = CompactControlSize;

/** Shared Figma Button variants; state changes never change the box size. */
export const buttonVariants = cva(
  'inline-flex items-center justify-center gap-2 whitespace-nowrap rounded-md border font-heading ' +
    'font-medium transition-colors ' +
    'disabled:opacity-45 aria-disabled:opacity-45',
  {
    variants: {
      variant: {
        primary:
          'border-accent bg-accent text-on-accent hover:not-disabled:bg-accent-600 active:not-disabled:bg-accent-700',
        secondary:
          'border-neutral-400 text-text ' +
          'hover:not-disabled:bg-action-hover ' +
          'active:not-disabled:bg-action-pressed',
        ghost:
          'border-transparent text-neutral-700 ' +
          'hover:not-disabled:bg-action-hover ' +
          'active:not-disabled:bg-action-pressed',
        danger:
          'border-fail bg-fail text-on-accent ' +
          'hover:not-disabled:bg-danger-hover ' +
          'active:not-disabled:bg-danger-pressed',
        /** High-contrast dark-media-surface control; stays legible over video & 3D viewports in both UI themes. */
        media:
          'border-media-divider bg-media/80 text-on-media ' +
          'hover:not-disabled:border-on-media-muted hover:not-disabled:bg-media ' +
          'active:not-disabled:bg-media-divider',
      },
      size: {
        xs: cn(COMPACT_CONTROL_HEIGHT_CLASS.xs, COMPACT_CONTROL_TEXT_CLASS.xs, 'gap-1.5'),
        sm: cn(CONTROL_HEIGHT_CLASS.sm, CONTROL_TEXT_CLASS.sm),
        md: cn(CONTROL_HEIGHT_CLASS.md, CONTROL_TEXT_CLASS.md),
        lg: cn(CONTROL_HEIGHT_CLASS.lg, CONTROL_TEXT_CLASS.lg),
        hero: cn(CONTROL_HEIGHT_CLASS.hero, CONTROL_TEXT_CLASS.hero, 'leading-6'),
      },
      /** Square, label-less action. Requires `aria-label`. */
      icon: { true: 'flex-none px-0', false: '' },
      /** Full-width action (`.btn-block`). */
      block: { true: 'w-full', false: '' },
      /** `flex:1` — an equal share of a button row. */
      grow: { true: 'flex-1', false: '' },
    },
    /* Inline padding is a function of both axes: a square has none, ghost keeps
       Industry's tighter step, and everything else takes the size's own. */
    compoundVariants: [
      { icon: false, variant: 'ghost', size: 'xs', class: COMPACT_CONTROL_PADDING_CLASS.xs },
      { icon: false, variant: 'ghost', size: 'sm', class: 'px-3' },
      { icon: false, variant: 'ghost', size: 'md', class: 'px-3' },
      { icon: false, variant: 'ghost', size: 'lg', class: 'px-3' },
      { icon: false, variant: 'ghost', size: 'hero', class: 'px-3' },
      { icon: false, variant: 'primary', size: 'xs', class: COMPACT_CONTROL_PADDING_CLASS.xs },
      { icon: false, variant: 'primary', size: 'sm', class: CONTROL_PADDING_CLASS.sm },
      { icon: false, variant: 'primary', size: 'md', class: CONTROL_PADDING_CLASS.md },
      { icon: false, variant: 'primary', size: 'lg', class: CONTROL_PADDING_CLASS.lg },
      { icon: false, variant: 'primary', size: 'hero', class: CONTROL_PADDING_CLASS.hero },
      { icon: false, variant: 'secondary', size: 'xs', class: COMPACT_CONTROL_PADDING_CLASS.xs },
      { icon: false, variant: 'secondary', size: 'sm', class: CONTROL_PADDING_CLASS.sm },
      { icon: false, variant: 'secondary', size: 'md', class: CONTROL_PADDING_CLASS.md },
      { icon: false, variant: 'secondary', size: 'lg', class: CONTROL_PADDING_CLASS.lg },
      { icon: false, variant: 'secondary', size: 'hero', class: CONTROL_PADDING_CLASS.hero },
      { icon: false, variant: 'danger', size: 'xs', class: COMPACT_CONTROL_PADDING_CLASS.xs },
      { icon: false, variant: 'danger', size: 'sm', class: CONTROL_PADDING_CLASS.sm },
      { icon: false, variant: 'danger', size: 'md', class: CONTROL_PADDING_CLASS.md },
      { icon: false, variant: 'danger', size: 'lg', class: CONTROL_PADDING_CLASS.lg },
      { icon: false, variant: 'danger', size: 'hero', class: CONTROL_PADDING_CLASS.hero },
      { icon: false, variant: 'media', size: 'xs', class: COMPACT_CONTROL_PADDING_CLASS.xs },
      { icon: false, variant: 'media', size: 'sm', class: CONTROL_PADDING_CLASS.sm },
      { icon: false, variant: 'media', size: 'md', class: CONTROL_PADDING_CLASS.md },
      { icon: false, variant: 'media', size: 'lg', class: CONTROL_PADDING_CLASS.lg },
      { icon: false, variant: 'media', size: 'hero', class: CONTROL_PADDING_CLASS.hero },
      { icon: true, size: 'xs', class: COMPACT_CONTROL_SQUARE_CLASS.xs },
      { icon: true, size: 'sm', class: CONTROL_SQUARE_CLASS.sm },
      { icon: true, size: 'md', class: CONTROL_SQUARE_CLASS.md },
      { icon: true, size: 'lg', class: CONTROL_SQUARE_CLASS.lg },
      { icon: true, size: 'hero', class: CONTROL_SQUARE_CLASS.hero },
    ],
    defaultVariants: { variant: 'secondary', size: 'md', icon: false, block: false, grow: false },
  },
);

export interface ButtonProps
  extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'className' | 'type'>,
    Omit<VariantProps<typeof buttonVariants>, 'variant' | 'size'> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  /** Render the child element instead of a `<button>`, keeping these classes. */
  asChild?: boolean;
  /** Why the action is unavailable. Rendered for assistive technology and as a tooltip. */
  disabledReason?: string | undefined;
  type?: 'button' | 'submit' | 'reset';
  className?: string;
  children?: ReactNode;
  ref?: Ref<HTMLButtonElement>;
}

export function Button(props: ButtonProps) {
  const hasReasonProp = 'disabledReason' in props;
  const {
    variant = 'secondary',
    size = 'md',
    icon = false,
    block = false,
    grow = false,
    asChild = false,
    disabled = false,
    disabledReason,
    type = 'button',
    className,
    children,
    ref,
    ...rest
  } = props;

  const generatedId = useId();
  const reasonId = `${generatedId}-reason`;
  const hasReason = disabledReason !== undefined && disabledReason !== '';
  const showReason = disabled && hasReason;

  // Latch wrapping once a button carries `disabledReason` (even conditionally)
  // so toggling `disabledReason` between a string and `undefined` never
  // unmounts/remounts the `<button>` and drops focus.
  const [wrapped, setWrapped] = useState(() => !asChild && (hasReasonProp || hasReason));
  if (!asChild && (hasReasonProp || hasReason) && !wrapped) {
    setWrapped(true);
  }
  const useWrapper = !asChild && wrapped;

  const Root = asChild ? SlotPrimitive.Root : 'button';

  const button = (
    <Root
      {...rest}
      ref={ref}
      /* A `Slot` passes everything to the child, and `type` on an `<a>` means
         something else entirely. Only a real button gets it. */
      {...(asChild ? {} : { type })}
      disabled={disabled}
      {...(showReason ? { 'aria-describedby': reasonId } : {})}
      className={cn(
        buttonVariants({ variant, size, icon, block, grow }),
        // In Chromium/WebView2 a disabled `<button>` swallows pointermove unless
        // pointer-events are disabled on it so hover reaches the Tooltip wrapper.
        useWrapper && 'disabled:pointer-events-none',
        className,
      )}
    >
      {/* `Slottable` marks which child becomes the borrowed element. */}
      {asChild ? <SlotPrimitive.Slottable>{children}</SlotPrimitive.Slottable> : children}
    </Root>
  );

  if (!useWrapper) return button;

  /* Two paths to the same sentence, because neither reaches everyone.
     `aria-describedby` is what a screen reader reads; the tooltip is what a
     sighted mouse user sees — and it has to wrap rather than borrow the
     button, since a disabled control raises no pointer events at all. That is
     the bug the native `title` here used to hide; see `feedback/Tooltip`.

     `sr-only` is out of flow (position: absolute), so the extra node never
     becomes a flex item of the surrounding row. It sits outside the button on
     purpose: text inside it would join the accessible *name*, and the reason
     is a description. */
  return (
    <>
      {/* `wrap` is latched so the button keeps its identity when it becomes
          available; only the tab stop is conditional, because an enabled
          button is its own. */}
      <Tooltip
        content={showReason ? disabledReason : undefined}
        wrap
        wrapFocusable={showReason}
        /* Below the control: a reason reads as a footnote to the button, and a
           box above a toolbar button lands on the toolbar's neighbours. Radix
           flips it back up when there is no room underneath. */
        side="bottom"
        /* The wrapper is the flex item now, so it inherits the modifiers that
           only mean anything to a flex item, plus `cursor-not-allowed` while
           the inner disabled button has `pointer-events-none`. */
        wrapClassName={cn(
          block && 'w-full',
          grow && 'flex-1',
          icon && 'flex-none',
          disabled && 'cursor-not-allowed',
        )}
      >
        {button}
      </Tooltip>
      {showReason ? <span id={reasonId} className="sr-only">
        {t`暂时不能执行：${disabledReason}`}
      </span> : null}
    </>
  );
}
