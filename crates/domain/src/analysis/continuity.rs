use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ts_rs::TS;

use super::{EventKind, MatchAnalysis, RoundSummary};

impl MatchAnalysis {
    /// Replaces side-based T/CT totals with stable Team A/B identities when
    /// every competitive round carries a complete, consistent roster.
    ///
    /// The first complete round roster anchors Team A to that round's T side
    /// and Team B to its CT side. Every round winner is then attributed using
    /// that round's roster, so halftime and overtime side swaps cannot corrupt
    /// the match score. Returns `false` without mutating the analysis when the
    /// decoded evidence is incomplete or inconsistent.
    pub fn normalize_team_continuity(&mut self) -> bool {
        let Some(continuity) = TeamContinuity::derive(self) else {
            return false;
        };

        for player in &mut self.players {
            if continuity.team_a.contains(&player.steam_id) {
                "A"
            } else {
                "B"
            }
            .clone_into(&mut player.team);
        }
        for (round, result) in self.rounds.iter_mut().zip(&continuity.rounds) {
            round.winner.clone_from(&result.winner);
            round.team_a_score = result.team_a_score;
            round.team_b_score = result.team_b_score;
        }
        self.teams = vec![
            crate::TeamSummary {
                name: "Team A".to_owned(),
                side: "A".to_owned(),
                score: continuity.team_a_score,
                players: continuity.team_a.into_iter().collect(),
            },
            crate::TeamSummary {
                name: "Team B".to_owned(),
                side: "B".to_owned(),
                score: continuity.team_b_score,
                players: continuity.team_b.into_iter().collect(),
            },
        ];
        true
    }

    /// Projects the two local five-player lineups proven by every competitive
    /// round roster. The stable identifier is derived only from the five
    /// canonical Steam64 identities; file names and display labels never
    /// participate in identity.
    #[must_use]
    pub fn verified_local_lineups(&self) -> Option<[VerifiedLocalLineup; 2]> {
        let continuity = TeamContinuity::derive(self)?;
        let team_a = lineup_members(&continuity.team_a)?;
        let team_b = lineup_members(&continuity.team_b)?;
        let anchor_lineup_id = local_lineup_id(&team_a);
        let opponent_lineup_id = local_lineup_id(&team_b);
        Some([
            VerifiedLocalLineup {
                lineup_id: anchor_lineup_id.clone(),
                opponent_lineup_id: opponent_lineup_id.clone(),
                team_slot: TeamSlot::A,
                members: team_a,
                rounds_for: continuity.team_a_score,
                rounds_against: continuity.team_b_score,
            },
            VerifiedLocalLineup {
                lineup_id: opponent_lineup_id,
                opponent_lineup_id: anchor_lineup_id,
                team_slot: TeamSlot::B,
                members: team_b,
                rounds_for: continuity.team_b_score,
                rounds_against: continuity.team_a_score,
            },
        ])
    }
}

/// Which side of a map a lineup played.
///
/// Two values, and the database has said so since the schema was written:
/// `CHECK(team_slot IN ('A', 'B'))`. Everything above it carried a `String`
/// anyway, so the generated TypeScript said `string` and the web app kept a
/// runtime guard for the pair — the one check `SQLite` had already made.
///
/// It is a slot, not a side: `A` is whichever lineup the projection anchored
/// on, not the terrorists. Nothing here maps to CT/T.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub enum TeamSlot {
    A,
    B,
}

impl std::fmt::Display for TeamSlot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::A => "A",
            Self::B => "B",
        })
    }
}

