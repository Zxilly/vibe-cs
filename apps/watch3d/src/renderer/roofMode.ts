import type { FloorMode } from './floors';

export type RoofMode = 'auto' | 'closed' | 'cut';

export function roofView(mode: RoofMode, floor: FloorMode, directing: boolean, revealLower: boolean) {
  return {
    // Only a manual floor selection asks for a full tactical cutaway.
    cut: mode === 'cut' || (mode === 'auto' && typeof floor === 'number'),
    focus: directing && mode !== 'closed',
    underpass: revealLower,
  };
}
