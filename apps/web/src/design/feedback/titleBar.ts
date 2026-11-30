/*
 * Design system, layer 1 of 3 — the band every floating layer stays out of.
 *
 * The window chrome is self-drawn (`app/shell/WindowTitleBar`, `--h-titlebar`),
 * so to Radix it is just the top of the viewport. A floating layer that flips
 * above its trigger would land over the bell and the window buttons, so the
 * layers anchored to a control (`Tooltip`, `Popover`) reserve that band in
 * their collision padding.
 */

/** `--h-titlebar` as a number, read from the live theme. */
export function titleBarHeightPx(): number {
  if (typeof document === 'undefined') return 0;
  const raw = getComputedStyle(document.documentElement).getPropertyValue('--h-titlebar');
  const parsed = Number.parseFloat(raw);
  return Number.isFinite(parsed) ? parsed : 0;
}

/** Radix collision padding: 8px from every edge, plus the title bar on top. */
export function anchoredCollisionPadding(titleBar: number) {
  return { top: titleBar + 8, right: 8, bottom: 8, left: 8 };
}
