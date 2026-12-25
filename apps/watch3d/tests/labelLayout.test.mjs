import assert from 'node:assert/strict';
import test from 'node:test';
import { arrangeLabels, LABEL_HEIGHT } from '../src/renderer/labelLayout.ts';

function anchor(anchorX, anchorY, important = false) {
  return { anchorX, anchorY, footX: anchorX, footY: anchorY, important, placed: false, dx: 0, dy: 0 };
}

test('a close-up nameplate clears the projected torso when there is no space above', () => {
  const player = { ...anchor(250, 75), footY: 145 };
  arrangeLabels([player], 120, 60, 440, 520);
  assert.ok(player.placed);
  assert.ok(player.anchorY + player.dy - LABEL_HEIGHT / 2 >= player.footY + 7 || Math.abs(player.dx) > 77);
});

test('the first nameplate leaves room for a later player marker', () => {
  const first = anchor(250, 250);
  const second = anchor(250, 227);
  arrangeLabels([first, second], 120, 62, 580, 820);
  assert.ok(first.placed && second.placed);
  assert.notEqual(first.dy, -23);
});

test('a crowded narrow view prioritizes the bomb carrier and keeps unplaced anchors', () => {
  const ordinary = anchor(60, 75);
  const bomb = anchor(60, 75, true);
  const tags = [ordinary, bomb];
  arrangeLabels(tags, 94, 35, 69, 120);
  assert.ok(bomb.placed);
  assert.ok(!ordinary.placed);
  assert.equal(tags.length, 2);
  arrangeLabels(tags, 94, 35, 69, 85);
  assert.ok(tags.every(t => !t.placed));
  arrangeLabels(tags, 94, 20, 200, 340);
  assert.ok(tags.every(t => t.placed));
});

test('nameplates avoid every player and respect the top, bottom and right panels', () => {
  const tags = Array.from({ length: 10 }, (_, i) => anchor(100 + (i % 5) * 55, i < 5 ? 218 : 245, i === 7));
  const width = 94, top = 115, bottom = 390, right = 365;
  arrangeLabels(tags, width, top, bottom, right);
  const visible = tags.filter(t => t.placed);
  assert.ok(visible.length >= 5);
  for (const tag of visible) {
    const x = tag.anchorX + tag.dx, y = tag.anchorY + tag.dy;
    assert.ok(x >= width / 2 && x <= right - width / 2);
    assert.ok(y >= top + LABEL_HEIGHT / 2 && y <= bottom - LABEL_HEIGHT / 2);
    for (const other of tags) {
      assert.ok(Math.abs(x - other.anchorX) >= width / 2 + 7 ||
        Math.abs(y - other.anchorY) >= LABEL_HEIGHT / 2 + 7);
      if (other === tag || !other.placed) continue;
      assert.ok(Math.abs(x - other.anchorX - other.dx) >= width ||
        Math.abs(y - other.anchorY - other.dy) >= LABEL_HEIGHT);
    }
  }
});
