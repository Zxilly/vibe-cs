import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { indexRounds } from '../src/cstv/demoRounds.ts';
import { roundStatus } from '../src/cstv/replayEvents.ts';

function demo() {
  const reader = { gameRules: { roundsPlayed: 0, isWarmup: false }, gameEvents: new EventEmitter() };
  const rounds = indexRounds(reader);
  const send = (tick, event, payload) => {
    reader.currentTick = tick;
    reader.gameEvents.emit(event, payload);
  };
  return { rules: reader.gameRules, rounds, send };
}

test('opening freeze end indexes the missing first start and excludes warmup', () => {
  const { rules, rounds, send } = demo();
  rules.isWarmup = true;
  send(1, 'round_start');
  send(2, 'bomb_planted');
  send(3, 'round_end', { winner: 2 });
  assert.deepEqual(rounds, []);
  rules.isWarmup = false;
  send(50, 'round_freeze_end');
  send(75, 'bomb_planted');
  rules.roundsPlayed = 1;
  send(100, 'round_end', { winner: 3 });
  send(150, 'round_start');
  assert.deepEqual(rounds, [
    { number: 1, start: 0, plant: 75, end: 100, winner: 'CT' },
    { number: 2, start: 150 },
  ]);
  assert.deepEqual(roundStatus(rounds[0], 100), { planted: true, winner: 'CT' });
  assert.deepEqual(roundStatus(rounds[0], 75), { planted: true, winner: undefined });
  assert.deepEqual(roundStatus(rounds[0], 74), { planted: false, winner: undefined });
  assert.deepEqual(roundStatus(rounds[1], 200), { planted: false, winner: undefined });
});

test('a recording can open on a round end, with the outcome already counted', () => {
  const { rules, rounds, send } = demo();
  rules.roundsPlayed = 14;
  send(32, 'round_end', { winner: 2 });
  send(60, 'round_start');
  send(60, 'round_start');
  assert.deepEqual(rounds, [
    { number: 14, start: 0, end: 32, winner: 'T' },
    { number: 15, start: 60 },
  ]);
});

test('round start at tick zero keeps its original number even before the score updates', () => {
  const { rules, rounds, send } = demo();
  rules.roundsPlayed = 14;
  send(0, 'round_start');
  send(32, 'round_end', { winner: 0 });
  assert.deepEqual(rounds, [{ number: 15, start: 0, end: 32 }]);
});
