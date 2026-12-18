import { ChevronRight } from 'lucide-react';
import { type ReactNode, useState } from 'react';

import { cn } from '../../../design/primitives';

/**
 * One Inspector group. Core groups stay open; advanced groups are native
 * disclosures that open by default only when the clip already carries that
 * kind of edit, so populated settings are never hidden behind a click.
 */
export function InspectorGroup({
  title,
  summary,
  collapsible = false,
  defaultOpen = true,
  children,
}: {
  readonly title: string;
  /** Compact state shown beside the title (count, current value). */
  readonly summary?: ReactNode;
  readonly collapsible?: boolean;
  readonly defaultOpen?: boolean;
  readonly children: ReactNode;
}) {
  // Seeded once per clip (the Inspector root is keyed by clip id); removing the
  // last effect or keyframe must not snap the group shut under the pointer.
  const [open, setOpen] = useState(defaultOpen);
  const heading = (
    <>
      <span className="min-w-0 flex-1 truncate text-xs font-semibold text-text">{title}</span>
      {summary === undefined ? null : <span className="shrink-0 font-mono text-xs text-neutral-500">{summary}</span>}
    </>
  );
  if (!collapsible) {
    return (
      <section data-inspector-group aria-label={title} className="border-t border-divider py-2">
        <div className="mb-2 flex items-center gap-2">{heading}</div>
        {children}
      </section>
    );
  }
  return (
    <details
      data-inspector-group
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
      className="group/inspector border-t border-divider">
      <summary
        aria-label={title}
        className={cn(
          'flex cursor-pointer list-none items-center gap-1.5 rounded-sm px-1 py-2.5 select-none [&::-webkit-details-marker]:hidden',
          'hover:bg-neutral-100 focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-accent-500',
        )}
      >
        <ChevronRight className="size-3.5 shrink-0 text-neutral-500 transition-transform group-open/inspector:rotate-90" aria-hidden="true" />
        {heading}
      </summary>
      {open && <div className="pb-3 [&>section:first-child]:mt-0 [&>section:first-child]:border-t-0 [&>section:first-child]:pt-0">{children}</div>}
    </details>
  );
}
