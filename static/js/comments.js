/* Cowriter comments (guest page) and the owner's comment actions. */
(function () {
  'use strict';

  function $(id) { return document.getElementById(id); }
  var ui = CIA.ui;
  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) { n.className = cls; }
    if (text) { n.textContent = text; }
    return n;
  }

  /* ---------------------------------------------------------------- owner */
  var oc = $('oc-root');
  if (oc) {
    /* Each session shows its snapshot with every comment's range highlighted. */
    var marks = function (scope) {
      Array.prototype.forEach.call(scope.querySelectorAll('[data-snapshot]'), function (snap) {
        var rows = snap.closest('details').querySelectorAll('[data-start]');
        Array.prototype.forEach.call(rows, function (row) {
          highlightIn(snap, { id: row.dataset.id, start: Number(row.dataset.start), end: Number(row.dataset.end) });
        });
      });
    };
    marks(document);
    /* older sessions arrive through Show more */
    document.addEventListener('cia:more-loaded', function (e) { e.detail.added.forEach(marks); });
    document.addEventListener('click', function (e) {
      var b = e.target.closest('[data-resolve], [data-delete]');
      if (!b) { return; }
      var row = b.closest('[data-id]');
      var id = row.dataset.id;
      var p = b.hasAttribute('data-resolve')
        ? window.CIA.api('POST', '/api/comments/' + id + '/resolve')
        : window.CIA.api('DELETE', '/api/comments/' + id);
      b.disabled = true;
      p.then(function () { window.location.reload(); })
        .catch(function (err) { b.disabled = false; var m = $('oc-msg'); m.textContent = err.message; m.hidden = false; });
    });
    return;
  }

  /* ---------------------------------------------------------------- cowriter */
  var root = $('cw-root');
  if (!root) { return; }
  var page = $('cw-page'), list = $('cw-list'), msg = $('cw-msg');
  var scriptId = Number(root.dataset.script);
  var key = 'cia-cowriter-' + root.dataset.code;
  var state = { name: '', comments: [] };
  var MAX_QUOTE = 1000;

  function load() {
    try {
      var raw = window.sessionStorage.getItem(key);
      if (raw) {
        var s = JSON.parse(raw);
        if (s && Array.isArray(s.comments)) { state = { name: String(s.name || ''), comments: s.comments }; }
      }
    } catch (e) { /* storage unavailable: start empty */ }
  }
  function save() {
    try {
      if (!state.comments.length && !state.name) { window.sessionStorage.removeItem(key); }
      else { window.sessionStorage.setItem(key, JSON.stringify(state)); }
    } catch (e) { /* ignore */ }
  }
  function nextId() {
    var m = 0;
    state.comments.forEach(function (c) { if (c.id > m) { m = c.id; } });
    return m + 1;
  }

  /* Wraps the text in [start, end) of the page's text content in <mark> elements. */
  function highlight(c) { highlightIn(page, c); }
  function highlightIn(root, c) {
    var walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    var pos = 0, jobs = [], n;
    while ((n = walker.nextNode())) {
      var len = n.data.length, a = Math.max(c.start, pos), b = Math.min(c.end, pos + len);
      if (a < b) { jobs.push([n, a - pos, b - pos]); }
      pos += len;
    }
    jobs.forEach(function (j) {
      var node = j[0], from = j[1], to = j[2];
      var mid = from > 0 ? node.splitText(from) : node;
      if (to - from < mid.data.length) { mid.splitText(to - from); }
      var mark = ui(document.createElement('mark'), 'script-mark', 'shared');
      mark.dataset.cid = String(c.id);
      mid.parentNode.replaceChild(mark, mid);
      mark.appendChild(mid);
    });
  }
  function unhighlight(id) {
    Array.prototype.slice.call(page.querySelectorAll('mark[data-cid="' + id + '"]')).forEach(function (m) {
      var p = m.parentNode;
      while (m.firstChild) { p.insertBefore(m.firstChild, m); }
      p.removeChild(m);
      p.normalize();
    });
  }

  function addRow(c) {
    var row = ui(el('div', 'cw'), 'comment-draft', 'unique'), input = ui(el('input', 'field'), 'field', 'shared'), del = ui(el('button', 'btn', 'Delete'), 'button', 'shared');
    input.maxLength = 1000;
    input.placeholder = 'Your comment';
    input.value = c.text || '';
    input.setAttribute('aria-label', 'Comment');
    del.type = 'button';
    input.addEventListener('input', function () { c.text = input.value; save(); });
    del.addEventListener('click', function () {
      state.comments = state.comments.filter(function (x) { return x !== c; });
      unhighlight(c.id);
      row.remove();
      msg.textContent = '';
      save();
      paintOther();
    });
    row.append(ui(el('q', '', c.quote), 'comment-quote', 'unique'), input, del);
    list.append(row);
    return input;
  }

  function paintOther() {
    var n = state.comments.filter(function (c) { return c.script_id !== scriptId; }).length;
    $('cw-other').textContent = n
      ? n + (n === 1 ? ' comment' : ' comments') + ' on other scripts will be sent with these.'
      : '';
  }

  function clearAll() {
    state.comments.forEach(function (c) { unhighlight(c.id); });
    state = { name: '', comments: [] };
    list.replaceChildren();
    $('cw-name').value = '';
    save();
    paintOther();
  }

  function offsetOf(range) {
    var pre = document.createRange();
    pre.selectNodeContents(page);
    pre.setEnd(range.startContainer, range.startOffset);
    return pre.toString().length;
  }

  /* On touch screens tapping the button can clear the selection before the click lands
     (the control is a bar fixed to the bottom of the screen), so the last selection made
     inside the script is remembered. */
  var lastRange = null, lostAt = 0;
  document.addEventListener('selectionchange', function () {
    var s = window.getSelection();
    if (s.rangeCount && !s.isCollapsed && page.contains(s.anchorNode) && page.contains(s.focusNode)) {
      lastRange = s.getRangeAt(0).cloneRange();
      lostAt = 0;
    } else if (lastRange && !lostAt) {
      lostAt = Date.now();
    }
  });

  $('cw-add').addEventListener('pointerdown', function (e) { e.preventDefault(); });
  $('cw-add').addEventListener('click', function () {
    var sel = window.getSelection();
    var live = sel.rangeCount && !sel.isCollapsed && page.contains(sel.anchorNode) && page.contains(sel.focusNode);
    if (!live && lastRange && !lastRange.collapsed && (!lostAt || Date.now() - lostAt < 2000) && page.contains(lastRange.commonAncestorContainer)) {
      sel.removeAllRanges();
      sel.addRange(lastRange);
    }
    if (!sel.rangeCount || sel.isCollapsed || !page.contains(sel.anchorNode) || !page.contains(sel.focusNode)) {
      msg.textContent = 'Select some text in the script first.';
      return;
    }
    var range = sel.getRangeAt(0);
    var start = offsetOf(range), end = start + range.toString().length;
    var quote = page.textContent.slice(start, end);
    if (!quote.trim()) { msg.textContent = 'Select some text in the script first.'; return; }
    if (quote.length > MAX_QUOTE) { msg.textContent = 'That selection is too long. Select at most ' + MAX_QUOTE + ' characters.'; return; }
    var c = { id: nextId(), script_id: scriptId, quote: quote, start: start, end: end, text: '' };
    state.comments.push(c);
    sel.removeAllRanges();
    lastRange = null;
    highlight(c);
    msg.textContent = '';
    save();
    paintOther();
    addRow(c).focus();
  });

  $('cw-name').addEventListener('input', function () { state.name = $('cw-name').value; save(); });

  $('cw-submit').addEventListener('click', function () {
    if (!state.comments.length) { msg.textContent = 'There are no comments to submit yet.'; return; }
    if (state.comments.some(function (c) { return !c.text.trim(); })) {
      msg.textContent = 'Every comment needs some text, or delete it.';
      return;
    }
    var btn = $('cw-submit');
    btn.disabled = true;
    window.CIA.api('POST', '/api/g/comments', {
      author: state.name.trim() || null,
      comments: state.comments.map(function (c) {
        return { script_id: c.script_id, quote: c.quote, start_offset: c.start, end_offset: c.end, text: c.text };
      })
    }).then(function () {
      clearAll();
      msg.textContent = '';
      $('cw-sent').hidden = false;
    }).catch(function (err) {
      msg.textContent = err.message;
    }).then(function () { btn.disabled = false; });
  });

  var pending = null;
  function ask(what, text) {
    pending = what;
    $('cw-confirm-text').textContent = text;
    $('cw-confirm').hidden = false;
    $('cw-yes').focus();
  }
  function closeAsk() { pending = null; $('cw-confirm').hidden = true; }
  $('cw-reset').addEventListener('click', function () {
    if (!state.comments.length && !state.name) { return; }
    ask('reset', 'Discard everything you have written and start over?');
  });
  $('cw-cancel').addEventListener('click', function () {
    if (!state.comments.length && !state.name) { window.location.href = window.CIA.url('/g'); return; }
    ask('cancel', 'Leave without sending? Your comments will be lost.');
  });
  $('cw-no').addEventListener('click', closeAsk);
  $('cw-yes').addEventListener('click', function () {
    var what = pending;
    closeAsk();
    clearAll();
    if (what === 'cancel') { window.location.href = window.CIA.url('/g'); }
    else { msg.textContent = 'Cleared. You can start again.'; $('cw-sent').hidden = true; }
  });

  load();
  $('cw-name').value = state.name;
  state.comments.filter(function (c) { return c.script_id === scriptId; }).forEach(function (c) {
    highlight(c);
    addRow(c);
  });
  paintOther();
})();
