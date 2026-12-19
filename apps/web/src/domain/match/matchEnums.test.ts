import { i18n } from '@lingui/core';
import { beforeAll, describe, expect, it } from 'vitest';

import {
  EVIDENCE_KIND,
  HIGHLIGHT_KIND,
  HIGHLIGHT_KINDS,
  KEY_ROUND,
  normaliseRoundEndReason,
  ROUND_END_REASON,
  ROUND_END_REASONS,
  TEAM_SIDE,
  type EvidenceKind,
  type TeamSide,
} from './matchEnums';

beforeAll(() => {
  i18n.loadAndActivate({ locale: 'zh-CN', messages: {} });
});

describe('the tables are total', () => {
  it('gives every enum member a label and distinct glyph', () => {
    const sides = Object.keys(TEAM_SIDE) as TeamSide[];
    expect(sides).toHaveLength(2);
    for (const side of sides) {
      expect(i18n._(TEAM_SIDE[side].label)).not.toBe('');
      expect(TEAM_SIDE[side].abbreviation).toMatch(/^(?:CT|T)$/u);
    }

    expect(ROUND_END_REASONS.toSorted()).toEqual(Object.keys(ROUND_END_REASON).toSorted());
    for (const reason of ROUND_END_REASONS) {
      expect(i18n._(ROUND_END_REASON[reason].label)).not.toBe('');
    }

    const evidenceKinds = Object.keys(EVIDENCE_KIND) as EvidenceKind[];
    for (const kind of evidenceKinds) {
      expect(i18n._(EVIDENCE_KIND[kind].label)).not.toBe('');
    }

    expect(HIGHLIGHT_KINDS.toSorted()).toEqual(Object.keys(HIGHLIGHT_KIND).toSorted());
    for (const kind of HIGHLIGHT_KINDS) {
      expect(i18n._(HIGHLIGHT_KIND[kind].label)).not.toBe('');
    }

    const reasonIcons = ROUND_END_REASONS.map((reason) => ROUND_END_REASON[reason].icon);
    expect(new Set(reasonIcons).size).toBe(reasonIcons.length);
    const evidenceIcons = evidenceKinds.map((kind) => EVIDENCE_KIND[kind].icon);
    expect(new Set(evidenceIcons).size).toBe(evidenceIcons.length);
    const sideIcons = sides.map((side) => TEAM_SIDE[side].icon);
    expect(new Set(sideIcons).size).toBe(sideIcons.length);

    expect(i18n._(KEY_ROUND.label)).toBe('关键回合');
  });
});

describe('normaliseRoundEndReason', () => {
  it('normalises canonical, SFUI, and loose round end reasons', () => {
    expect(normaliseRoundEndReason('t_killed')).toBe('elimination');
    expect(normaliseRoundEndReason('ct_killed')).toBe('elimination');
    expect(normaliseRoundEndReason('bomb_defused')).toBe('bomb-defused');
    expect(normaliseRoundEndReason('bomb_exploded')).toBe('bomb-exploded');
    expect(normaliseRoundEndReason('time_ran_out')).toBe('time-expired');
    expect(normaliseRoundEndReason('#SFUI_Notice_CTs_Win')).toBe('elimination');
    expect(normaliseRoundEndReason('#SFUI_Notice_Bomb_Defused')).toBe('bomb-defused');
    expect(normaliseRoundEndReason('#SFUI_Notice_Target_Bombed')).toBe('bomb-exploded');
    expect(normaliseRoundEndReason('#SFUI_Notice_Target_Saved')).toBe('time-expired');
    expect(normaliseRoundEndReason('Bomb Defused')).toBe('bomb-defused');
    expect(normaliseRoundEndReason('surrender')).toBe('unknown');
    expect(normaliseRoundEndReason(null)).toBe('unknown');
    expect(normaliseRoundEndReason(undefined)).toBe('unknown');
  });
});
