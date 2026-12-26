import assert from 'node:assert/strict';
import test from 'node:test';
import { weaponFinish } from '../src/cstv/finish.ts';
import { readPaintKit } from '../src/cstv/hud.ts';

test('the equipped item takes its finish from network attribute 6, not the seed or owner', () => {
  const kit = readPaintKit([
    { m_iAttributeDefinitionIndex: 7, m_iRawValue32: 583.10144 },
    { m_iAttributeDefinitionIndex: 6, m_iRawValue32: 282 },
  ], 0);
  assert.equal(kit, 282);
  assert.deepEqual(weaponFinish(7, kit, 'zh-CN'), { name: '红线', color: '#d32ce6' });
  assert.equal(weaponFinish(7, kit, 'en-US').name, 'Redline');
  assert.equal(weaponFinish(61, kit, 'en-US'), undefined);
  assert.equal(weaponFinish(61, 1142, 'zh-CN').name, '印花集');
});

test('unpainted, incomplete and unknown items have no finish label', () => {
  assert.equal(readPaintKit([], 282), 282);
  assert.equal(readPaintKit([{ m_iAttributeDefinitionIndex: 6, m_iRawValue32: 0 }], 282), undefined);
  assert.equal(readPaintKit(undefined, -1), undefined);
  assert.equal(readPaintKit({}, 7.1), undefined);
  assert.equal(weaponFinish(7, 99999, 'zh-CN'), undefined);
  assert.equal(weaponFinish(undefined, undefined, 'en-US'), undefined);
});
