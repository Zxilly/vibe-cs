export const UTILITY_LOOK = {
  smoke: 'smoke',
  fire: 'fire',
  he: 'he',
  flash: 'flash',
  decoy: 'decoy',
} as const;

export type UtilityLook = (typeof UTILITY_LOOK)[keyof typeof UTILITY_LOOK];

const FIRE_LOOK_KINDS = new Set<string>(['inferno', 'molotov', 'incendiary']);
const DIRECT_LOOK_BY_KIND: Readonly<Record<string, UtilityLook>> = {
  smoke: UTILITY_LOOK.smoke,
  he: UTILITY_LOOK.he,
  flash: UTILITY_LOOK.flash,
  decoy: UTILITY_LOOK.decoy,
};

/** Event records and persistent projectile entities can describe the same effect. */
export function utilityLook(kind: string): UtilityLook | null {
  const base = kind.replace(/_event$/u, '');
  if (FIRE_LOOK_KINDS.has(base)) return UTILITY_LOOK.fire;
  return DIRECT_LOOK_BY_KIND[base] ?? null;
}
