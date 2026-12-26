const names: Record<string, string> = {
  AK47: 'AK-47', M4A1: 'M4A4', M4A1SILENCER: 'M4A1-S', M4A1S: 'M4A1-S',
  GALILAR: 'Galil AR', SG556: 'SG 553', SSG08: 'SSG 08', SCAR20: 'SCAR-20',
  USPSILENCER: 'USP-S', USPS: 'USP-S', GLOCK: 'Glock-18', GLOCK18: 'Glock-18',
  HKP2000: 'P2000', DEAGLE: 'Deagle', DESERTEAGLE: 'Deagle', ELITE: 'Dual Berettas',
  FIVESEVEN: 'Five-SeveN', TEC9: 'Tec-9', CZ75A: 'CZ75-Auto', REVOLVER: 'R8',
  MAC10: 'MAC-10', UMP45: 'UMP-45', MP5SD: 'MP5-SD', BIZON: 'PP-Bizon',
  MAG7: 'MAG-7', SAWEDOFF: 'Sawed-Off', TASER: 'Zeus',
  KNIFE: 'Knife', KNIFET: 'Knife', KNIFEGG: 'Gold Knife', BAYONET: 'Bayonet',
  KNIFEBUTTERFLY: 'Butterfly Knife', KNIFECANIS: 'Survival Knife', KNIFECORD: 'Paracord Knife',
  KNIFECSS: 'Classic Knife', KNIFEFALCHION: 'Falchion Knife', KNIFEFLIP: 'Flip Knife',
  KNIFEGUT: 'Gut Knife', KNIFEGYPSYJACKKNIFE: 'Navaja Knife', KNIFEKARAMBIT: 'Karambit',
  KNIFEKUKRI: 'Kukri Knife', KNIFEM9BAYONET: 'M9 Bayonet', KNIFEOUTDOOR: 'Nomad Knife',
  KNIFEPUSH: 'Shadow Daggers', KNIFESKELETON: 'Skeleton Knife', KNIFESTILETTO: 'Stiletto Knife',
  KNIFESURVIVALBOWIE: 'Bowie Knife', KNIFETACTICAL: 'Huntsman Knife', KNIFEURSUS: 'Ursus Knife',
  KNIFEWIDOWMAKER: 'Talon Knife', SMOKEGRENADE: 'Smoke', FLASHBANG: 'Flash',
  HEGRENADE: 'HE', INCGRENADE: 'Incendiary', MOLOTOV: 'Molotov', DECOY: 'Decoy',
};

/** The active inventory item and death feed use different spellings. */
export function weaponName(item: string) {
  const raw = item.replace(/^weapon_/i, '').toUpperCase();
  return names[raw.replace(/[ _-]/g, '')] ?? (raw.startsWith('KNIFE_') ? 'Knife' : raw);
}
