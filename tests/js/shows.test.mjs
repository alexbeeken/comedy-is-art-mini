// Pure logic from static/js/shows.js. Run with `node --test tests/js`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const S = require('../../static/js/shows.js');

test('plural and the run sheet total match the template', () => {
  assert.equal(S.plural(1, 'page'), '1 page');
  assert.equal(S.plural(0, 'page'), '0 pages');
  assert.deepEqual(S.totalLabels(1), { title: 'Running time, about 1 minute', len: '1 page' });
  assert.deepEqual(S.totalLabels(7), { title: 'Running time, about 7 minutes', len: '7 pages' });
  assert.deepEqual(S.totalLabels(0), { title: 'Running time, about 0 minutes', len: '0 pages' });
});

test('the total is summed from the lines shown', () => {
  assert.equal(S.pagesIn('1 page'), 1);
  assert.equal(S.pagesIn('12 pages'), 12);
  assert.equal(S.pagesIn('soon'), 0);
  assert.equal(S.sumPages(['2 pages', '1 page', '4 pages']), 7);
  assert.equal(S.sumPages([]), 0);
});

test('without drops one id', () => {
  assert.deepEqual(S.without([3, 1, 2], 1), [3, 2]);
});

test('polling only while the tab is showing', () => {
  assert.equal(S.shouldPoll(true), false);
  assert.equal(S.shouldPoll(false), true);
});
