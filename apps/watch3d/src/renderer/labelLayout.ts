export const LABEL_HEIGHT = 26;

export interface LabelAnchor {
  anchorX: number;
  anchorY: number;
  footX: number;
  footY: number;
  important: boolean;
  placed: boolean;
  dx: number;
  dy: number;
}

const rows = [-23, 30, -56, 63, -89, 96];
const columns = [0, -0.55, 0.55, -1.05, 1.05];

// Collect every anchor before placing the first label. Even a player who
// cannot fit a nameplate must retain a clear team marker.
export function arrangeLabels(tags: LabelAnchor[], width: number, top: number, bottom: number, right: number) {
  const half = width / 2, inset = half + 3;
  tags.sort((a, b) => Number(b.important) - Number(a.important));
  nextTag: for (let i = 0; i < tags.length; i++) {
    const tag = tags[i];
    tag.placed = false;
    if (right < 2 * inset) continue;
    for (const column of columns) {
      const dx = Math.max(inset - tag.anchorX, Math.min(column * width, right - inset - tag.anchorX));
      if (Math.abs(dx) > width * 1.1) continue;
      const x = tag.anchorX + dx;
      candidate: for (const dy of rows) {
        const y = tag.anchorY + dy;
        if (y < top + 16 || y > bottom - 16) continue;
        for (let j = 0; j < tags.length; j++) {
          const other = tags[j];
          const pad = Math.max(7, Math.abs(other.footY - other.anchorY) * 0.25);
          if (x + half > Math.min(other.anchorX, other.footX) - pad &&
              x - half < Math.max(other.anchorX, other.footX) + pad &&
              y + LABEL_HEIGHT / 2 > Math.min(other.anchorY, other.footY) - 7 &&
              y - LABEL_HEIGHT / 2 < Math.max(other.anchorY, other.footY) + 7) continue candidate;
          if (j < i && other.placed && Math.abs(other.anchorX + other.dx - x) < width + 3 &&
              Math.abs(other.anchorY + other.dy - y) < LABEL_HEIGHT + 5) continue candidate;
        }
        tag.placed = true;
        tag.dx = dx;
        tag.dy = dy;
        continue nextTag;
      }
    }
  }
}
