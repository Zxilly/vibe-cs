import type { SandboxPlayer } from '../../types/sandbox';

function paint(kit?: number, seed = 0, wear = 0) {
  return kit ? { kit, seed, wear } : undefined;
}

export function weaponLook(p: SandboxPlayer) {
  if (!p.weaponDefIndex || !(p.paintKit || p.stickers?.length || p.charm)) return;
  return JSON.stringify({
    kind: 'weapon', item: p.weaponDefIndex, paint: paint(p.paintKit, p.paintSeed, p.paintWear),
    stickers: p.stickers ?? [], charm: p.charm,
  });
}

export function gloveLook(p: SandboxPlayer) {
  const g = p.gloves;
  if (!g?.paintKit) return;
  return JSON.stringify({
    kind: 'gloves', item: g.defIndex, agent: p.characterDefIndex ?? (p.team === 'CT' ? 5037 : 5036),
    paint: paint(g.paintKit, g.seed, g.wear),
  });
}

export function worldAgentLook(p: SandboxPlayer) {
  const defaultAgent = p.team === 'CT' ? 5037 : 5036;
  const agent = p.characterDefIndex ?? defaultAgent;
  const g = p.gloves;
  const glove = g?.paintKit ? { item: g.defIndex, paint: paint(g.paintKit, g.seed, g.wear)! } : undefined;
  if (agent === defaultAgent && !glove) return;
  return JSON.stringify({ kind: 'worldagent', agent, glove });
}

export function worldWeaponLook(p: SandboxPlayer) {
  if (!p.weaponDefIndex || !(p.paintKit || p.stickers?.length)) return;
  return JSON.stringify({
    kind: 'worldweapon', item: p.weaponDefIndex,
    paint: paint(p.paintKit, p.paintSeed, p.paintWear),
    stickers: p.stickers ?? [],
  });
}