impl std::str::FromStr for TeamSlot {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "A" => Ok(Self::A),
            "B" => Ok(Self::B),
            other => Err(format!("unknown team slot: {other}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VerifiedLocalLineup {
    pub lineup_id: String,
    pub opponent_lineup_id: String,
    pub team_slot: TeamSlot,
    pub members: [String; 5],
    pub rounds_for: u32,
    pub rounds_against: u32,
}

fn lineup_members(players: &BTreeSet<String>) -> Option<[String; 5]> {
    let members = players
        .iter()
        .filter(|player| is_canonical_steam64(player))
        .cloned()
        .collect::<Vec<_>>();
    members.try_into().ok()
}

fn local_lineup_id(members: &[String; 5]) -> String {
    let mut digest = Sha256::new();
    digest.update(members.join("\n").as_bytes());
    hex::encode(digest.finalize())
}

fn is_canonical_steam64(value: &str) -> bool {
    if value.len() != 17 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let Ok(steam_id) = value.parse::<u64>() else {
        return false;
    };
    let universe = (steam_id >> 56) & 0xff;
    let account_type = (steam_id >> 52) & 0x0f;
    let instance = (steam_id >> 32) & 0x000f_ffff;
    let account_id = steam_id & u64::from(u32::MAX);
    universe == 1 && account_type == 1 && instance == 1 && account_id != 0
}

#[derive(Debug)]
struct TeamContinuity {
    team_a: BTreeSet<String>,
    team_b: BTreeSet<String>,
    team_a_score: u32,
    team_b_score: u32,
    rounds: Vec<StableRoundResult>,
}

#[derive(Debug)]
struct StableRoundResult {
    winner: String,
    team_a_score: u32,
    team_b_score: u32,
}

impl TeamContinuity {
    fn derive(analysis: &MatchAnalysis) -> Option<Self> {
        let first_roster = analysis.rounds.first().and_then(round_roster)?;
        let team_a = roster_side(&first_roster, "T")?;
        let team_b = roster_side(&first_roster, "CT")?;
        if team_a.len() != 5 || team_b.len() != 5 {
            return None;
        }
        let analyzed_players = analysis
            .players
            .iter()
            .map(|player| player.steam_id.clone())
            .collect::<BTreeSet<_>>();
        if analyzed_players.len() != analysis.players.len()
            || analyzed_players != team_a.union(&team_b).cloned().collect()
        {
            return None;
        }

        let expected_players = team_a.union(&team_b).cloned().collect::<BTreeSet<_>>();
        let mut scores = [0_u32; 2];
        let mut rounds = Vec::with_capacity(analysis.rounds.len());
        for round in &analysis.rounds {
            let roster = round_roster(round)?;
            if roster.keys().cloned().collect::<BTreeSet<_>>() != expected_players {
                return None;
            }
            let anchor_side = stable_team_side(&roster, &team_a)?;
            let opponent_side = stable_team_side(&roster, &team_b)?;
            if anchor_side == opponent_side {
                return None;
            }
            let winner = match normalized_team_label(&round.winner) {
                Some("A") => "A",
                Some("B") => "B",
                _ => {
                    let winner_side = normalized_side(&round.winner)?;
                    if winner_side == anchor_side {
                        "A"
                    } else if winner_side == opponent_side {
                        "B"
                    } else {
                        return None;
                    }
                }
            };
            if winner == "A" {
                scores[0] = scores[0].saturating_add(1);
            } else {
                scores[1] = scores[1].saturating_add(1);
            }
            rounds.push(StableRoundResult {
                winner: winner.to_owned(),
                team_a_score: scores[0],
                team_b_score: scores[1],
            });
        }

        Some(Self {
            team_a,
            team_b,
            team_a_score: scores[0],
            team_b_score: scores[1],
            rounds,
        })
    }
}

fn round_roster(round: &RoundSummary) -> Option<BTreeMap<String, String>> {
    let roster = round
        .events
        .iter()
        .find(|event| event.kind == EventKind::RoundStart)?
        .detail
        .get("_round_roster")?
        .as_object()?;
    roster
        .iter()
        .map(|(player, side)| {
            let side = side.as_str().and_then(normalized_side)?;
            Some((player.clone(), side.to_owned()))
        })
        .collect()
}

fn roster_side(roster: &BTreeMap<String, String>, side: &str) -> Option<BTreeSet<String>> {
    let players = roster
        .iter()
        .filter(|(_, player_side)| player_side.as_str() == side)
        .map(|(player, _)| player.clone())
        .collect::<BTreeSet<_>>();
    (!players.is_empty()).then_some(players)
}

fn stable_team_side<'a>(
    roster: &'a BTreeMap<String, String>,
    players: &BTreeSet<String>,
) -> Option<&'a str> {
    let mut sides = players
        .iter()
        .map(|player| roster.get(player).map(String::as_str));
    let side = sides.next()??;
    sides
        .all(|candidate| candidate == Some(side))
        .then_some(side)
}

fn normalized_side(side: &str) -> Option<&'static str> {
    match side.trim().to_ascii_uppercase().as_str() {
        "T" | "TERRORIST" | "TERRORISTS" | "2" => Some("T"),
        "CT" | "COUNTER-TERRORIST" | "COUNTER-TERRORISTS" | "COUNTERTERRORIST" | "3" => Some("CT"),
        _ => None,
    }
}

fn normalized_team_label(team: &str) -> Option<&'static str> {
    match team.trim().to_ascii_uppercase().as_str() {
        "A" => Some("A"),
        "B" => Some("B"),
        _ => None,
    }
}
