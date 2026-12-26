const aliases: Record<string, string> = {
  lynnvision: 'lvg', lynnvisiongaming: 'lvg', '100thieves': '100t',
  ninjasinpyjamas: 'nip', chinggiswarriors: 'cw', natusvincere: 'navi',
  themongolz: 'mongolz', theone: '1win', betboomteam: 'betboom', bbteam: 'betboom',
  '1winteam': '1win', theoneteam: '1win', wildcardgaming: 'wildcard',
  fazeclan: 'faze', g2esports: 'g2', furiaesports: 'furia', pvision: 'parivision',
  gosh: 'bcgame', wc: 'wildcard', pv: 'parivision', mouzesports: 'mouz', '苏第': '苏弟', '玩赖的': '玩机器',
};

export function teamKey(team: string) {
  const name = team.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '')
    .replace(/^team|队$/g, '');
  return aliases[name] ?? name;
}

export function teamPair(a: string, b: string) {
  return [teamKey(a), teamKey(b)].sort().join('/');
}
