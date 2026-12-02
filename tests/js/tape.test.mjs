// The YouTube postMessage player from static/js/tape.js (TapePlayer): embed URL,
// outgoing messages, origin/source checks and time tracking.
// Run with `node --test "tests/js/*.test.mjs"`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const P = require('../../static/js/tape.js');

const YT = 'https://www.youtube-nocookie.com';
const frame = { name: 'player window' };
const msg = (data, origin = YT, source = frame) => ({ data, origin, source });

test('embed URL is the nocookie embed with the JS API on and our origin', () => {
  const u = new URL(P.embedUrl('dQw4w9WgXcQ', 'https://example.org'));
  assert.equal(u.origin, YT);
  assert.equal(u.pathname, '/embed/dQw4w9WgXcQ');
  assert.equal(u.searchParams.get('enablejsapi'), '1');
  assert.equal(u.searchParams.get('origin'), 'https://example.org');
  // An odd id cannot break out of the path.
  assert.ok(P.embedUrl('a/../b?x', 'o').startsWith(YT + '/embed/a%2F..%2Fb%3Fx?'));
});

test('outgoing messages follow the iframe protocol', () => {
  assert.deepEqual(JSON.parse(P.listening()), { event: 'listening', id: 1, channel: 'widget' });
  assert.deepEqual(JSON.parse(P.command('seekTo', [42, true])),
    { event: 'command', func: 'seekTo', args: [42, true], id: 1, channel: 'widget' });
  assert.deepEqual(JSON.parse(P.command('playVideo')).args, []);
});

test('messages from any other origin or window are ignored', () => {
  const good = JSON.stringify({ event: 'infoDelivery', info: { currentTime: 5 } });
  assert.ok(P.parse(msg(good), frame));
  assert.equal(P.parse(msg(good, 'https://www.youtube.com'), frame), null);
  assert.equal(P.parse(msg(good, 'https://evil.example'), frame), null);
  assert.equal(P.parse(msg(good, 'https://www.youtube-nocookie.com.evil.example'), frame), null);
  assert.equal(P.parse(msg(good, YT, { other: true }), frame), null, 'another frame');
  assert.equal(P.parse(msg('not json'), frame), null);
  assert.equal(P.parse(msg('{"no":"event"}'), frame), null);
  assert.equal(P.parse(msg(null), frame), null);
  // Object data (structured clone) is accepted too.
  assert.equal(P.parse(msg({ event: 'onReady' }), frame).event, 'onReady');
});

test('infoDelivery drives the current time and playing state', () => {
  const st = { ready: false, playing: false, time: 0, at: null };
  P.apply(st, { event: 'initialDelivery', info: { currentTime: 0, playerState: -1 } }, 1000);
  assert.equal(st.ready, true);
  assert.equal(st.playing, false);
  P.apply(st, { event: 'infoDelivery', info: { currentTime: 12.4, playerState: 1 } }, 2000);
  assert.equal(st.playing, true);
  assert.equal(P.timeAt(st, 2000), 12.4);
  // Between deliveries the clock carries the time on while playing.
  assert.ok(Math.abs(P.timeAt(st, 3500) - 13.9) < 1e-9);
  P.apply(st, { event: 'onStateChange', info: 2 }, 3600);
  assert.equal(st.playing, false);
  assert.equal(P.timeAt(st, 9000), 12.4, 'paused: no interpolation');
  // Junk values are ignored.
  P.apply(st, { event: 'infoDelivery', info: { currentTime: 'x' } }, 9000);
  P.apply(st, { event: 'infoDelivery', info: { currentTime: Infinity } }, 9000);
  assert.equal(st.time, 12.4);
});
