import assert from 'node:assert/strict';
import test from 'node:test';
import { weaponFinish } from '../src/cstv/finish.ts';
import { ItemLooks, itemDefinition } from '../src/cstv/itemLooks.ts';

const ak = { className: 'CAK47', defindex: 7 };
const attr = (index, value) => ({ m_iAttributeDefinitionIndex: index, m_iRawValue32: value });
const bits = id => new Float32Array(new Uint32Array([id]).buffer)[0];
const gun = (attributes, kit = 0) => ({
  'CAK47.m_AttributeManager.m_Item.m_NetworkedDynamicAttributes.m_Attributes': attributes,
  'CAK47.m_nFallbackPaintKit': kit,
});

test('the equipped item takes its finish from network attribute 6, not the seed or owner', () => {
  const { paintKit: kit } = new ItemLooks().weapon(gun([attr(7, 583.10144), attr(6, 282)]), ak);
  assert.equal(kit, 282);
  assert.deepEqual(weaponFinish(7, kit, 'zh-CN'), { name: '红线', color: '#d32ce6' });
  assert.equal(weaponFinish(7, kit, 'en-US').name, 'Redline');
  assert.equal(weaponFinish(61, kit, 'en-US'), undefined);
  assert.equal(weaponFinish(61, 1142, 'zh-CN').name, '印花集');
});

test('unpainted, incomplete and unknown items have no finish label', () => {
  const looks = new ItemLooks();
  assert.equal(looks.weapon(gun([], 282), ak).paintKit, 282);
  assert.equal(looks.weapon(gun([attr(6, 0)], 282), ak).paintKit, undefined);
  assert.equal(looks.weapon(gun(undefined, -1), ak).paintKit, undefined);
  assert.equal(looks.weapon(gun({}, 7.1), ak).paintKit, undefined);
  assert.equal(weaponFinish(7, 99999, 'zh-CN'), undefined);
  assert.equal(weaponFinish(undefined, undefined, 'en-US'), undefined);
});

test('Inferno round 9 pickup retains the previous owner’s AK finish and the current player’s gloves', () => {
  const looks = new ItemLooks();
  const weapon = gun([
    attr(6, 282), attr(7, 583.1014404296875), attr(8, 0.2857091426849365),
    ...[113, 117, 121, 125].map(index => attr(index, 8.407790785948902e-44)),
    attr(299, bits(37)), attr(300, 6.553638458251953), attr(301, 0.7669517397880554),
    attr(302, 1.176793098449707), attr(321, bits(1771)),
  ]);
  const pawn = {
    'CCSPlayerPawn.m_EconGloves.m_iItemDefinitionIndex': 5034,
    'CCSPlayerPawn.m_EconGloves.m_NetworkedDynamicAttributes.m_Attributes': [
      attr(6, 10063), attr(7, 587.5040893554688), attr(8, 0.1385265588760376),
    ],
  };
  const look = looks.weapon(weapon, ak);
  assert.equal(look.paintKit, 282);
  assert.equal(look.seed, 583);
  assert.equal(look.wear, 0.2857091426849365);
  assert.deepEqual(look.stickers, [0, 1, 2, 3].map(slot => ({
    id: 60, slot, schemaSlot: slot, scale: 1, rotation: 0, wear: 0, offsetX: 0, offsetY: 0,
  })));
  assert.deepEqual(look.charm, {
    id: 37, seed: 0, stickerId: 1771, anchor: [6.553638458251953, 0.7669517397880554, 1.176793098449707],
  });
  const gloves = looks.gloves(pawn);
  assert.deepEqual(gloves, { defIndex: 5034, paintKit: 10063, seed: 587, wear: 0.1385265588760376 });
  assert.equal(looks.gloves(pawn), gloves);
  pawn['CCSPlayerPawn.m_EconGloves.m_iItemDefinitionIndex'] = 0;
  assert.equal(looks.gloves(pawn), undefined);
  assert.equal(looks.weapon(weapon, ak), look);
  assert.equal(itemDefinition(65535), undefined);
  assert.equal(itemDefinition(5037), 5037);
});

test('a charm can be the only decoration and incomplete mounts use the model anchor', () => {
  const looks = new ItemLooks();
  const attrs = [attr(299, bits(22)), attr(306, bits(759)), attr(300, -2), attr(301, 0)];
  const entity = gun(attrs);
  const a = looks.weapon(entity, ak);
  assert.deepEqual(a.charm, { id: 22, seed: 759 });
  assert.equal(a.stickers, undefined);
  attrs.push(attr(302, 0));
  assert.deepEqual(looks.weapon(entity, ak).charm.anchor, [-2, 0, 0]);
  attrs[0] = attr(321, bits(1771));
  assert.equal(looks.weapon(entity, ak).charm, undefined);
});

test('all five stickers preserve their own transforms and repeated or high-numbered anchors', () => {
  const attrs = [
    attr(294, bits(6)), attr(293, bits(6)), attr(292, 0),
    attr(286, 0.09), attr(287, -0.1), attr(130, 0.25), attr(131, 1.2), attr(132, -45),
    ...[0, 1, 2, 3, 4].map(i => attr(113 + i * 4, bits(9700 + i))),
  ];
  const look = new ItemLooks().weapon(gun(attrs), ak);
  assert.equal(look.paintKit, undefined);
  assert.deepEqual(look.stickers.map(s => s.schemaSlot), [0, 1, 0, 6, 6]);
  assert.deepEqual(look.stickers[4], {
    id: 9704, slot: 4, schemaSlot: 6, scale: 1.2, rotation: -45, wear: 0.25, offsetX: 0.09, offsetY: -0.1,
  });
});

test('in-place attribute edits and fallback changes never mutate previous frames', () => {
  const looks = new ItemLooks();
  const attrs = [attr(125, bits(76)), attr(8, 0.35)];
  const entity = { ...gun(attrs, 123), 'CAK47.m_nFallbackSeed': 0, 'CAK47.m_flFallbackWear': 0.5 };
  const a = looks.weapon(entity, ak);
  assert.equal(a, looks.weapon(entity, ak));
  assert.equal(a.stickers[0].slot, 3);
  assert.equal(a.seed, 0);
  attrs[0].m_iRawValue32 = bits(77);
  const b = looks.weapon(entity, ak);
  assert.equal(a.stickers[0].id, 76);
  assert.equal(b.stickers[0].id, 77);
  attrs.length = 0;
  const c = looks.weapon(entity, ak);
  assert.equal(c.stickers, undefined);
  assert.equal(b.wear, 0.35);
  assert.equal(c.wear, 0.5);
  entity['CAK47.m_nFallbackSeed'] = 22;
  assert.equal(looks.weapon(entity, ak).seed, 22);
  assert.equal(c.seed, 0);
});

test('a repeated or missing attribute cannot keep a stale sticker in the cache', () => {
  const looks = new ItemLooks();
  const attrs = [attr(113, bits(89)), attr(117, bits(90))];
  const entity = gun(attrs);
  assert.equal(looks.weapon(entity, ak).stickers.length, 2);
  attrs[1] = attrs[0];
  assert.equal(looks.weapon(entity, ak).stickers.length, 1);
  attrs[1] = undefined;
  assert.equal(looks.weapon(entity, ak).stickers.length, 1);
  attrs.length = 1;
  attrs[0] = null;
  assert.equal(looks.weapon(entity, ak).stickers, undefined);
});
