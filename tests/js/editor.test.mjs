// Pure editor logic from static/js/editor.js: Fountain <-> blocks, inference, keys.
// Run with `node --test tests/js`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const E = require('../../static/js/editor.js');

const b = (type, text) => ({ type, text });

// Every type, forced markers and cues. Kept in step with SAMPLE in tests/editor.rs.
const SAMPLE = [
  b('scene', 'INT. COMMUNITY CENTER - NIGHT'),
  b('cue', 'Lights up on the circle'),
  b('action', 'A circle of folding chairs. DANA, 40s, grips her cup.'),
  b('character', 'DANA'),
  b('dialogue', 'Hi. I’m Dana. On Tuesday a man waved at me.'),
  b('parenthetical', '(beat)'),
  b('dialogue', 'He was waving at a bus.'),
  b('cue', 'Sound: a bus pulling away, off left'),
  b('character', 'Group'),
  b('parenthetical', '(in unison)'),
  b('dialogue', 'Hi, Dana.'),
  b('action', 'BANG'),
  b('action', 'INT. is not a heading here'),
  b('action', '!Exclaims first'),
  b('scene', 'The parking lot'),
  b('transition', 'CUT TO:'),
  b('transition', 'Smash cut'),
  b('character', 'GREG (V.O.)'),
  b('cue', 'Blackout'),
  b('dialogue', 'And the hand?'),
  b('action', '@not a character'),
  b('cue', ''),
];

test('serialize uses forced markers only where inference would be wrong', () => {
  const text = E.serialize(SAMPLE);
  assert.equal(text, [
    'INT. COMMUNITY CENTER - NIGHT',
    '',
    '[[CUE: Lights up on the circle]]',
    '',
    'A circle of folding chairs. DANA, 40s, grips her cup.',
    '',
    'DANA',
    'Hi. I’m Dana. On Tuesday a man waved at me.',
    '(beat)',
    'He was waving at a bus.',
    '',
    '[[CUE: Sound: a bus pulling away, off left]]',
    '',
    '@Group',
    '(in unison)',
    'Hi, Dana.',
    '',
    'BANG',
    '',
    '!INT. is not a heading here',
    '',
    '!!Exclaims first',
    '',
    '.The parking lot',
    '',
    'CUT TO:',
    '',
    '>Smash cut',
    '',
    'GREG (V.O.)',
    '[[CUE: Blackout]]',
    'And the hand?',
    '',
    '@not a character',
    '',
    '[[CUE: ]]',
    '',
  ].join('\n'));
});

test('round trip is lossless over every type', () => {
  const text = E.serialize(SAMPLE);
  const back = E.parse(text);
  assert.equal(back.front, '');
  assert.deepEqual(back.blocks, SAMPLE);
  assert.equal(E.serialize(back), text);
});

test('title page is kept verbatim', () => {
  const src = 'Title: Wavers\nAuthor: Me\n\nINT. HALL\n\nDANA\nHi.\n';
  const doc = E.parse(src);
  assert.equal(doc.front, 'Title: Wavers\nAuthor: Me');
  assert.deepEqual(doc.blocks, [b('scene', 'INT. HALL'), b('character', 'DANA'), b('dialogue', 'Hi.')]);
  assert.equal(E.serialize(doc), src);
});

test('parse mirrors the server rules', () => {
  const doc = E.parse([
    'EXT. PARK - DAY',
    '',
    'MAUD',
    '(quietly)',
    'Line one',
    'line two',
    '',
    'LOUD ACTION',
    '',
    '===',
    '',
    '[[a note]] Action with a note',
    '> FADE OUT.',
    '',
    '..not a scene',
  ].join('\r\n'));
  assert.deepEqual(doc.blocks, [
    b('scene', 'EXT. PARK - DAY'),
    b('character', 'MAUD'),
    b('parenthetical', '(quietly)'),
    b('dialogue', 'Line one'),
    b('dialogue', 'line two'),
    b('action', 'LOUD ACTION'),
    b('action', '==='),
    b('action', '[[a note]] Action with a note'),
    b('transition', 'FADE OUT.'),
    b('action', '..not a scene'),
  ]);
});

test('serialize tidies blocks', () => {
  assert.equal(E.serialize([b('action', '  hi  '), b('dialogue', ''), b('action', 'a\nb')]), 'hi\n\na b\n');
  assert.equal(E.serialize([]), '');
  // A parenthetical typed without brackets gets them.
  assert.equal(E.serialize([b('character', 'DANA'), b('parenthetical', 'beat'), b('dialogue', 'Hi')]), 'DANA\n(beat)\nHi\n');
  // Cue text cannot break out of its note.
  assert.equal(E.serialize([b('cue', 'a ]] b [[[ c')]), '[[CUE: a  b [ c]]\n');
  const back = E.parse(E.serialize([b('cue', 'x]]y')])).blocks;
  assert.deepEqual(back, [b('cue', 'xy')]);
});

