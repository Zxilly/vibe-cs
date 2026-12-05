import { useQuery } from '@tanstack/react-query';
import { useEffect, useState } from 'react';

import type { HudIcon } from '../domain/hud/GameIcon';
import { useDesktopClient } from './desktopClient';
import { qk } from './keys';

const VIEW_BOX = /viewBox="\s*[\d.-]+[\s,]+[\d.-]+[\s,]+([\d.]+)[\s,]+([\d.]+)/u;

/** Width over height, from the drawing's own view box. */
export function iconRatio(svg: string): number {
  const box = VIEW_BOX.exec(svg);
  const ratio = box === null ? Number.NaN : Number(box[1]) / Number(box[2]);
  return Number.isFinite(ratio) && ratio > 0 ? ratio : 1;
}

/** The game ships a few icons with nothing drawn in them (`world`, say). */
const SHAPE = /<(path|polygon|polyline|rect|circle|ellipse|line)\b/u;

const NONE: ReadonlyMap<string, HudIcon> = new Map();

/**
 * The installed game's HUD icons, keyed `group/name`. Empty while they load and
 * when there is no CS2 installation to read them from; whatever draws an icon
 * keeps its own text or glyph for that case, and for a drawing left out here.
 */
export function useHudIcons(): ReadonlyMap<string, HudIcon> {
  const client = useDesktopClient();
  const { data } = useQuery({
    queryKey: qk.config.hudIcons(),
    queryFn: ({ signal }) => client.getHudIcons(signal),
    staleTime: Number.POSITIVE_INFINITY,
    retry: false,
  });
  const [icons, setIcons] = useState(NONE);
  /* One short object URL per drawing: a data URL would be repeated in the style
     of every row of a long event list. */
  useEffect(() => {
    const next = new Map(Object.entries(data ?? {}).filter(([, svg]) => SHAPE.test(svg)).map(([name, svg]) => [name, {
      url: URL.createObjectURL(new Blob([svg], { type: 'image/svg+xml' })),
      ratio: iconRatio(svg),
    }]));
    // oxlint-disable-next-line react/set-state-in-effect -- publishes object URLs this effect creates and revokes
    setIcons(next.size === 0 ? NONE : next);
    return () => {
      for (const icon of next.values()) URL.revokeObjectURL(icon.url);
    };
  }, [data]);
  return icons;
}
