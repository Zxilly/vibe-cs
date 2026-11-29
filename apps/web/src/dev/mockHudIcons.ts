/** Stand-in HUD icons for the browser dev server: plain shapes drawn here, none of the game's. */

const WEAPONS = ['ak47', 'awp', 'deagle', 'glock', 'm4a1', 'm4a1_silencer', 'usp_silencer', 'tec9', 'famas', 'galilar', 'mp9', 'knife', 'inferno', 'hegrenade', 'planted_c4'];
const EQUIPMENT = ['smokegrenade', 'flashbang', 'molotov', 'decoy', 'c4', 'defuser'];
const MARKS = ['icon_headshot', 'penetrate', 'noscope', 'smoke_kill', 'blind_kill', 'inairkill'];

const svg = (width: number, body: string) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${width} 32" width="${width}" height="32" fill="white">${body}</svg>`;

export function mockHudIcons(): Record<string, string> {
  return Object.fromEntries([
    ...WEAPONS.map((name) => [`equipment/${name}`, svg(72, '<path d="M2 12h52v-4h6v4h10v7H44l-4 11h-9l3-11H20l-6 6H2z"/>')]),
    ...EQUIPMENT.map((name) => [`equipment/${name}`, svg(24, '<path d="M8 2h8v5h-2l1 3a10 10 0 1 1-6 0l1-3H8z"/>')]),
    ...MARKS.map((name) => [`deathnotice/${name}`, svg(32, '<path d="M16 3a12 12 0 0 1 7 22v4H9v-4a12 12 0 0 1 7-22zm-5 10a3 3 0 1 0 .1 0zm10 0a3 3 0 1 0 .1 0z" fill-rule="evenodd"/>')]),
  ]);
}
