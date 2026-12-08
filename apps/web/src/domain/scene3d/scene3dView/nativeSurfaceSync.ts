/**
 * Physical client-rect measurement and DOM overlay occluder extraction for the native
 * Windows child-HWND Vulkan swapchain surface.
 */

const OVERLAY_SELECTOR = [
  '[data-radix-popper-content-wrapper]',
  '[role="dialog"]',
  '[role="alertdialog"]',
  '[role="menu"]',
  '[role="listbox"]',
  '[role="tooltip"]',
].join(', ');

export interface NativeSurfaceRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly occluders: readonly (readonly [number, number, number, number])[];
}

export function measureNativeSurfaceRect(
  el: HTMLElement,
  physicalWidth: number,
  physicalHeight: number,
): NativeSurfaceRect | null {
  if (physicalWidth < 2 || physicalHeight < 2) {
    return null;
  }
  const rect = el.getBoundingClientRect();
  if (rect.width < 2 || rect.height < 2) {
    return null;
  }
  const dpr = Number.isFinite(window.devicePixelRatio) && window.devicePixelRatio > 0
    ? window.devicePixelRatio
    : 1;
  const x = Math.round(rect.left * dpr);
  const y = Math.round(rect.top * dpr);
  const width = Math.max(2, Math.round(physicalWidth));
  const height = Math.max(2, Math.round(physicalHeight));

  const occluders: [number, number, number, number][] = [];
  if (typeof document !== 'undefined') {
    const nodes = document.querySelectorAll(OVERLAY_SELECTOR);
    for (let i = 0; i < nodes.length; i += 1) {
      const node = nodes[i];
      if (!(node instanceof HTMLElement)) continue;
      if (node.contains(el) || el.contains(node)) continue;
      const ov = node.getBoundingClientRect();
      if (ov.width < 1 || ov.height < 1) continue;
      const ix0 = Math.max(rect.left, ov.left);
      const iy0 = Math.max(rect.top, ov.top);
      const ix1 = Math.min(rect.right, ov.right);
      const iy1 = Math.min(rect.bottom, ov.bottom);
      if (ix1 <= ix0 || iy1 <= iy0) continue;
      const ox = Math.max(0, Math.floor((ix0 - rect.left) * dpr) - 2);
      const oy = Math.max(0, Math.floor((iy0 - rect.top) * dpr) - 2);
      const ow = Math.min(width - ox, Math.ceil((ix1 - ix0) * dpr) + 4);
      const oh = Math.min(height - oy, Math.ceil((iy1 - iy0) * dpr) + 4);
      if (ow > 0 && oh > 0) {
        occluders.push([ox, oy, ow, oh]);
      }
    }
  }

  return { x, y, width, height, occluders };
}

export function sameSurfaceSyncKey(
  visible: boolean,
  rect: NativeSurfaceRect | null,
): string {
  if (!visible || rect === null) {
    return 'hidden';
  }
  const occ = rect.occluders.map((o) => o.join(',')).join(';');
  return `${rect.x},${rect.y},${rect.width},${rect.height}|${occ}`;
}