test('enter picks the natural next type', () => {
  assert.deepEqual(E.onEnter('character', 'DANA'), { type: 'character', next: 'dialogue' });
  assert.deepEqual(E.onEnter('dialogue', 'Hi.'), { type: 'dialogue', next: 'action' });
  assert.deepEqual(E.onEnter('scene', 'INT. X'), { type: 'scene', next: 'action' });
  assert.deepEqual(E.onEnter('parenthetical', '(beat)'), { type: 'parenthetical', next: 'dialogue' });
  assert.deepEqual(E.onEnter('action', 'She sits.'), { type: 'action', next: 'action' });
  assert.deepEqual(E.onEnter('transition', 'CUT TO:'), { type: 'transition', next: 'scene' });
  // An all-caps action line becomes a character.
  assert.deepEqual(E.onEnter('action', 'DANA'), { type: 'character', next: 'dialogue' });
  assert.deepEqual(E.onEnter('action', 'BANG!'), { type: 'action', next: 'action' });
  // Enter on an empty speech line drops back to action without a new line.
  assert.deepEqual(E.onEnter('dialogue', ''), { type: 'action', next: null });
});

test('tab cycles types both ways', () => {
  assert.equal(E.cycleType('scene', 1), 'action');
  assert.equal(E.cycleType('transition', 1), 'scene');
  assert.equal(E.cycleType('scene', -1), 'transition');
  assert.equal(E.cycleType('dialogue', -1), 'character');
  assert.equal(E.cycleType('cue', 1), 'cue');
  let t = 'action';
  for (let i = 0; i < E.TYPES.length; i++) { t = E.cycleType(t, 1); }
  assert.equal(t, 'action');
});

test('type inference while typing', () => {
  assert.equal(E.inferType('int. kitchen', 'action'), 'scene');
  assert.equal(E.inferType('CUT TO:', 'action'), 'transition');
  assert.equal(E.inferType('Cut to:', 'action'), 'action');
  assert.equal(E.inferType('kitchen', 'scene'), 'action');
  assert.equal(E.inferType('', 'scene'), 'scene');
  assert.equal(E.inferType('(beat', 'dialogue'), 'parenthetical');
  assert.equal(E.inferType('Hello', 'parenthetical'), 'dialogue');
  assert.equal(E.inferType('INT. something', 'dialogue'), 'dialogue');
  assert.equal(E.inferType('anything', 'character'), 'character');
});

test('a bit: Add cue puts a [[CUE: ]] line of its own at the caret', () => {
  // empty text: the cue alone, caret between the space and ]]
  assert.deepEqual(E.addCue('', 0), { text: '[[CUE: ]]', caret: 7 });
  // at the end of a line: a new line before it, nothing after
  assert.deepEqual(E.addCue('Hello', 5), { text: 'Hello\n[[CUE: ]]', caret: 13 });
  // at the start of a line after a newline: no extra newline before, one after
  assert.deepEqual(E.addCue('One\nTwo', 4), { text: 'One\n[[CUE: ]]\nTwo', caret: 11 });
  // mid-line: the line is split around the cue
  assert.deepEqual(E.addCue('ab', 1), { text: 'a\n[[CUE: ]]\nb', caret: 9 });
  // at the very start
  assert.deepEqual(E.addCue('Text', 0), { text: '[[CUE: ]]\nText', caret: 7 });
  // out-of-range carets are clamped
  assert.equal(E.addCue('x', 99).text, 'x\n[[CUE: ]]');
  assert.equal(E.addCue('x', -3).text, '[[CUE: ]]\nx');
  const r = E.addCue('Line one', 8);
  const typed = r.text.slice(0, r.caret) + 'Lights down' + r.text.slice(r.caret);
  assert.equal(typed, 'Line one\n[[CUE: Lights down]]');
});

test('lazy: computes only on get after a touch, and counts changes', () => {
  let calls = 0;
  let value = 'a';
  const l = E.lazy(() => { calls++; return value; });
  assert.equal(l.rev(), 0);
  assert.equal(calls, 0); // nothing is read until asked
  assert.equal(l.get(), 'a');
  assert.equal(l.get(), 'a');
  assert.equal(calls, 1); // cached while untouched
  value = 'b';
  l.touch(); l.touch(); l.touch();
  assert.equal(calls, 1); // touching reads nothing
  assert.equal(l.rev(), 3);
  assert.equal(l.get(), 'b');
  assert.equal(calls, 2);
  // a save compares revisions: unchanged since it was sent means nothing is owed
  const sent = l.rev();
  assert.equal(l.rev() === sent, true);
  l.touch();
  assert.equal(l.rev() === sent, false);
});

test('coalesce: many calls before the frame run once; now() runs at once', () => {
  let ran = 0;
  const queue = [];
  const f = E.coalesce((cb) => queue.push(cb), () => { ran++; });
  f(); f(); f();
  assert.equal(queue.length, 1);
  assert.equal(ran, 0);
  queue.shift()();
  assert.equal(ran, 1);
  f();
  assert.equal(queue.length, 1); // a new frame may be asked for after the first ran
  f.now();
  assert.equal(ran, 2);
});

test('fitsKeepalive counts UTF-8 bytes against the 64 KiB cap', () => {
  assert.equal(E.fitsKeepalive('x'.repeat(1000)), true);
  assert.equal(E.fitsKeepalive('x'.repeat(60000)), true);
  assert.equal(E.fitsKeepalive('x'.repeat(60001)), false);
  assert.equal(E.fitsKeepalive('é'.repeat(30000)), true); // 2 bytes each
  assert.equal(E.fitsKeepalive('é'.repeat(30001)), false);
  assert.equal(E.fitsKeepalive('😀'.repeat(15000)), true); // 4 bytes each
  assert.equal(E.fitsKeepalive('😀'.repeat(15001)), false);
});
