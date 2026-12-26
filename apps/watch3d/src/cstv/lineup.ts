import type { SandboxPlayer, TeamSide } from '../types/sandbox';

// Keep number keys stable through deaths and the changing order of packet entities.
export function teamRoster(players: SandboxPlayer[], team: TeamSide) {
  return players.filter(p => p.team === team).sort((a, b) => a.slot - b.slot)
    .map((player, index) => ({ player, key: index < 5 ? (index + (team === 'CT' ? 1 : 6)) % 10 : undefined }));
}

export function lineup(players: SandboxPlayer[], team: TeamSide) {
  return teamRoster(players, team).filter(slot => slot.key !== undefined);
}

export function playerForNumber(players: SandboxPlayer[], digit: number) {
  return lineup(players, digit > 0 && digit < 6 ? 'CT' : 'T').find(p => p.key === digit)?.player;
}
