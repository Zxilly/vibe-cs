import { describe, expect, it } from 'vitest';

import { isKeyPrefixOf, qk, QUERY_NAMESPACE } from './keys';

describe('canonical query keys', () => {
  it('keeps all Project resources below one Project detail key', () => {
    const detail = qk.projects.detail('project-1');
    expect(isKeyPrefixOf(detail, qk.projects.changeGroups('project-1'))).toBe(true);
    expect(isKeyPrefixOf(detail, qk.projects.deliveryGate('project-1'))).toBe(true);
    expect(isKeyPrefixOf(detail, qk.projects.editLease('project-1'))).toBe(true);
  });

  it('keeps map scenes clear of what a config save invalidates', () => {
    expect(isKeyPrefixOf(qk.config.all, qk.maps.scene('de_mirage'))).toBe(false);
    expect(isKeyPrefixOf(qk.maps.scenes(), qk.maps.scene('de_mirage'))).toBe(true);
  });

  it('keeps every player asset below one prefix, apart from the scenes and the config', () => {
    for (const key of [qk.maps.playerKit(), qk.maps.agent(5037), qk.maps.weapon('7')]) {
      expect(isKeyPrefixOf(qk.maps.playerAssets(), key)).toBe(true);
      expect(isKeyPrefixOf(qk.maps.scenes(), key)).toBe(false);
      expect(isKeyPrefixOf(qk.config.all, key)).toBe(false);
    }
  });

  it('contains no retired Plan, Montage, or Editor namespace', () => {
    expect(Object.values(QUERY_NAMESPACE)).not.toContain('plans');
    expect(Object.values(QUERY_NAMESPACE)).not.toContain('montage');
    expect(Object.values(QUERY_NAMESPACE)).not.toContain('editor');
  });
});
