export type Item = 'sniper' | 'ak' | 'm4' | 'rifle' | 'pistol' | 'knife' | 'c4' | 'throwable';

export const EXPORTED_WEAPONS = new Set([
  'ak47', 'aug', 'awp', 'bayonet', 'bizon', 'c4', 'cz75a', 'deagle', 'decoy', 'elite',
  'famas', 'fiveseven', 'flashbang', 'g3sg1', 'galilar', 'glock', 'healthshot', 'hegrenade',
  'hkp2000', 'incgrenade', 'knife', 'knife_butterfly', 'knife_canis', 'knife_cord', 'knife_css',
  'knife_falchion', 'knife_flip', 'knife_gut', 'knife_gypsy_jackknife', 'knife_karambit',
  'knife_kukri', 'knife_m9_bayonet', 'knife_outdoor', 'knife_push', 'knife_skeleton',
  'knife_stiletto', 'knife_survival_bowie', 'knife_t', 'knife_tactical', 'knife_ursus',
  'knife_widowmaker', 'knifegg', 'm249', 'm4a1', 'm4a1_silencer', 'mac10', 'mag7', 'molotov',
  'mp5sd', 'mp7', 'mp9', 'negev', 'nova', 'p250', 'p90', 'revolver', 'sawedoff', 'scar20',
  'sg556', 'smokegrenade', 'ssg08', 'taser', 'tec9', 'ump45', 'usp_silencer', 'xm1014',
]);

const WEAPON_ALIASES: Record<string, string> = {
  m4a1silencer: 'm4a1_silencer',
  m4a1s: 'm4a1_silencer',
  m4a4: 'm4a1',
  uspsilencer: 'usp_silencer',
  usps: 'usp_silencer',
  p2000: 'hkp2000',
  glock18: 'glock',
  deserteagle: 'deagle',
  dualberettas: 'elite',
  berettas: 'elite',
  cz75: 'cz75a',
  cz75auto: 'cz75a',
  r8: 'revolver',
  r8revolver: 'revolver',
  zeus: 'taser',
  zeusx27: 'taser',
  galil: 'galilar',
  sg553: 'sg556',
  scout: 'ssg08',
  mp5: 'mp5sd',
  ump: 'ump45',
  ppbizon: 'bizon',
  smoke: 'smokegrenade',
  flash: 'flashbang',
  he: 'hegrenade',
  incendiary: 'incgrenade',
  incendiarygrenade: 'incgrenade',
  decoygrenade: 'decoy',
  c4explosive: 'c4',
  bomb: 'c4',
  knifet: 'knife_t',
  karambit: 'knife_karambit',
  m9bayonet: 'knife_m9_bayonet',
  butterfly: 'knife_butterfly',
  butterflyknife: 'knife_butterfly',
  talon: 'knife_widowmaker',
  talonknife: 'knife_widowmaker',
  bowie: 'knife_survival_bowie',
  bowieknife: 'knife_survival_bowie',
  huntsman: 'knife_tactical',
  huntsmanknife: 'knife_tactical',
  navaja: 'knife_gypsy_jackknife',
  navajo: 'knife_gypsy_jackknife',
  shadowdaggers: 'knife_push',
  daggers: 'knife_push',
  paracord: 'knife_cord',
  survivalknife: 'knife_canis',
  nomadknife: 'knife_outdoor',
  classicknife: 'knife_css',
};

// Demo entity classes collapse the individual knife designs into weapon_knife.
const KNIVES: Record<number, string> = {
  42: 'knife', 59: 'knife_t', 500: 'bayonet', 503: 'knife_css', 505: 'knife_flip',
  506: 'knife_gut', 507: 'knife_karambit', 508: 'knife_m9_bayonet', 509: 'knife_tactical',
  512: 'knife_falchion', 514: 'knife_survival_bowie', 515: 'knife_butterfly',
  516: 'knife_push', 517: 'knife_cord', 518: 'knife_canis', 519: 'knife_ursus',
  520: 'knife_gypsy_jackknife', 521: 'knife_outdoor', 522: 'knife_stiletto',
  523: 'knife_widowmaker', 525: 'knife_skeleton', 526: 'knife_kukri',
};

export function itemKey(name: string, defIndex?: number) {
  if (defIndex && KNIVES[defIndex]) return KNIVES[defIndex];
  const raw = name
    .toLowerCase()
    .trim()
    .replace(/^(weapon|item)_/, '')
    .replace(/[\s-]+/g, '_')
    .replace(/[^a-z0-9_]/g, '');
  if (EXPORTED_WEAPONS.has(raw)) return raw;
  const compact = raw.replace(/_/g, '');
  if (EXPORTED_WEAPONS.has(compact)) return compact;
  const aliased = WEAPON_ALIASES[compact];
  if (aliased) return aliased;
  if (/knife|bayonet|karambit|daggers/.test(compact)) return 'knife';
  return raw;
}

export function category(id: string): Item | undefined {
  if (/awp|ssg08|scout|scar20|g3sg1/.test(id)) return 'sniper';
  if (id === 'knife' || id === 'knifegg' || id === 'bayonet' || id.startsWith('knife_')) return 'knife';
  if (/grenade|flashbang|molotov|decoy|healthshot/.test(id)) return 'throwable';
  if (/c4/.test(id)) return 'c4';
  if (/glock|usp|p2000|hkp2000|p250|fiveseven|tec9|cz75|deagle|deserteagle|elite|berettas|revolver|taser/.test(id)) return 'pistol';
  if (id.includes('ak47')) return 'ak';
  if (id.includes('m4a')) return 'm4';
  if (/aug|famas|galil|sg55|mp[579]|mac10|p90|ump|bizon|nova|mag7|xm1014|sawedoff|negev|m249/.test(id)) return 'rifle';
}
