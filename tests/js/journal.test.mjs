// The pure helpers of static/js/journal.js (CIAJournal): snapping the writing area to a
// ruled line, the writing area's height, the MM/DD/YY box and the batch-fetch edges.
// Run with `node --test "tests/js/*.test.mjs"`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const J = require('../../static/js/journal.js');

test('snapTarget: next line in the direction of travel, never the nearest', () => {
  assert.equal(J.snapTarget(1, 1, 560), 28, 'down from just past a line goes to the next line');
  assert.equal(J.snapTarget(27, 1, 560), 28);
  assert.equal(J.snapTarget(29, 1, 560), 56);
  assert.equal(J.snapTarget(27, -1, 560), 0, 'up goes to the line above, even when the next is nearer');
  assert.equal(J.snapTarget(29, -1, 560), 28);
  assert.equal(J.snapTarget(55, -1, 560), 28);
});

test('snapTarget: on a line stays on it, and is clamped to the last line', () => {
  assert.equal(J.snapTarget(56, 1, 560), 56);
  assert.equal(J.snapTarget(56, -1, 560), 56);
  assert.equal(J.snapTarget(57, 1, 560), 84);
  assert.equal(J.snapTarget(550, 1, 532), 532);
  assert.equal(J.snapTarget(100, 1, 0), 0);
  assert.equal(J.snapTarget(-3, -1, 560), 0);
});

test('atRest: less than half a pixel off is at rest', () => {
  assert.equal(J.atRest(56.4, 56), true);
  assert.equal(J.atRest(55.6, 56), true);
  assert.equal(J.atRest(56.5, 56), false);
  assert.equal(J.atRest(40, 56), false);
});

test('maxRest: the last line is floored to a multiple of 28', () => {
  assert.equal(J.maxRest(1000, 616), 364);
  assert.equal(J.maxRest(1000, 616) % 28, 0);
  assert.equal(J.maxRest(616, 616), 0);
  assert.equal(J.maxRest(500, 616), 0);
  assert.equal(J.maxRest(28 * 40, 28 * 22), 28 * 18);
});

test('areaHeight: whole lines, rounded down, at most 22', () => {
  assert.equal(J.areaHeight(700), 616);
  assert.equal(J.areaHeight(400), 14 * 28);
  assert.equal(J.areaHeight(411), 14 * 28);
  assert.equal(J.areaHeight(5000), 22 * 28);
  assert.equal(J.areaHeight(-50), 3 * 28);
});

test('parseJump: MM/DD/YY', () => {
  const today = '2026-12-15';
  assert.deepEqual(J.parseJump('12/14/26', today), { day: '2026-12-14' });
  assert.deepEqual(J.parseJump(' 1/2/25 ', today), { day: '2025-01-02' });
  assert.deepEqual(J.parseJump('12/15/26', today), { day: '2026-12-15' });
  assert.deepEqual(J.parseJump('02/29/24', today), { day: '2024-02-29' });
});

test('parseJump: the three messages', () => {
  const today = '2026-12-15';
  for (const bad of ['', 'tomorrow', '12-14-26', '12/14/2026', '12/14', '12/14/6', '12/ab/26']) {
    assert.deepEqual(J.parseJump(bad, today), { error: 'Write it as MM/DD/YY.' }, bad);
  }
  for (const bad of ['02/30/26', '02/29/26', '13/01/26', '00/10/26', '04/31/26']) {
    assert.deepEqual(J.parseJump(bad, today), { error: "That date doesn't exist." }, bad);
  }
  assert.deepEqual(J.parseJump('12/16/26', today), { error: "That day hasn't happened yet." });
  assert.deepEqual(J.parseJump('01/01/99', today), { error: "That day hasn't happened yet." });
});

test('dates: add days across months and years, formats', () => {
  assert.equal(J.addDays('2026-12-31', 1), '2027-01-01');
  assert.equal(J.addDays('2026-03-01', -1), '2026-02-28');
  assert.equal(J.addDays('2024-03-01', -1), '2024-02-29');
  assert.equal(J.daysBetween('2026-12-01', '2026-12-15'), 14);
  assert.equal(J.shortDate('2026-12-05'), '12/05/26');
  assert.equal(J.longDate('2026-12-15'), 'Tuesday, December 15');
});

test('edgeNeeds / batchAround: fetch within 5 pages of an edge, never past today', () => {
  const today = '2026-12-15';
  assert.deepEqual(J.edgeNeeds('2026-12-15', '2026-11-21', today, today), []);
  assert.deepEqual(J.edgeNeeds('2026-11-25', '2026-11-21', today, today), ['earlier']);
  assert.deepEqual(J.edgeNeeds('2026-11-26', '2026-11-21', today, today), []);
  assert.deepEqual(J.edgeNeeds('2026-10-10', '2026-09-01', '2026-10-14', today), ['later']);
  assert.deepEqual(J.edgeNeeds('2026-10-08', '2026-09-01', '2026-10-14', today), []);
  assert.equal(J.batchAround('earlier', '2026-11-21', today, today), '2026-11-09');
  assert.equal(J.batchAround('later', '2026-09-01', '2026-10-14', today), '2026-10-26');
  assert.equal(J.batchAround('later', '2026-09-01', '2026-12-10', today), '2026-12-15', 'clamped at today');
});
