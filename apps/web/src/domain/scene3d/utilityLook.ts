export type UtilityLook = 'smoke' | 'fire' | 'he' | 'flash' | 'decoy';

/** Event records and persistent projectile entities can describe the same effect. */
export function utilityLook(kind: string): UtilityLook | null {
  const base = kind.replace(/_event$/u, '');
  if (base === 'inferno' || base === 'molotov' || base === 'incendiary') return 'fire';
  return base === 'smoke' || base === 'he' || base === 'flash' || base === 'decoy' ? base : null;
}
