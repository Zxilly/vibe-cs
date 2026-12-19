import { describe, expect, it } from 'vitest';

import { isKeyPrefixOf, qk } from './keys';

describe('canonical query keys', () => {
  it('keeps all Project resources below one Project detail key', () => {
    const detail = qk.projects.detail('project-1');
    expect(isKeyPrefixOf(detail, qk.projects.changeGroups('project-1'))).toBe(true);
    expect(isKeyPrefixOf(detail, qk.projects.deliveryGate('project-1'))).toBe(true);
    expect(isKeyPrefixOf(detail, qk.projects.exportChains('project-1'))).toBe(true);
  });
});
