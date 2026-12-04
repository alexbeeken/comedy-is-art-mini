// Pure local-update logic from static/js/sets.js. Run with `node --test tests/js`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const S = require('../../static/js/sets.js');

const joke = (id, words) => ({ id, text: 'j' + id, words, seconds: S.secondsFor(words), shorthand: '', fallback: 'j' });
const fresh = () => ({
  sets: [{ id: 1, name: 'A', items: [joke(1, 30), joke(2, 45), joke(3, 5)], words: 80, seconds: 32, time: '0:32' },
         { id: 2, name: 'B', items: [joke(2, 45)], words: 45, seconds: 18, time: '0:18' }],
  jokes: [{ ...joke(1, 30), sets: [1] }, { ...joke(2, 45), sets: [1, 2] }, { ...joke(3, 5), sets: [1] }, { ...joke(4, 100), sets: [] }],
  backlog: [joke(4, 100)],
});

test('time matches the server: 150 wpm, rounded, m:ss', () => {
  assert.equal(S.secondsFor(0), 0);
  assert.equal(S.secondsFor(80), 32);
  assert.equal(S.secondsFor(1), 0);
  assert.equal(S.secondsFor(2), 1);
  assert.equal(S.clock(0), '0:00');
  assert.equal(S.clock(65), '1:05');
  assert.equal(S.clock(600), '10:00');
});

test('movedIds moves one step and refuses the ends', () => {
  assert.deepEqual(S.movedIds([1, 2, 3], 2, -1), [2, 1, 3]);
  assert.deepEqual(S.movedIds([1, 2, 3], 2, 1), [1, 3, 2]);
  assert.equal(S.movedIds([1, 2, 3], 1, -1), null);
  assert.equal(S.movedIds([1, 2, 3], 3, 1), null);
  assert.equal(S.movedIds([1, 2, 3], 9, 1), null);
});

test('droppedIds puts the dragged joke where the target was', () => {
  assert.deepEqual(S.droppedIds([1, 2, 3], 1, 3), [2, 1, 3]);
  assert.deepEqual(S.droppedIds([1, 2, 3], 3, 1), [3, 1, 2]);
  assert.equal(S.droppedIds([1, 2, 3], 2, 2), null);
  assert.equal(S.droppedIds([1, 2, 3], 2, 9), null);
});

test('orderItems reorders items and leaves totals alone', () => {
  const d = fresh();
  S.orderItems(d.sets[0], [3, 1, 2]);
  assert.deepEqual(S.idsOf(d.sets[0]), [3, 1, 2]);
  assert.equal(d.sets[0].time, '0:32');
});

test('addJoke appends, retotals, updates the picker lists and leaves the backlog', () => {
  const d = fresh();
  assert.equal(S.addJoke(d, 2, { ...d.jokes[3] }), true);
  const b = d.sets[1];
  assert.deepEqual(S.idsOf(b), [2, 4]);
  assert.equal(b.words, 145);
  assert.equal(b.seconds, 58);
  assert.equal(b.time, '0:58');
  assert.deepEqual(d.jokes[3].sets, [2]);
  assert.deepEqual(d.backlog, []);
  assert.equal('sets' in b.items[1], false);
  assert.equal(S.addJoke(d, 2, d.jokes[3]), false);
  assert.equal(S.addJoke(d, 99, d.jokes[3]), false);
});

test('removeJoke retotals and reports whether the joke is now in no set', () => {
  const d = fresh();
  assert.deepEqual(S.removeJoke(d, 1, 2), { index: 1, orphan: false });
  assert.deepEqual(S.idsOf(d.sets[0]), [1, 3]);
  assert.equal(d.sets[0].words, 35);
  assert.equal(d.sets[0].time, '0:14');
  assert.deepEqual(d.jokes[1].sets, [2]);
  assert.deepEqual(S.removeJoke(d, 1, 3), { index: 1, orphan: true });
  assert.deepEqual(d.jokes[2].sets, []);
  assert.equal(S.removeJoke(d, 1, 3), null);
  S.removeJoke(d, 1, 1);
  assert.equal(d.sets[0].time, '0:00');
});
