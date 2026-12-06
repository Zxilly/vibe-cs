/**
 * Design system, layer 1 of 3 — NavItem.
 *
 * Single source of truth for navigation rows and tabs across the shell
 * (`SideNav`) and workspace sub-navigation (`SubNav`). Built on `cva` +
 * Radix `Slot` (`asChild`) so `<Link>` destinations and `<button>` actions
 * (such as 「收起侧栏」) share identical height, padding, gap, focus inset,
 * and active/muted states.
 */

import { t } from '@lingui/core/macro';
import { Slot as SlotPrimitive } from 'radix-ui';
import { cva, type VariantProps } from 'class-variance-authority';
import type { ButtonHTMLAttributes, ReactNode, Ref } from 'react';
import { useId, useState } from 'react';

import { Tooltip } from '../feedback/Tooltip';
import { cn } from '../cn';

export type NavItemLayout = 'rail' | 'rail-icon' | 'subnav-rail' | 'subnav-tab';
export type NavItemTone = 'default' | 'muted';

export const navItemVariants = cva(
  'transition-colors focus-visible:-outline-offset-2 disabled:opacity-45 aria-disabled:opacity-45',
  {
    variants: {
      layout: {
        rail: 'flex h-[var(--h-nav-item)] w-full items-center gap-3 rounded-sm px-3 text-left text-base font-medium',
        'rail-icon': 'relative grid size-[var(--h-ctl-md)] place-items-center rounded-md',
        'subnav-rail': 'flex h-[var(--h-row-compact)] w-full items-center gap-3 rounded-none px-5 text-left text-base',
        'subnav-tab': 'flex h-[var(--h-nav-item)] items-center gap-2 whitespace-nowrap rounded-none px-3 text-sm font-medium',
      },
      active: {
        true: '',
        false: 'hover:bg-action-hover',
      },
      tone: {
        default: '',
        muted: '',
      },
    },
    compoundVariants: [
      { active: false, tone: 'default', layout: 'rail', class: 'text-neutral-800' },
      { active: false, tone: 'default', layout: 'rail-icon', class: 'text-neutral-800' },
      { active: false, tone: 'default', layout: 'subnav-rail', class: 'text-text' },
      { active: false, tone: 'default', layout: 'subnav-tab', class: 'text-neutral-700' },
      { active: false, tone: 'muted', class: 'text-neutral-600 hover:text-text' },
      {
        active: true,
        layout: 'rail',
        class: 'bg-accent-100 text-accent-800 shadow-[inset_2px_0_0_var(--color-accent)]',
      },
      {
        active: true,
        layout: 'rail-icon',
        class: 'bg-accent-100 text-accent-800 shadow-[inset_2px_0_0_var(--color-accent)]',
      },
      {
        active: true,
        layout: 'subnav-rail',
        class: 'bg-accent-100 font-medium text-accent-800 shadow-[inset_2px_0_0_var(--color-accent)]',
      },
      {
        active: true,
        layout: 'subnav-tab',
        class: 'bg-accent-100 text-accent-700 shadow-[inset_0_-2px_0_var(--color-accent)]',
      },
    ],
    defaultVariants: {
      layout: 'rail',
      active: false,
      tone: 'default',
    },
  },
);

export interface NavItemProps
  extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'className' | 'type'>,
    Omit<VariantProps<typeof navItemVariants>, 'layout' | 'active' | 'tone'> {
  layout?: NavItemLayout;
  active?: boolean;
  tone?: NavItemTone;
  /** Render the child element (for example `<Link>`) instead of a `<button>`, keeping these classes. */
  asChild?: boolean;
  /** Why the item is unavailable. Rendered for assistive technology and as a tooltip. */
  disabledReason?: string | undefined;
  type?: 'button' | 'submit' | 'reset';
  className?: string;
  children?: ReactNode;
  ref?: Ref<HTMLButtonElement>;
}

export function NavItem(props: NavItemProps) {
  const hasReasonProp = 'disabledReason' in props;
  const hasAriaCurrentProp = 'aria-current' in props;
  const {
    layout = 'rail',
    active = false,
    tone = 'default',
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

  // Latch wrapping once an item carries `disabledReason` so toggling it never
  // unmounts/remounts the underlying control and drops focus.
  const [wrapped, setWrapped] = useState(() => !asChild && (hasReasonProp || hasReason));
  if (!asChild && (hasReasonProp || hasReason) && !wrapped) {
    setWrapped(true);
  }
  const useWrapper = !asChild && wrapped;

  const Root = asChild ? SlotPrimitive.Root : 'button';

  const control = (
    <Root
      {...rest}
      ref={ref}
      {...(asChild
        ? disabled
          ? { 'aria-disabled': true }
          : {}
        : { type, disabled })}
      {...(hasAriaCurrentProp ? {} : active ? { 'aria-current': 'page' as const } : {})}
      {...(showReason ? { 'aria-describedby': reasonId } : {})}
      className={cn(
        navItemVariants({ layout, active, tone }),
        useWrapper && 'disabled:pointer-events-none',
        className,
      )}
    >
      {asChild ? <SlotPrimitive.Slottable>{children}</SlotPrimitive.Slottable> : children}
    </Root>
  );

  if (!useWrapper) return control;

  return (
    <>
      <Tooltip
        content={showReason ? disabledReason : undefined}
        wrap
        wrapFocusable={showReason}
        side="bottom"
        wrapClassName={cn(
          (layout === 'rail' || layout === 'subnav-rail') && 'w-full',
          layout === 'rail-icon' && 'flex-none',
          disabled && 'cursor-not-allowed',
        )}
      >
        {control}
      </Tooltip>
      {showReason ? (
        <span id={reasonId} className="sr-only">
          {t`暂时不能执行：${disabledReason}`}
        </span>
      ) : null}
    </>
  );
}
