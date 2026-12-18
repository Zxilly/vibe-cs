import type { MatchAnalysisRecord } from '../dto';

export function matchAnalysisRecord(): MatchAnalysisRecord {
  const unavailable = { available: false, reason: 'No parsed evidence.' };
  return {
    demo_id: 'demo-1',
    map_name: 'de_mirage',
    tick_rate: 64,
    duration_seconds: 90,
    timeline_events: {},
    verified_total_ticks: null,
    teams: [],
    players: [{
      steam_id: '7656119', spectator_slot: 3, name: 'Player', team: 'CT', kills: 1, deaths: 0,
      assists: 0, headshots: 1, damage: 100, adr: 100, kill_death_ratio: 1.5, score: 2,
    }],
    rounds: [],
    highlights: [],
    insights: {
      round_economy: [],
      player_utility: [],
      matchups: [],
      availability: {
        purchase_events: unavailable,
        purchase_spend: unavailable,
        utility_events: unavailable,
        utility_damage: unavailable,
        flash_effects: unavailable,
        matchups: unavailable,
      },
    },
  };
}

export function playerDirectoryItem(steamId: string) {
  return {
    steam_id: steamId,
    name: 'Player',
    aliases: [],
    aliases_total: 0,
    last_team: null,
    last_match_date: null,
    last_cataloged_at: '2026-08-13T18:44:19Z',
    stats: {
      matches: 1,
      kills: 1,
      deaths: 1,
      assists: 0,
      headshots: 0,
      damage: 100,
      average_adr: 100,
      average_kill_death_ratio: 1,
    },
    steam: {
      state: 'not_configured',
      persona_name: null,
      real_name: null,
      profile_url: null,
      country_code: null,
      persona_state: null,
      last_logoff: null,
      created_at: null,
      avatar_url: null,
      reason: 'Steam Web API key is not configured',
    },
  };
}
