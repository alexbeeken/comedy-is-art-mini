// The pure helpers of static/js/core.js (CIACore): the add-box submit queue and the
// modal open sequence (issue #108). Run with `node --test "tests/js/*.test.mjs"`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const C = require('../../static/js/core.js');

// A request we settle by hand.
function deferred() {
  let resolve, reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}
const tick = () => new Promise((r) => setImmediate(r));

test('loading core.js in node exposes only the pure helpers', () => {
  assert.equal(typeof C.queue, 'function');
  assert.equal(typeof C.sequence, 'function');
});

test('queue: tasks run one at a time, in the order they were pushed', async () => {
  const q = C.queue();
  const started = [];
  const reqs = [deferred(), deferred(), deferred()];
  const results = reqs.map((d, i) => q.push(() => { started.push(i); return d.promise; }));
  await tick();
  assert.deepEqual(started, [0], 'the second waits for the first');
  reqs[0].resolve('a');
  await tick();
  assert.deepEqual(started, [0, 1]);
  reqs[1].resolve('b');
  reqs[2].resolve('c');
  assert.deepEqual(await Promise.all(results), ['a', 'b', 'c']);
  assert.deepEqual(started, [0, 1, 2], 'each sent exactly once');
});

test('queue: a failure reaches its own caller and does not stop the next task', async () => {
  const q = C.queue();
  const first = q.push(() => Promise.reject(new Error('server down')));
  const second = q.push(() => 'saved');
  await assert.rejects(first, /server down/);
  assert.equal(await second, 'saved');
});

test('queue: a task that throws synchronously is a rejection, not a stuck queue', async () => {
  const q = C.queue();
  const bad = q.push(() => { throw new Error('boom'); });
  await assert.rejects(bad, /boom/);
  assert.equal(await q.push(() => 1), 1);
});

test('queue: pushing while one is in flight never drops or doubles', async () => {
  const q = C.queue();
  const sent = [];
  const gate = deferred();
  const a = q.push(() => { sent.push('a'); return gate.promise; });
  // pressed again while "a" is still being sent
  const b = q.push(() => { sent.push('b'); return 'b'; });
  const c = q.push(() => { sent.push('c'); return 'c'; });
  await tick();
  assert.deepEqual(sent, ['a']);
  gate.resolve('a');
  await Promise.all([a, b, c]);
  assert.deepEqual(sent, ['a', 'b', 'c']);
});

test('sequence: a repeat open of the path that is loading is ignored', () => {
  const s = C.sequence();
  const t = s.begin('/x/1/modal');
  assert.notEqual(t, null);
  assert.equal(s.begin('/x/1/modal'), null, 'double click');
  assert.ok(s.loading());
  assert.ok(s.live(t));
});

test('sequence: a later open makes the earlier response stale', () => {
  const s = C.sequence();
  const a = s.begin('/x/1/modal');
  const b = s.begin('/x/2/modal');
  assert.equal(s.live(a), false, 'the first answer is dropped');
  assert.equal(s.live(b), true);
  s.done(a); // a stale done changes nothing
  assert.ok(s.loading());
  s.done(b);
  assert.equal(s.loading(), false);
});

test('sequence: closing while loading (Escape) discards the response', () => {
  const s = C.sequence();
  const t = s.begin('/x/1/modal');
  s.cancel();
  assert.equal(s.live(t), false);
  assert.equal(s.loading(), false);
  // and the same path can be opened again at once
  const again = s.begin('/x/1/modal');
  assert.notEqual(again, null);
  assert.ok(s.live(again));
});

test('sequence: once loaded, the same path may be opened again (reload in place)', () => {
  const s = C.sequence();
  const t = s.begin('/x/1/modal');
  s.done(t);
  assert.equal(s.live(t), false, 'nothing to fill any more');
  const r = s.begin('/x/1/modal');
  assert.notEqual(r, null);
  assert.ok(s.live(r));
});
