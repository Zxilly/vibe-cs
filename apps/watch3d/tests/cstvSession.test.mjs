import assert from 'node:assert/strict';
import test from 'node:test';
import { CstvSession } from '../src/cstv/CstvSession.ts';

function setup(t) {
  const original = globalThis.Worker;
  const messages = [];
  const reports = [];
  let worker;
  globalThis.Worker = class {
    constructor() { worker = this; }
    postMessage(message) { messages.push(message); }
    terminate() { this.terminated = true; }
    emit(data) { this.onmessage({ data }); }
  };
  t.after(() => {
    if (original) globalThis.Worker = original;
    else delete globalThis.Worker;
  });
  return { session: new CstvSession(error => reports.push(error)), messages, reports, get worker() { return worker; } };
}

test('switching from CSTV to a Demo cancels startup and ignores late events', async t => {
  const context = setup(t);
  const { session, messages, reports } = context;
  const pending = session.connect('https://example.org/live');
  const { worker } = context;
  const old = messages.at(-1).sessionId;
  const demo = session.loadLocalDemo(new File([], 'match.dem'));
  const sessionId = messages.at(-1).sessionId;
  await assert.rejects(pending, { name: 'AbortError' });
  assert.equal(session.live, false);
  worker.emit({ type: 'error', sessionId: old, error: 'late error' });
  worker.emit({ type: 'frames', sessionId: old, frames: [{ tick: 1, tickRate: 64, matchTimeSec: 0 }] });
  assert.equal(session.timeline.length, 0);
  assert.deepEqual(reports, []);
  worker.emit({ type: 'ready', sessionId });
  await demo;
  session.advance(0);
  assert.equal(messages.at(-1).type, 'resume');
  worker.emit({ type: 'ended', sessionId });
  assert.deepEqual(reports, [undefined]);
  const count = messages.length;
  session.advance(0);
  assert.equal(messages.length, count);
  session.dispose();
  assert.equal(worker.terminated, true);
});

test('disposing before ready rejects the current Demo and allows a new worker to start', async t => {
  const context = setup(t);
  const { session, messages, reports } = context;
  const pending = session.loadLocalDemo(new File([], 'match.dem'));
  const original = context.worker;
  session.dispose();
  await assert.rejects(pending, { name: 'AbortError' });
  assert.equal(original.terminated, true);
  const retry = session.loadLocalDemo(new File([], 'empty.dem'));
  assert.notEqual(context.worker, original);
  context.worker.emit({ type: 'error', sessionId: messages.at(-1).sessionId, error: 'Demo: no frames' });
  await assert.rejects(retry, /no frames/);
  assert.deepEqual(reports, []);
  session.dispose();
});
