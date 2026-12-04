/* Script editor (SPEC section 7, "editor"). Loaded by the scripts board and the
 * print page.
 *
 * The first half is pure logic with no DOM access, exported for `node --test`:
 *   parse(text)          -> { front, blocks: [{ type, text }] }   (mirrors core::fountain::parse)
 *   serialize(doc)       -> Fountain text (forced markers only where inference would be wrong)
 *   inferType(text, type)-> the type a non-forced block should have while typing
 *   onEnter(type, text)  -> { type, next } for the Enter key
 *   cycleType(type, dir) -> the next type for Tab (dir 1) / Shift+Tab (dir -1)
 *   addCue(text, at)     -> { text, caret } for a bit's "Add cue" (a [[CUE: ]] line at `at`)
 *   lazy(compute)        -> { touch(), rev(), get() }: a value recomputed on get() only after touch()
 *   coalesce(schedule, fn) -> fn that runs at most once per schedule() callback; .now() runs it at once
 *   fitsKeepalive(json)  -> true when the body is small enough for a fetch with keepalive (64 KiB cap)
 * Types: scene, action, character, dialogue, parenthetical, transition, cue.
 */
(function () {
  'use strict';

  /* ================================================================ pure logic */

  var TYPES = ['scene', 'action', 'character', 'dialogue', 'parenthetical', 'transition'];
  var CLASS = {
    scene: 'scene', action: 'action', character: 'who', dialogue: 'speech',
    parenthetical: 'paren', transition: 'transition', cue: 'cue'
  };
  var MARK = { scene: '.', action: '!', character: '@', transition: '>' };
  var TITLE_KEYS = ['title', 'credit', 'author', 'authors', 'source', 'draft date', 'date', 'contact', 'copyright'];
  var BREAK = '===';

  function hasLower(s) { return /\p{Ll}/u.test(s); }
  function hasUpper(s) { return /\p{Lu}/u.test(s); }

  function isScene(s) {
    var l = s.toLowerCase();
    return ['int.', 'ext.', 'est.', 'i/e.'].some(function (p) { return l.indexOf(p) === 0; });
  }

  function isTransition(s) { return /TO:$/.test(s) && !hasLower(s); }

  function isTitleLine(line) {
    var i = line.indexOf(':');
    return i >= 0 && TITLE_KEYS.indexOf(line.slice(0, i).trim().toLowerCase()) >= 0;
  }

  function stripNotes(line) {
    var out = '', rest = line, a;
    while ((a = rest.indexOf('[[')) >= 0) {
      out += rest.slice(0, a);
      var b = rest.indexOf(']]', a);
      if (b < 0) { rest = ''; break; }
      rest = rest.slice(b + 2);
    }
    return out + rest;
  }

  function cueText(line) {
    if (line.slice(0, 2) !== '[[' || line.slice(-2) !== ']]' || line.length < 4) { return null; }
    var inner = line.slice(2, -2);
    if (inner.indexOf('[[') >= 0 || inner.indexOf(']]') >= 0) { return null; }
    if (inner.slice(0, 4).toLowerCase() !== 'cue:') { return null; }
    return inner.slice(4).trim();
  }

  function unmark(raw, m) { return raw.charAt(0) === m ? raw.slice(1).trim() : raw; }

  /* How core::fountain::parse reads one trimmed, non-blank line in a context. */
  function classify(raw, ctx) {
    var cue = cueText(raw);
    if (cue !== null) { return { type: 'cue', text: cue }; }
    var line = stripNotes(raw).trim();
    if (!line) { return { type: 'action', text: raw }; } /* the server skips a notes-only line */
    if (line === BREAK) { return { type: 'action', text: BREAK, brk: true }; }
    if (ctx.inDialogue) {
      return { type: line.charAt(0) === '(' && line.slice(-1) === ')' ? 'parenthetical' : 'dialogue', text: raw };
    }
    var c = line.charAt(0);
    if (c === '!') { return { type: 'action', text: unmark(raw, '!') }; }
    if (c === '>') { return { type: 'transition', text: unmark(raw, '>') }; }
    if (c === '.' && line.charAt(1) !== '.') { return { type: 'scene', text: unmark(raw, '.') }; }
    if (c === '@' && ctx.nextNonblank) { return { type: 'character', text: unmark(raw, '@') }; }
    if (isScene(line)) { return { type: 'scene', text: raw }; }
    if (isTransition(line)) { return { type: 'transition', text: raw }; }
    if (ctx.wasBlank && ctx.nextNonblank && !hasLower(line) && hasUpper(line)) { return { type: 'character', text: raw }; }
    return { type: 'action', text: raw };
  }

  /* Fountain text -> { front: title-page lines (kept verbatim), blocks }. One block per line. */
  function parse(src) {
    var lines = String(src || '').split(/\r?\n/);
    var i = 0, front = '';
    if (lines.length && isTitleLine(lines[0])) {
      while (i < lines.length && lines[i].trim()) { i++; }
      front = lines.slice(0, i).join('\n');
    }
    var blocks = [], inDialogue = false, prevBlank = true;
    while (i < lines.length) {
      var raw = lines[i].trim();
      var nextNonblank = i + 1 < lines.length && lines[i + 1].trim() !== '';
      i++;
      if (!raw) { inDialogue = false; prevBlank = true; continue; }
      var wasBlank = prevBlank;
      prevBlank = false;
      var c = classify(raw, { inDialogue: inDialogue, wasBlank: wasBlank, nextNonblank: nextNonblank });
      if (c.brk) { inDialogue = false; }
      if (c.type === 'character') { inDialogue = true; }
      blocks.push({ type: c.type, text: c.text });
    }
    return { front: front, blocks: blocks };
  }

  function cleanCue(t) {
    var s = String(t || '').replace(/[\r\n]+/g, ' ');
    var prev;
    do { prev = s; s = s.replace(/\[\[|\]\]/g, ''); } while (s !== prev);
    return s.trim();
  }

  function cueLine(t) { return '[[CUE: ' + cleanCue(t) + ']]'; }

  function isSpeech(t) { return t === 'dialogue' || t === 'parenthetical'; }

  /* Blocks -> Fountain text. Accepts { front, blocks } or a bare array of blocks. */
  function serialize(doc) {
    var front = Array.isArray(doc) ? '' : (doc.front || '');
    var blocks = (Array.isArray(doc) ? doc : doc.blocks).map(function (b) {
      return { type: b.type, text: String(b.text || '').replace(/[\r\n]+/g, ' ').trim() };
    }).filter(function (b) { return b.type === 'cue' || b.text; });
    var out = [];
    function sep() { if (out.length && out[out.length - 1] !== '') { out.push(''); } }
    function speechFollows(i) {
      var j = i + 1;
      while (j < blocks.length && blocks[j].type === 'cue') { j++; }
      return j < blocks.length && isSpeech(blocks[j].type);
    }
    function same(c, b) { return c.type === b.type && c.text === b.text; }
    function solo(b) {
      if (b.type === 'cue') { return cueLine(b.text); }
      var ctx = { inDialogue: false, wasBlank: true, nextNonblank: false };
      if (same(classify(b.text, ctx), b)) { return b.text; }
      if (MARK[b.type]) {
        var m = MARK[b.type] + b.text;
        if (same(classify(m, ctx), b)) { return m; }
      }
      return b.text; /* no Fountain marker can force this type here */
    }
    function inGroup(b) {
      if (b.type === 'cue') { return cueLine(b.text); }
      if (b.type === 'parenthetical' && !(b.text.charAt(0) === '(' && b.text.slice(-1) === ')')) {
        return '(' + b.text.replace(/^\(|\)$/g, '') + ')';
      }
      return b.text;
    }
    if (front.trim()) { out = front.split('\n'); }
    var i = 0;
    while (i < blocks.length) {
      var b = blocks[i];
      sep();
      if (b.type === 'character' && speechFollows(i)) {
        var ctx = { inDialogue: false, wasBlank: true, nextNonblank: true };
        out.push(same(classify(b.text, ctx), b) ? b.text : '@' + b.text);
        i++;
        while (i < blocks.length && (isSpeech(blocks[i].type) || (blocks[i].type === 'cue' && speechFollows(i)))) {
          out.push(inGroup(blocks[i]));
          i++;
        }
        continue;
      }
      out.push(solo(b));
      i++;
    }
    return out.length ? out.join('\n') + '\n' : '';
  }

  /* While typing: the type a block should take (only for blocks whose type was not forced). */
  function inferType(text, type) {
    var t = String(text || '').trim();
    switch (type) {
      case 'action':
        if (isScene(t)) { return 'scene'; }
        if (isTransition(t)) { return 'transition'; }
        return 'action';
      case 'scene': return isScene(t) || !t ? 'scene' : 'action';
      case 'transition': return isTransition(t) || !t ? 'transition' : 'action';
      case 'dialogue': return t.charAt(0) === '(' ? 'parenthetical' : 'dialogue';
      case 'parenthetical': return !t || t.charAt(0) === '(' ? 'parenthetical' : 'dialogue';
      default: return type;
    }
  }

  function looksLikeCharacter(t) {
    return t.length > 0 && t.length <= 50 && !hasLower(t) && hasUpper(t) && !isScene(t) &&
      !isTransition(t) && !/[.!?:,;-]$/.test(t) && '!>.@[='.indexOf(t.charAt(0)) < 0;
  }

  var NEXT = {
    scene: 'action', action: 'action', character: 'dialogue', dialogue: 'action',
    parenthetical: 'dialogue', transition: 'scene', cue: 'action'
  };

  /* Enter: `type` is what the current block becomes, `next` the new block's type
   * (null: do not split, e.g. Enter on an empty dialogue line drops back to action). */
  function onEnter(type, text) {
    var t = String(text || '').trim();
    if (!t && (type === 'dialogue' || type === 'parenthetical' || type === 'character')) {
      return { type: 'action', next: null };
    }
    if (type === 'action' && looksLikeCharacter(t)) { return { type: 'character', next: 'dialogue' }; }
    return { type: type, next: NEXT[type] || 'action' };
  }

  function cycleType(type, dir) {
    var i = TYPES.indexOf(type);
    if (i < 0) { return type; }
    return TYPES[(i + (dir < 0 ? TYPES.length - 1 : 1)) % TYPES.length];
  }

  /* A bit's "Add cue": a `[[CUE: ]]` line of its own at `at` in `text`, with the caret
   * between the space and `]]`. -> { text, caret } */
  var CUE_OPEN = '[[CUE: ';
  function addCue(text, at) {
    text = String(text || '');
    at = Math.max(0, Math.min(Number(at) || 0, text.length));
    var before = text.slice(0, at), after = text.slice(at);
    var pre = before && before.slice(-1) !== '\n' ? '\n' : '';
    var post = after && after.charAt(0) !== '\n' ? '\n' : '';
    return { text: before + pre + CUE_OPEN + ']]' + post + after, caret: before.length + pre.length + CUE_OPEN.length };
  }

  /* A value that is expensive to read (the whole script). touch() on every change is O(1);
   * get() recomputes only if touched since the last get(). rev() goes up on each touch, so
   * "has anything changed since I sent that?" is a number comparison. */
  function lazy(compute) {
    var rev = 0, at = -1, value;
    return {
      touch: function () { rev++; },
      rev: function () { return rev; },
      get: function () {
        if (at !== rev) { value = compute(); at = rev; }
        return value;
      }
    };
  }

  /* Wraps fn so that many calls before `schedule`'s callback run it once. */
  function coalesce(schedule, fn) {
    var waiting = false;
    function f() {
      if (waiting) { return; }
      waiting = true;
      schedule(function () { waiting = false; fn(); });
    }
    f.now = function () { fn(); };
    return f;
  }

  /* Browsers refuse a keepalive request whose body is over 64 KiB (counted in bytes). */
  function fitsKeepalive(json) {
    var s = String(json), n = 0;
    for (var i = 0; i < s.length; i++) {
      var c = s.charCodeAt(i);
      if (c < 0x80) { n += 1; } else if (c < 0x800) { n += 2; }
      else if (c >= 0xd800 && c < 0xdc00) { n += 4; i++; } else { n += 3; }
    }
    return n <= 60000; /* headroom under 65536 */
  }

  var Editor = {
    TYPES: TYPES, CLASS: CLASS,
    parse: parse, serialize: serialize, classify: classify,
    inferType: inferType, onEnter: onEnter, cycleType: cycleType, cleanCue: cleanCue,
    addCue: addCue, lazy: lazy, coalesce: coalesce, fitsKeepalive: fitsKeepalive
  };

  if (typeof module === 'object' && module.exports) { module.exports = Editor; }
  if (typeof document === 'undefined') { return; }
  window.CIAEditor = Editor;

  /* ================================================================ print page */

  document.addEventListener('DOMContentLoaded', function () {
    var body = document.body;
    if (!body || !body.classList.contains('print-doc')) { return; }
    var btn = document.querySelector('[data-print]');
    if (btn) { btn.addEventListener('click', function () { window.print(); }); }
    if (body.hasAttribute('data-autoprint')) { window.setTimeout(function () { window.print(); }, 50); }
  });

  /* ================================================================ modal editor */

  var URL_RE = /^\/sketch\/scripts\/(\d+)\/modal$/;
  var LABEL = {
    scene: 'Scene', action: 'Action', character: 'Character', dialogue: 'Dialogue',
    parenthetical: 'Parenthetical', transition: 'Transition', cue: 'Cue'
  };
  var COLS = { legs: 'Legs', drafts: 'Drafts hell', ready: 'Ready' };

  /* Theme tags (docs/THEMING.md). Local because the print page loads this file without core.js. */
  function ui(e, name, kind, variant) {
    e.setAttribute('data-ui', name);
    e.setAttribute('data-ui-kind', kind);
    if (variant) { e.setAttribute('data-variant', variant); }
    return e;
  }
  function flag(e, token, on) {
    var list = (e.getAttribute('data-state') || '').split(' ').filter(Boolean);
    var i = list.indexOf(token);
    if (on && i < 0) { list.push(token); }
    if (!on && i >= 0) { list.splice(i, 1); }
    if (list.length) { e.setAttribute('data-state', list.join(' ')); } else { e.removeAttribute('data-state'); }
  }
  /* A line carries class, data-type and its three theme tags (data-forced makes it 6). */
  var LINE_ATTRS = 5;

  function storeKey(id) { return 'cia-script-' + id; }
  function storage() { try { return window.sessionStorage; } catch (e) { return null; } }

  document.addEventListener('cia:modal-opened', function (e) {
    var url = e.detail && e.detail.url;
    if (!URL_RE.test(url || '')) { return; }
    var root = e.detail.dialog.querySelector('#script-editor');
    if (root) { init(root, e.detail.dialog); }
  });

  function init(root, dialog) {
    var id = root.dataset.id;
    var version = Number(root.dataset.version);
    var col = root.dataset.col;
    var titleEl = root.querySelector('#ed-title');
    var meta = root.querySelector('[data-ed-meta]');
    var banner = root.querySelector('[data-ed-banner]');
    var conflict = false;
    var unsaved = false;    /* a change the server has not taken yet */
    var inflight = null;    /* the save request being sent, so two never race on one base_version */

    /* The text is read from the page only when a save or a stash needs it: a change just
     * touches this (rev goes up), and the body is serialised on the next get(). */
    var text = lazy(function () { return view.body(); });

    /* ------------------------------------------------ change handling + saving */

    function changed(noRecord, kind) {
      text.touch();
      unsaved = true;
      if (!noRecord) { view.record(kind || 'edit'); }
      if (!conflict) { autosave(); }
    }

    function stash() {
      var s = storage();
      if (!s || !unsaved) { return; }
      try { s.setItem(storeKey(id), JSON.stringify({ base_version: version, title: titleEl.value.trim(), body: text.get() })); } catch (e) { /* full */ }
    }

    function unstash() { var s = storage(); if (s) { try { s.removeItem(storeKey(id)); } catch (e) { /* ignore */ } } }

    function showBanner(text, reload) {
      banner.hidden = false;
      banner.querySelector('[data-ed-banner-text]').textContent = text;
      banner.querySelector('[data-ed-reload]').hidden = !reload;
    }

    function setStatusLater(text) {
      window.setTimeout(function () {
        var el = root.querySelector('[data-save-status]');
        if (el) {
          el.textContent = text;
          ['saved', 'saving'].forEach(function (k) { CIA.state(el, k, false); });
          CIA.state(el, 'error', true);
        }
      }, 0);
    }

    /* One PUT. `keepalive` (page hiding) lets it finish after the page is gone; it never
     * throws and is skipped when the body is too big, since the text is stashed anyway. */
    async function send(keepalive) {
      var sentRev = text.rev();
      var title = titleEl.value.trim();
      var payload = { body: text.get(), base_version: version };
      if (title) { payload.title = title; }
      var json = JSON.stringify(payload);
      if (keepalive && !fitsKeepalive(json)) { return; }
      var res;
      try {
        res = await fetch(CIA.url('/api/scripts/' + id), {
          method: 'PUT',
          credentials: 'same-origin',
          headers: { 'X-CIA': '1', 'Accept': 'application/json', 'Content-Type': 'application/json' },
          body: json,
          keepalive: !!keepalive
        });
      } catch (err) {
        stash();
        throw err;
      }
      var data = null;
      try { data = await res.json(); } catch (e) { data = null; }
      if (res.status === 409) {
        conflict = true;
        stash();
        showBanner((data && data.error) || 'This script changed in another tab — reload', true);
        setStatusLater('Not saved');
        return;
      }
      if (res.status === 422 || res.status === 400) {
        showBanner((data && data.error) || 'Could not save this text.', false);
        setStatusLater('Not saved');
        return;
      }
      if (!res.ok) {
        stash();
        throw new Error((data && data.error) || 'Could not save');
      }
      version = data.version;
      root.dataset.version = String(version);
      meta.textContent = (COLS[col] || 'Script') + ' · edited on ' + data.days + (data.days === 1 ? ' day' : ' days') + ' · ' + data.pages + (data.pages === 1 ? ' page' : ' pages');
      if (!conflict) { banner.hidden = true; }
      if (text.rev() === sentRev) { unsaved = false; unstash(); } else { stash(); }
    }

    async function save() {
      if (inflight) { try { await inflight; } catch (e) { /* its own caller reports it */ } }
      if (conflict || !unsaved) { return; } /* nothing new since the last save */
      var p = send(false);
      inflight = p;
      try { await p; } finally { if (inflight === p) { inflight = null; } }
    }

    /* The page is going away or hidden (phones may never fire beforeunload): keep the text
     * in sessionStorage and send it now with keepalive. It goes out with the current
     * base_version, so a stale one gets a 409 and overwrites nothing; on success `version`
     * moves on, so the next save is not falsely stale. If a save is already in flight, that
     * one is left to finish and only the stash is made. */
    function leaving() {
      if (!unsaved) { return; }
      stash();
      if (conflict || inflight) { return; }
      var p = send(true);
      inflight = p;
      p.catch(function () { /* stashed; the page may be gone */ }).then(function () { if (inflight === p) { inflight = null; } });
    }
    function onHide() { if (document.visibilityState === 'hidden') { leaving(); } }

    var autosave = CIA.autosave(save, 2000);

    /* How the text is read from and written to the DOM: a script's typed blocks on a
     * Courier page, or a bit's plain textarea. Saving, stashing, the banner, full screen
     * and the footer below are the same for both. */
    var view = root.dataset.form === 'bit' ? bitView() : scriptView();

    /* ================================================ a script: typed blocks */

    function scriptView() {
      var cueMax = Number(root.dataset.cueMax) || 255;
      var page = root.querySelector('[data-ed-page]');
      var addBtn = root.querySelector('[data-ed-addcue]');
      var chip = root.querySelector('[data-ed-chip]');
      var desk = root.querySelector('.ed-desk');
      /* a touch screen cannot drag the chip, but tapping it adds a cue below the current line */
      if (window.matchMedia && window.matchMedia('(pointer: coarse)').matches) {
        chip.textContent = 'Cue: tap to add';
        chip.title = 'Tap to add a cue below the current line';
      }
      var typeBtns = Array.prototype.slice.call(root.querySelectorAll('.ed-types button[data-type]'));
      var doc = parse(root.querySelector('[data-ed-src]').value);
      var front = doc.front;
      var current = null;     /* the block the caret was last in */
      var saved = null;       /* { block index, offset } kept while focus is outside the page */

      /* ------------------------------------------------ DOM <-> blocks */

      function blockEl(b) {
        if (b.type === 'cue') { return cueEl(b.text); }
        var p = ui(document.createElement('p'), 'script-line', 'shared');
        setType(p, TYPES.indexOf(b.type) >= 0 ? b.type : 'action');
        if (b.forced) { p.dataset.forced = '1'; }
        if (b.text) { p.textContent = b.text; } else { p.appendChild(document.createElement('br')); }
        return p;
      }

      function cueEl(text) {
        var p = ui(document.createElement('p'), 'script-line', 'shared', 'cue');
        p.className = 'cue ed-cue';
        p.dataset.type = 'cue';
        p.contentEditable = 'false';
        var handle = ui(document.createElement('b'), 'script-cue-label', 'shared');
        handle.draggable = true;
        handle.title = 'Drag to move this cue. Alt+Up or Alt+Down in the box also moves it.';
        handle.textContent = 'Cue';
        var input = ui(document.createElement('input'), 'cue-input', 'unique');
        input.className = 'ed-cue-text';
        input.maxLength = cueMax;
        input.value = text || '';
        input.placeholder = 'Describe the cue';
        var del = ui(document.createElement('button'), 'cue-delete', 'unique');
        del.type = 'button';
        del.className = 'ed-cue-del';
        del.textContent = '×';
        p.append(handle, input, del);
        return p;
      }

      function setType(el, type) {
        el.dataset.type = type;
        el.className = CLASS[type];
        el.setAttribute('data-variant', type);
      }

      function blocks() { return Array.prototype.slice.call(page.children); }

      function read() {
        return blocks().map(function (el) {
          if (el.dataset.type === 'cue') {
            var inp = el.querySelector('input');
            return { type: 'cue', text: inp ? inp.value : '' };
          }
          var b = { type: el.dataset.type || 'action', text: el.textContent.replace(/ /g, ' ') };
          if (el.dataset.forced) { b.forced = true; }
          return b;
        });
      }

      function renumber() {
        var n = 0;
        page.querySelectorAll(':scope > .ed-cue').forEach(function (el) {
          n++;
          el.querySelector('b').textContent = 'Cue ' + n;
          el.querySelector('input').setAttribute('aria-label', 'Cue ' + n + ' description');
          el.querySelector('.ed-cue-del').setAttribute('aria-label', 'Delete cue ' + n);
        });
      }

      function renderAll(list) {
        if (!list.length) { list = [{ type: 'action', text: '' }]; }
        page.replaceChildren.apply(page, list.map(blockEl));
        renumber();
      }

      /* Keep the page a flat list of typed blocks after native editing. */
      function normalize() {
        var caret = getCaret();
        var changed = false;
        Array.prototype.slice.call(page.childNodes).forEach(function (n) {
          if (n.nodeType === 3) {
            if (n.textContent.trim()) {
              var p = blockEl({ type: 'action', text: n.textContent });
              page.replaceChild(p, n);
            } else { page.removeChild(n); }
            changed = true;
            return;
          }
          if (n.nodeType !== 1) { page.removeChild(n); return; }
          if (n.dataset.type === 'cue') {
            if (!n.querySelector('input')) { page.replaceChild(cueEl(n.textContent), n); changed = true; }
            return;
          }
          var type = TYPES.indexOf(n.dataset.type) >= 0 ? n.dataset.type : 'action';
          if (n.tagName !== 'P' || n.className !== CLASS[type] || n.querySelector('*:not(br)') || n.getAttribute('data-ui') !== 'script-line' || n.getAttribute('data-variant') !== type || n.attributes.length > (n.dataset.forced ? LINE_ATTRS + 1 : LINE_ATTRS)) {
            var q = blockEl({ type: type, text: n.textContent, forced: !!n.dataset.forced });
            page.replaceChild(q, n);
            changed = true;
          } else if (n.textContent && n.querySelector('br')) {
            n.querySelectorAll('br').forEach(function (br) { br.remove(); });
          } else if (!n.textContent && !n.querySelector('br')) {
            n.appendChild(document.createElement('br'));
          }
        });
        if (!page.children.length) { renderAll([]); changed = true; }
        if (changed && caret) { setCaret(caret.index, caret.offset); }
      }

      /* ------------------------------------------------ caret */

      function blockOf(node) {
        while (node && node.parentNode !== page) { node = node.parentNode; }
        return node && node.parentNode === page ? node : null;
      }

      function getCaret() {
        var sel = window.getSelection();
        if (!sel.rangeCount || !page.contains(sel.anchorNode)) { return null; }
        var r = sel.getRangeAt(0);
        var el = blockOf(r.startContainer);
        if (!el || el.dataset.type === 'cue') { return null; }
        var pre = document.createRange();
        pre.selectNodeContents(el);
        pre.setEnd(r.startContainer, r.startOffset);
        return { el: el, index: blocks().indexOf(el), offset: pre.toString().length, collapsed: r.collapsed };
      }

      function setCaret(index, offset) {
        var el = blocks()[Math.max(0, Math.min(index, page.children.length - 1))];
        if (!el) { return; }
        if (el.dataset.type === 'cue') { el.querySelector('input').focus(); return; }
        if (document.activeElement !== page) { page.focus({ preventScroll: true }); }
        var r = document.createRange();
        var walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
        var left = offset, t, placed = false;
        while ((t = walker.nextNode())) {
          if (left <= t.length) { r.setStart(t, left); placed = true; break; }
          left -= t.length;
        }
        if (!placed) { r.selectNodeContents(el); r.collapse(offset > 0 ? false : true); }
        r.collapse(true);
        var sel = window.getSelection();
        sel.removeAllRanges();
        sel.addRange(r);
        current = el;
        showType();
      }

      /* ------------------------------------------------ history (undo / redo) */

      var history = [], hpos = -1, lastKind = null, lastAt = 0;

      function snapshot() {
        var c = getCaret();
        return { blocks: read(), caret: c ? { index: c.index, offset: c.offset } : null };
      }

      function record(kind) {
        var now = Date.now();
        var snap = snapshot();
        if (kind === 'type' && lastKind === 'type' && now - lastAt < 1000 && hpos === history.length - 1 && hpos > 0) {
          history[hpos] = snap;
        } else {
          history = history.slice(0, hpos + 1);
          history.push(snap);
          if (history.length > 200) { history.shift(); }
          hpos = history.length - 1;
        }
        lastKind = kind;
        lastAt = now;
      }

      function restore(pos) {
        if (pos < 0 || pos >= history.length) { return; }
        hpos = pos;
        lastKind = null;
        var s = history[pos];
        renderAll(s.blocks);
        if (s.caret) { setCaret(s.caret.index, s.caret.offset); } else { page.focus(); }
        changed(true);
      }

      /* ------------------------------------------------ type row */

      function showType() {
        var t = current && current.parentNode === page ? current.dataset.type : null;
        typeBtns.forEach(function (b) { b.setAttribute('aria-pressed', String(b.dataset.type === t)); });
        placeAddButton();
      }

      function retype(el, type, forced) {
        if (!el || el.dataset.type === 'cue' || el.dataset.type === type && !forced) { return; }
        setType(el, type);
        if (forced) { el.dataset.forced = '1'; } else { delete el.dataset.forced; }
      }

      typeBtns.forEach(function (b) {
        b.addEventListener('mousedown', function (e) { e.preventDefault(); }); /* keep the caret */
        b.addEventListener('click', function () {
          var c = getCaret() || saved;
          var el = c ? blocks()[c.index] : current;
          if (!el) { return; }
          retype(el, b.dataset.type, true);
          if (c) { setCaret(c.index, c.offset); } else { page.focus(); }
          changed(false, 'retype');
        });
      });

      /* ------------------------------------------------ editing keys */

      function insertTextAtCaret(text) {
        var sel = window.getSelection();
        if (!sel.rangeCount) { return; }
        var r = sel.getRangeAt(0);
        r.deleteContents();
        var node = document.createTextNode(text);
        r.insertNode(node);
        r.setStartAfter(node);
        r.collapse(true);
        sel.removeAllRanges();
        sel.addRange(r);
      }

      function deleteSelection() {
        var sel = window.getSelection();
        if (sel.rangeCount && !sel.getRangeAt(0).collapsed) {
          sel.getRangeAt(0).deleteContents();
          normalize();
        }
      }

      function splitAt(c) {
        var text = c.el.textContent, type = c.el.dataset.type;
        var dec = onEnter(type, text);
        if (dec.next === null) {
          retype(c.el, dec.type, false);
          setCaret(c.index, 0);
          return;
        }
        var list = read();
        var cur = list[c.index];
        if (c.offset >= text.length) {
          /* at the end: the natural next type */
          if (dec.type !== type) { cur.type = dec.type; cur.forced = false; }
          list.splice(c.index + 1, 0, { type: dec.next, text: '' });
        } else if (c.offset === 0) {
          /* at the start: open an empty line above */
          list.splice(c.index, 0, { type: 'action', text: '' });
        } else {
          list.splice(c.index + 1, 0, { type: type, text: text.slice(c.offset), forced: cur.forced });
          cur.text = text.slice(0, c.offset);
        }
        renderAll(list);
        setCaret(c.index + 1, 0);
      }

      function merge(index) {
        /* joins block `index` onto block `index - 1` */
        var list = read();
        var prev = list[index - 1], cur = list[index];
        if (!prev || !cur || prev.type === 'cue' || cur.type === 'cue') { return false; }
        var at = prev.text.length;
        prev.text += cur.text;
        list.splice(index, 1);
        renderAll(list);
        setCaret(index - 1, at);
        return true;
      }

      page.addEventListener('keydown', function (e) {
        if (e.target !== page) { return; }
        var mod = e.ctrlKey || e.metaKey;
        if (mod && !e.altKey && (e.key === 'z' || e.key === 'Z')) {
          e.preventDefault();
          restore(e.shiftKey ? hpos + 1 : hpos - 1);
          return;
        }
        if (mod && (e.key === 'y' || e.key === 'Y')) { e.preventDefault(); restore(hpos + 1); return; }
        if (mod && (e.key === 'b' || e.key === 'i' || e.key === 'u')) { e.preventDefault(); return; } /* no rich text */
        if (e.key === 'Escape') {
          e.preventDefault();
          if (root.classList.contains('fs')) { setFull(false); return; }
          rememberCaret();
          placeAddButton.now(); /* it must be shown before it can take focus */
          addBtn.focus();
          return;
        }
        var c = getCaret();
        if (e.key === 'Tab') {
          e.preventDefault();
          if (!c) { return; }
          retype(c.el, cycleType(c.el.dataset.type, e.shiftKey ? -1 : 1), true);
          showType();
          changed(false, 'retype');
          return;
        }
        if (e.key === 'Enter') {
          e.preventDefault();
          if (e.isComposing) { return; }
          deleteSelection();
          c = getCaret();
          if (!c) { return; }
          splitAt(c);
          changed(false, 'split');
          return;
        }
        if (!c || !c.collapsed) { return; }
        if (e.key === 'Backspace' && c.offset === 0) {
          e.preventDefault();
          var prev = c.el.previousElementSibling;
          if (!prev) { return; }
          if (prev.dataset.type === 'cue') { prev.querySelector('input').focus(); return; }
          if (merge(c.index)) { changed(false, 'merge'); }
          return;
        }
        if (e.key === 'Delete' && c.offset === c.el.textContent.length) {
          e.preventDefault();
          var next = c.el.nextElementSibling;
          if (next && next.dataset.type !== 'cue' && merge(c.index + 1)) { changed(false, 'merge'); }
        }
      });

      page.addEventListener('beforeinput', function (e) {
        if (e.inputType === 'historyUndo') { e.preventDefault(); restore(hpos - 1); return; }
        if (e.inputType === 'historyRedo') { e.preventDefault(); restore(hpos + 1); return; }
        if (e.inputType === 'insertParagraph' || e.inputType === 'insertLineBreak') { e.preventDefault(); }
        if (/^format/.test(e.inputType)) { e.preventDefault(); }
      });

      page.addEventListener('input', function (e) {
        if (e.target !== page) { return; } /* cue boxes handle their own input */
        normalize();
        var c = getCaret();
        if (c && !c.el.dataset.forced) {
          var t = inferType(c.el.textContent, c.el.dataset.type);
          if (t !== c.el.dataset.type) { retype(c.el, t, false); }
        }
        current = c ? c.el : current;
        showType();
        changed(false, 'type');
      });

      page.addEventListener('paste', function (e) {
        e.preventDefault();
        var text = (e.clipboardData && e.clipboardData.getData('text/plain')) || '';
        if (!text) { return; }
        deleteSelection();
        var c = getCaret();
        if (!c) { return; }
        if (!/[\r\n]/.test(text)) {
          insertTextAtCaret(text);
          normalize();
          changed(false, 'paste');
          return;
        }
        var pasted = parse(text).blocks;
        if (!pasted.length) { return; }
        var list = read();
        var cur = list[c.index];
        var before = cur.text.slice(0, c.offset), after = cur.text.slice(c.offset);
        var add = [];
        if (before) { add.push({ type: cur.type, text: before, forced: cur.forced }); }
        add = add.concat(pasted);
        var caretAt = c.index + add.length - 1;
        var caretOff = add[add.length - 1].type === 'cue' ? 0 : add[add.length - 1].text.length;
        if (after) { add.push({ type: cur.type, text: after, forced: cur.forced }); }
        list.splice.apply(list, [c.index, 1].concat(add));
        renderAll(list);
        setCaret(caretAt, caretOff);
        changed(false, 'paste');
      });

      page.addEventListener('drop', function (e) {
        if (!dragging) { e.preventDefault(); } /* only cues may be dropped */
      });

      function rememberCaret() {
        var c = getCaret();
        if (c) { saved = { index: c.index, offset: c.offset }; current = c.el; }
      }

      function onSelection() {
        if (!root.isConnected) { return; }
        var c = getCaret();
        if (c) { current = c.el; saved = { index: c.index, offset: c.offset }; showType(); }
      }
      document.addEventListener('selectionchange', onSelection);

      page.addEventListener('blur', rememberCaret);

      /* ------------------------------------------------ cues */

      function insertCue(at, text) {
        var el = cueEl(text || '');
        page.insertBefore(el, blocks()[at] || null);
        renumber();
        el.querySelector('input').focus();
        changed(false, 'cue');
        return el;
      }

      function currentIndex() {
        if (current && current.parentNode === page) { return blocks().indexOf(current); }
        return saved ? saved.index : page.children.length - 1;
      }

      function placeAddButtonNow() {
        if (!root.isConnected) { return; }
        var el = current && current.parentNode === page ? current : null;
        if (!el) { addBtn.hidden = true; return; }
        addBtn.hidden = false;
        var d = desk.getBoundingClientRect(), r = el.getBoundingClientRect();
        addBtn.style.top = (r.bottom - d.top + desk.scrollTop) + 'px';
      }
      /* two layout reads: at most once per frame however many selection changes and keys. */
      var placeAddButton = coalesce(window.requestAnimationFrame.bind(window), placeAddButtonNow);

      addBtn.addEventListener('mousedown', function (e) { e.preventDefault(); });
      addBtn.addEventListener('click', function () { insertCue(currentIndex() + 1); });

      chip.addEventListener('click', function () { insertCue(currentIndex() + 1); });
      chip.addEventListener('keydown', function (e) {
        if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); insertCue(currentIndex() + 1); }
      });

      page.addEventListener('input', function (e) {
        if (e.target.matches && e.target.matches('.ed-cue-text')) { changed(false, 'type'); }
      });

      page.addEventListener('click', function (e) {
        var del = e.target.closest('.ed-cue-del');
        if (!del) { return; }
        var el = del.closest('.ed-cue');
        var i = blocks().indexOf(el);
        el.remove();
        renumber();
        if (!page.children.length) { renderAll([]); }
        setCaret(Math.max(0, i - 1), 0);
        changed(false, 'cue');
      });

      page.addEventListener('keydown', function (e) {
        if (!e.target.matches || !e.target.matches('.ed-cue-text')) { return; }
        var el = e.target.closest('.ed-cue');
        if (e.altKey && (e.key === 'ArrowUp' || e.key === 'ArrowDown')) {
          e.preventDefault();
          if (e.key === 'ArrowUp' && el.previousElementSibling) { page.insertBefore(el, el.previousElementSibling); }
          if (e.key === 'ArrowDown' && el.nextElementSibling) { page.insertBefore(el.nextElementSibling, el); }
          renumber();
          e.target.focus();
          changed(false, 'cue');
          return;
        }
        if (e.key === 'Enter' || e.key === 'Escape') {
          e.preventDefault();
          e.stopPropagation();
          var i = blocks().indexOf(el);
          if (!el.nextElementSibling) { page.appendChild(blockEl({ type: 'action', text: '' })); }
          setCaret(e.key === 'Enter' ? i + 1 : Math.max(0, i - 1), 0);
        }
      });

      /* drag and drop (mouse); touch and keyboard use "Add cue here" */
      var dragging = null, dropAt = -1;
      var marker = ui(document.createElement('div'), 'cue-drop-marker', 'unique');
      marker.className = 'ed-drop';
      marker.hidden = true;
      desk.appendChild(marker);

      chip.addEventListener('dragstart', function (e) {
        dragging = { cue: null };
        e.dataTransfer.effectAllowed = 'copyMove';
        e.dataTransfer.setData('text/plain', '');
      });
      page.addEventListener('dragstart', function (e) {
        var h = e.target.closest && e.target.closest('.ed-cue > b');
        if (!h) { return; }
        dragging = { cue: h.parentNode };
        h.parentNode.classList.add('dragging');
        flag(h.parentNode, 'dragging', true);
        e.dataTransfer.effectAllowed = 'move';
        e.dataTransfer.setData('text/plain', '');
      });

      function gapAt(y) {
        var list = blocks(), i;
        for (i = 0; i < list.length; i++) {
          var r = list[i].getBoundingClientRect();
          if (y < r.top + r.height / 2) { return i; }
        }
        return list.length;
      }

      function showMarker(gap) {
        var list = blocks(), d = desk.getBoundingClientRect(), y;
        if (!list.length) { y = page.getBoundingClientRect().top + 8; }
        else if (gap < list.length) { y = list[gap].getBoundingClientRect().top - 6; }
        else { y = list[list.length - 1].getBoundingClientRect().bottom + 6; }
        marker.style.top = (y - d.top + desk.scrollTop) + 'px';
        marker.hidden = false;
      }

      desk.addEventListener('dragover', function (e) {
        if (!dragging) { return; }
        e.preventDefault();
        e.dataTransfer.dropEffect = dragging.cue ? 'move' : 'copy';
        dropAt = gapAt(e.clientY);
        showMarker(dropAt);
      });
      desk.addEventListener('dragleave', function (e) {
        if (!desk.contains(e.relatedTarget)) { marker.hidden = true; }
      });
      desk.addEventListener('drop', function (e) {
        if (!dragging) { return; }
        e.preventDefault();
        var d = dragging;
        dragging = null;
        marker.hidden = true;
        var at = gapAt(e.clientY);
        if (d.cue) {
          d.cue.classList.remove('dragging');
          flag(d.cue, 'dragging', false);
          page.insertBefore(d.cue, blocks()[at] || null);
          renumber();
          d.cue.querySelector('input').focus();
          changed(false, 'cue');
        } else {
          insertCue(at);
        }
      });
      function onDragEnd() {
        if (dragging && dragging.cue) { dragging.cue.classList.remove('dragging'); flag(dragging.cue, 'dragging', false); }
        dragging = null;
        marker.hidden = true;
      }
      document.addEventListener('dragend', onDragEnd);

      return {
        body: function () { return serialize({ front: front, blocks: read() }); },
        record: record,
        start: function () { renderAll(doc.blocks); },
        load: function (src) { var k = parse(src); front = k.front; renderAll(k.blocks); },
        focusStart: function () { setCaret(0, 0); },
        focusEnd: function () {
          var last = page.lastElementChild;
          setCaret(blocks().indexOf(last), last.dataset.type === 'cue' ? 0 : last.textContent.length);
        },
        /* runs fn (full screen on or off) and puts the caret back where it was */
        keepCaret: function (fn) {
          var c = getCaret() || saved;
          var focusCue = document.activeElement && document.activeElement.matches('.ed-cue-text') ? document.activeElement : null;
          fn();
          if (focusCue) { focusCue.focus(); }
          else if (c) { setCaret(c.index, c.offset); }
          else { page.focus(); }
          placeAddButton.now();
        },
        cleanup: function () {
          document.removeEventListener('selectionchange', onSelection);
          document.removeEventListener('dragend', onDragEnd);
        }
      };
    }

    /* ================================================ a bit: plain text */

    function bitView() {
      var ta = root.querySelector('[data-ed-text]');
      ta.addEventListener('input', function () { changed(); });
      root.querySelector('[data-ed-bitcue]').addEventListener('click', function () {
        var r = addCue(ta.value, ta.selectionStart);
        ta.value = r.text;
        ta.focus();
        ta.setSelectionRange(r.caret, r.caret);
        ta.dispatchEvent(new Event('input')); /* the counter and the autosave */
      });
      return {
        body: function () { return ta.value; },
        record: function () { /* the textarea keeps its own undo */ },
        start: function () { /* the text is already in the textarea */ },
        load: function (src) { ta.value = src; },
        focusStart: function () { ta.focus(); ta.setSelectionRange(0, 0); ta.scrollTop = 0; },
        focusEnd: function () {
          var n = ta.value.length;
          ta.focus();
          ta.setSelectionRange(n, n);
          ta.scrollTop = ta.scrollHeight;
        },
        keepCaret: function (fn) {
          var had = document.activeElement === ta;
          fn();
          if (had) { ta.focus(); }
        },
        cleanup: function () { /* nothing outside the modal to unhook */ }
      };
    }

    /* ------------------------------------------------ full screen */

    function setFull(on) {
      view.keepCaret(function () {
        root.classList.toggle('fs', on);
        dialog.classList.toggle('ed-fs', on);
        flag(root, 'fullscreen', on);
        flag(dialog, 'fullscreen', on);
      });
    }

    root.querySelector('[data-ed-fs]').addEventListener('click', function () { setFull(true); });
    root.querySelector('[data-ed-exit]').addEventListener('click', function () { setFull(false); });

    function onCancel(e) {
      if (!root.isConnected) { return; }
      if (root.classList.contains('fs')) { e.preventDefault(); setFull(false); }
    }
    dialog.addEventListener('cancel', onCancel);

    /* ------------------------------------------------ header + footer */

    titleEl.addEventListener('input', function () { changed(true); });
    titleEl.addEventListener('keydown', function (e) {
      if (e.key === 'Enter') { e.preventDefault(); view.focusStart(); }
    });

    root.querySelector('[data-ed-reload]').addEventListener('click', function () {
      CIA.openModal(dialog.dataset.url).catch(function (err) { showBanner(err.message, false); });
    });

    root.querySelectorAll('[data-ed-flush]').forEach(function (a) {
      a.addEventListener('click', function (e) {
        if (!autosave.pending()) { return; }
        e.preventDefault();
        var href = a.getAttribute('href'), dl = a.hasAttribute('download');
        var w = dl ? null : window.open('', '_blank');
        autosave.flush().then(function () {
          if (dl) { window.location.href = href; } else if (w) { w.location = href; } else { window.open(href, '_blank'); }
        });
      });
    });

    /* Script | Bit: save what is pending, switch the form, then reopen the modal in it. */
    root.querySelectorAll('[data-ed-form]').forEach(function (b) {
      b.addEventListener('click', function () {
        var on = b.dataset.edForm === 'bit';
        if (on === (root.dataset.form === 'bit')) { return; }
        Promise.resolve(autosave.pending() ? autosave.flush() : null).then(function () {
          if (conflict) { return null; } /* the banner already says to reload */
          if (unsaved || autosave.pending()) {
            showBanner('The text is not saved yet, so it stays a ' + (on ? 'script' : 'bit') + ' for now. Try again in a moment.', false);
            return null;
          }
          return CIA.api('POST', '/api/scripts/' + id + '/bit', { on: on, base_version: version }).then(function () {
            unstash();
            return CIA.openModal(dialog.dataset.url);
          });
        }).catch(function (err) {
          showBanner(err.message, /another tab/.test(err.message));
          if (/another tab/.test(err.message)) { conflict = true; }
        });
      });
    });

    function onClosed(e) {
      var m = e.detail && URL_RE.exec(e.detail.url || '');
      if (!m || m[1] !== id || root.isConnected) { return; }
      document.removeEventListener('cia:modal-closed', onClosed);
      view.cleanup();
      window.removeEventListener('beforeunload', onUnload);
      window.removeEventListener('pagehide', leaving);
      document.removeEventListener('visibilitychange', onHide);
      dialog.removeEventListener('cancel', onCancel);
      dialog.classList.remove('ed-fs');
      flag(dialog, 'fullscreen', false);
      if (autosave.pending()) { stash(); autosave.flush(); }
    }
    function onUnload() { stash(); }
    document.addEventListener('cia:modal-closed', onClosed);
    window.addEventListener('beforeunload', onUnload);
    window.addEventListener('pagehide', leaving);
    document.addEventListener('visibilitychange', onHide);

    /* ------------------------------------------------ start */

    var s = storage(), kept = null;
    try { kept = s && JSON.parse(s.getItem(storeKey(id)) || 'null'); } catch (err) { kept = null; }
    view.start();
    view.record('init');
    if (kept && kept.base_version === version && typeof kept.body === 'string') {
      view.load(kept.body);
      if (kept.title) { titleEl.value = kept.title; }
      showBanner('Restored text that had not been saved yet. Saving it now.', false);
      changed(false, 'restore');
    } else if (kept) {
      unstash();
    }
    view.focusEnd();
    if (dialog.dataset.url) { dialog.setAttribute('aria-label', (root.dataset.form === 'bit' ? 'Bit' : 'Script') + ' editor: ' + titleEl.value); }
  }
})();
