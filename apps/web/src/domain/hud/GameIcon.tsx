/*
 * Domain layer — the game's own HUD icons (weapons, equipment, kill marks).
 *
 * They are Valve's, so nothing here ships one: `app` reads them from the
 * installed game and provides them by name. Without a provider, or for a name
 * the installation does not have, `useGameIcon` answers null and the caller
 * draws what it drew before.
 */

import { createContext, useContext } from 'react';

import { cn } from '../../design/primitives';

export interface HudIcon {
  readonly url: string;
  /** Width over height. */
  readonly ratio: number;
}

const GameIcons = createContext<ReadonlyMap<string, HudIcon>>(new Map());

export const GameIconsProvider = GameIcons.Provider;

/** Every icon of the installation, keyed `group/name`. */
export function useGameIcons(): ReadonlyMap<string, HudIcon> {
  return useContext(GameIcons);
}

export interface GameIconProps {
  readonly icon: HudIcon;
  /** The name a reader hears and a pointer sees. */
  readonly label: string;
  /** CSS pixels. */
  readonly height: number;
  /** Caps the width of a long rifle in a narrow slot. */
  readonly maximumWidth?: number | undefined;
  readonly className?: string | undefined;
}

/** The icon's shape in the current text colour, so it follows the theme. */
export function GameIcon({ icon, label, height, maximumWidth, className }: GameIconProps) {
  const width = Math.min(height * icon.ratio, maximumWidth ?? Number.POSITIVE_INFINITY);
  const mask = `url("${icon.url}") center / contain no-repeat`;
  return (
    <span
      role="img"
      aria-label={label}
      title={label}
      data-game-icon=""
      /* Forced colours would repaint the background the mask cuts its shape from. */
      className={cn('inline-block flex-none bg-current forced-colors:bg-[CanvasText] forced-colors:[forced-color-adjust:none]', className)}
      style={{ width, height, mask, WebkitMask: mask }}
    />
  );
}
