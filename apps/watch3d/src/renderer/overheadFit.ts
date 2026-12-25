export interface Viewport {
  width: number;
  height: number;
  top: number;
  bottom: number;
  right: number;
}

/** North is -Z in the sandbox. The camera still projects the entire canvas. */
export function overheadFit({ width, height, top, bottom, right }: Viewport, spanX: number, spanZ: number) {
  const units = Math.max(spanX / Math.max(1, width - right), spanZ / Math.max(1, height - top - bottom)) / 0.94;
  return {
    half: height * units / 2,
    offsetX: right * units / 2,
    offsetZ: (bottom - top) * units / 2,
  };
}
