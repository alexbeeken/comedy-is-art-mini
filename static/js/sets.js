/* Stand-up sets page. Uses window.CIA from core.js. */
(function () {
  'use strict';

  /* ---- Pure logic (also loaded by node tests). Mirrors src/features/sets/mod.rs so a local
     change shows what the server would render: 150 words a minute, rounded to the second. */
  var WPM = 150;
  function secondsFor(words) { return Math.floor((words * 60 + WPM / 2) / WPM); }
  function clock(secs) { var s = secs % 60; return Math.floor(secs / 60) + ':' + (s < 10 ? '0' : '') + s; }
  function retotal(set) {
    set.words = set.items.reduce(function (n, j) { return n + j.words; }, 0);
    set.seconds = secondsFor(set.words);
    set.time = clock(set.seconds);
    return set;
  }
  function idsOf(set) { return set.items.map(function (i) { return i.id; }); }
  /* ids after moving `id` one step (delta -1 up, +1 down); null at either end */
  function movedIds(ids, id, delta) {
    var at = ids.indexOf(id), to = at + delta;
    if (at === -1 || to < 0 || to >= ids.length) { return null; }
    var out = ids.slice();
    out.splice(to, 0, out.splice(at, 1)[0]);
    return out;
  }
  /* ids after dropping `id` onto `target` (takes target's place); null if nothing changes */
  function droppedIds(ids, id, target) {
    if (id === target || ids.indexOf(id) === -1 || ids.indexOf(target) === -1) { return null; }
    var out = ids.filter(function (i) { return i !== id; });
    out.splice(out.indexOf(target), 0, id);
    return out;
  }
  function findSet(data, id) {
    for (var i = 0; i < data.sets.length; i++) { if (data.sets[i].id === id) { return data.sets[i]; } }
    return null;
  }
  function orderItems(set, ids) {
    var by = {};
    set.items.forEach(function (j) { by[j.id] = j; });
    set.items = ids.map(function (i) { return by[i]; });
    return set;
  }
  function inAnySet(data, id) {
    return data.sets.some(function (s) { return s.items.some(function (j) { return j.id === id; }); });
  }
  /* Add a joke to a set's end; keeps the picker's `sets` lists and the backlog right. */
  function addJoke(data, setId, joke) {
    var set = findSet(data, setId);
    if (!set || set.items.some(function (j) { return j.id === joke.id; })) { return false; }
    var copy = {};
    Object.keys(joke).forEach(function (k) { if (k !== 'sets') { copy[k] = joke[k]; } });
    set.items.push(copy);
    retotal(set);
    data.jokes.forEach(function (j) {
      if (j.id === joke.id && j.sets.indexOf(setId) === -1) { j.sets.push(setId); }
    });
    data.backlog = data.backlog.filter(function (j) { return j.id !== joke.id; });
    return true;
  }
  /* Take a joke out of a set. Returns { index, orphan } (orphan: it is now in no set, so it
     belongs in the backlog, whose order only the server knows), or null if it was not there. */
  function removeJoke(data, setId, id) {
    var set = findSet(data, setId);
    if (!set) { return null; }
    var index = idsOf(set).indexOf(id);
    if (index === -1) { return null; }
    set.items.splice(index, 1);
    retotal(set);
    data.jokes.forEach(function (j) {
      if (j.id === id) { j.sets = j.sets.filter(function (s) { return s !== setId; }); }
    });
    return { index: index, orphan: !inAnySet(data, id) };
  }

  var SetsLogic = {
    secondsFor: secondsFor, clock: clock, retotal: retotal, idsOf: idsOf, movedIds: movedIds,
    droppedIds: droppedIds, orderItems: orderItems, addJoke: addJoke, removeJoke: removeJoke
  };
  if (typeof module === 'object' && module.exports) { module.exports = SetsLogic; }
  if (typeof document === 'undefined') { return; }

  var root = document.getElementById('sets');
  if (!root) { return; }
  var data = { sets: [], jokes: [], backlog: [] };
  var queries = {};
  var dragging = null;
  var ui = CIA.ui;

  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) { n.className = cls; }
    if (text !== undefined) { n.textContent = text; }
    return n;
  }
  function btn(label, fn) {
    var b = ui(el('button', 'btn', label), 'button', 'shared');
    b.type = 'button';
    b.addEventListener('click', fn);
    return b;
  }
  function meta(j) { return j.words + ' words · ' + j.seconds + ' s'; }
  function fail(err) { CIA.notice(err && err.message ? err.message : 'Something went wrong.'); }

  function load() {
    return CIA.api('GET', '/api/sets').then(function (d) { data = d; render(); }, fail);
  }

  function call(method, url, body) {
    return CIA.api(method, url, body).then(load, function (e) { fail(e); return load(); });
  }

  /* Local changes are shown first, then sent one after another (so the server sees them in
     order). Any failure shows its message and reloads the truth. */
  var pending = Promise.resolve();
  function send(fn) {
    pending = pending.then(fn).then(null, function (e) { fail(e); return load(); });
    return pending;
  }

  function reorder(set, ids, focus) {
    SetsLogic.orderItems(set, ids);
    renderSet(set, focus);
    send(function () { return CIA.api('PUT', '/api/sets/' + set.id + '/order', { ids: ids }); });
  }

  function move(set, id, delta) {
    var ids = SetsLogic.movedIds(SetsLogic.idsOf(set), id, delta);
    if (ids) { reorder(set, ids, { joke: id, act: delta < 0 ? 'up' : 'down' }); }
  }

  function dropOn(set, target) {
    if (!dragging || dragging.set !== set.id) { return; }
    var ids = SetsLogic.droppedIds(SetsLogic.idsOf(set), dragging.id, target);
    var moved = dragging.id;
    dragging = null; /* the dragged row is replaced, so its dragend may never fire */
    if (ids) { reorder(set, ids, { joke: moved, act: 'up' }); }
  }

  function addTo(set, joke) {
    if (!SetsLogic.addJoke(data, set.id, joke)) { return; }
    renderSet(set, { act: 'search' });
    renderBacklog();
    send(function () { return CIA.api('POST', '/api/sets/' + set.id + '/items', { sticky_id: joke.id }); });
  }

  function removeFrom(set, id) {
    var r = SetsLogic.removeJoke(data, set.id, id);
    if (!r) { return; }
    renderSet(set, { index: r.index, act: 'remove' });
    send(function () {
      return CIA.api('DELETE', '/api/sets/' + set.id + '/items/' + id).then(function () {
        if (!r.orphan) { return; }
        /* the joke is back in the backlog: only the server knows where in its order */
        return CIA.api('GET', '/api/sets').then(function (d) {
          data.backlog = d.backlog; data.backlog_next = d.backlog_next; renderBacklog();
        });
      });
    });
  }

  /* Shorthand belongs to the joke: update every box for it, and the cached data. */
  function setShorthand(id, value, fallback) {
    [data.jokes, data.backlog].concat(data.sets.map(function (s) { return s.items; })).forEach(function (list) {
      list.forEach(function (j) { if (j.id === id) { j.shorthand = value; j.fallback = fallback; } });
    });
    Array.prototype.forEach.call(root.querySelectorAll('input[data-joke="' + id + '"]'), function (i) {
      if (i !== document.activeElement) { i.value = value; }
    });
  }

  function shorthandBox(j) {
    var input = ui(el('input', 'field short'), 'field', 'shared', 'shorthand');
    input.type = 'text';
    input.maxLength = 40;
    input.dataset.joke = String(j.id);
    input.value = j.shorthand || '';
    input.placeholder = j.fallback || '';
    input.setAttribute('aria-label', 'Shorthand for stage view');
    CIA.counter(input, 40);
    var last = input.value;
    function commit() {
      var v = input.value.trim();
      if (v === last) { return; }
      CIA.api('PUT', '/api/sets/stickies/' + j.id + '/shorthand', { shorthand: v }).then(function (r) {
        last = r.shorthand;
        input.value = r.shorthand;
        setShorthand(j.id, r.shorthand, r.fallback);
      }, function (e) { fail(e); input.value = last; });
    }
    input.addEventListener('blur', commit);
    input.addEventListener('keydown', function (e) {
      if (e.key === 'Enter') { e.preventDefault(); commit(); input.blur(); }
    });
    return input;
  }

  function itemRow(set, j, idx) {
    var li = ui(el('li', 'set-item'), 'set-item', 'unique');
    li.draggable = true;
    li.addEventListener('dragstart', function (e) {
      dragging = { set: set.id, id: j.id };
      li.classList.add('dragging');
      CIA.state(li, 'dragging', true);
      if (e.dataTransfer) { e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', String(j.id)); }
    });
    li.addEventListener('dragend', function () { dragging = null; li.classList.remove('dragging'); CIA.state(li, 'dragging', false); });
    li.addEventListener('dragover', function (e) { if (dragging && dragging.set === set.id) { e.preventDefault(); } });
    li.addEventListener('drop', function (e) { e.preventDefault(); dropOn(set, j.id); });
    li.appendChild(ui(el('span', 'badge', String(idx + 1)), 'badge', 'shared'));
    li.appendChild(ui(el('span', 'st', j.text), 'set-item-text', 'unique'));
    li.appendChild(shorthandBox(j));
    li.appendChild(ui(el('span', 'meta', meta(j)), 'meta', 'shared'));
    li.dataset.id = String(j.id);
    var up = btn('Up', function () { move(set, j.id, -1); });
    up.dataset.act = 'up';
    up.setAttribute('aria-label', 'Move up');
    up.disabled = idx === 0;
    var down = btn('Down', function () { move(set, j.id, 1); });
    down.dataset.act = 'down';
    down.setAttribute('aria-label', 'Move down');
    down.disabled = idx === set.items.length - 1;
    var rm = btn('Remove', function () { removeFrom(set, j.id); });
    rm.dataset.act = 'remove';
    li.appendChild(up); li.appendChild(down); li.appendChild(rm);
    return li;
  }

  function picker(set) {
    var wrap = ui(el('div', 'set-add'), 'layout', 'shared');
    var input = ui(el('input', 'field'), 'field', 'shared', 'search');
    input.type = 'search';
    input.placeholder = 'Search jokes to add';
    input.setAttribute('aria-label', 'Search jokes to add to ' + set.name);
    input.value = queries[set.id] || '';
    var list = ui(el('ul', 'set-list set-pick'), 'set-list', 'unique', 'pick');
    function item(j) {
      var li = ui(el('li', 'set-item'), 'set-item', 'unique', 'pick');
      li.dataset.id = j.id;
      li.appendChild(ui(el('span', 'st', j.text), 'set-item-text', 'unique'));
      li.appendChild(ui(el('span', 'meta', meta(j)), 'meta', 'shared'));
      li.appendChild(btn('Add', function () { addTo(set, j); }));
      return li;
    }
    function none() { list.appendChild(ui(el('li', 'meta', 'No matching jokes.'), 'empty-state', 'shared')); }
    /* Every eligible joke is loaded: filter here. Otherwise the server searches all of
       them, 30 at a time with Show more (issue #85). */
    var timer = null;
    function fill() {
      var q = input.value.trim().toLowerCase();
      queries[set.id] = input.value;
      if (data.jokes_next) {
        clearTimeout(timer);
        timer = setTimeout(function () {
          CIA.api('GET', '/api/sets/jokes?set=' + set.id + '&q=' + encodeURIComponent(input.value.trim())).then(function (r) {
            list.textContent = '';
            r.items.forEach(function (j) { list.appendChild(item(j)); });
            if (!r.items.length) { none(); }
            var more = CIA.moreButton(r.next, item);
            if (more) { list.appendChild(more); }
          }, fail);
        }, list.childElementCount ? 200 : 0);
        return;
      }
      list.textContent = '';
      var shown = 0;
      data.jokes.forEach(function (j) {
        if (j.sets.indexOf(set.id) !== -1) { return; }
        if (q && j.text.toLowerCase().indexOf(q) === -1) { return; }
        shown += 1;
        list.appendChild(item(j));
      });
      if (!shown) { none(); }
    }
    input.addEventListener('input', fill);
    fill();
    wrap.appendChild(input);
    return [wrap, list];
  }

  function setBlock(set) {
    var sec = ui(el('section', 'set'), 'set', 'unique');
    sec.dataset.set = String(set.id);
    var head = ui(el('div', 'set-head'), 'set-head', 'unique');
    head.appendChild(ui(el('h2', 'sec', set.name), 'section-heading', 'shared'));
    head.appendChild(ui(el('span', 'set-total', set.time), 'set-total', 'unique'));
    head.appendChild(ui(el('span', 'meta', set.items.length + ' jokes · ' + set.words + ' words'), 'meta', 'shared'));
    var rename = btn('Rename', function () {
      CIA.promptRow(rename, { label: 'Set name', value: set.name, submit: 'Rename', max: 255 }, function (n) {
        if (n.trim()) { call('PUT', '/api/sets/' + set.id, { name: n }); }
      });
    });
    head.appendChild(rename);
    var stage = ui(el('a', 'btn primary', 'Stage view'), 'button', 'shared', 'primary');
    stage.href = CIA.url('/standup/sets/' + set.id + '/stage');
    head.appendChild(stage);
    var del = btn('Delete', function () {
      CIA.confirmRow(del, 'Delete "' + set.name + '"? The jokes stay.', 'Delete set', function () {
        call('DELETE', '/api/sets/' + set.id);
      });
    });
    head.appendChild(del);
    sec.appendChild(head);
    var list = ui(el('ul', 'set-list'), 'set-list', 'unique');
    list.dataset.items = '';
    if (!set.items.length) { list.appendChild(ui(el('li', 'meta', 'No jokes yet.'), 'empty-state', 'shared')); }
    set.items.forEach(function (j, i) { list.appendChild(itemRow(set, j, i)); });
    sec.appendChild(list);
    picker(set).forEach(function (n) { sec.appendChild(n); });
    return sec;
  }

  function backlogItem(j) {
    var li = ui(el('li', 'set-item'), 'set-item', 'unique', 'backlog');
    li.dataset.id = j.id;
    li.appendChild(ui(el('span', 'st', j.text), 'set-item-text', 'unique'));
    li.appendChild(ui(el('span', 'meta', meta(j)), 'meta', 'shared'));
    return li;
  }

  function renderBacklog() {
    var bl = document.getElementById('backlog-list');
    bl.textContent = '';
    if (!data.backlog.length) { bl.appendChild(ui(el('li', 'meta', 'Nothing in the backlog.'), 'empty-state', 'shared')); }
    data.backlog.forEach(function (j) { bl.appendChild(backlogItem(j)); });
    /* the backlog shows 30 at a time (issue #85) */
    var more = CIA.moreButton(data.backlog_next, backlogItem);
    if (more) { bl.appendChild(more); }
  }

  /* Rebuild one set in place (the rest of the page, scroll position and other sets' typed
     text are untouched) and put focus back: `focus` is { joke, act } for a button on that
     joke's row (or the other move button if that one is now disabled), { index, act: 'remove' }
     for the row that took a removed joke's place, or { act: 'search' } for the picker. */
  function renderSet(set, focus) {
    var old = root.querySelector('section.set[data-set="' + set.id + '"]');
    var sec = setBlock(set);
    if (old) { old.replaceWith(sec); } else { root.appendChild(sec); }
    if (!focus) { return; }
    var target = null;
    var rows = sec.querySelectorAll('[data-items] > li[data-id]');
    if (focus.act === 'up' || focus.act === 'down') {
      var row = sec.querySelector('[data-items] > li[data-id="' + focus.joke + '"]');
      if (row) {
        target = row.querySelector('[data-act="' + focus.act + '"]');
        if (!target || target.disabled) { target = row.querySelector('[data-act="' + (focus.act === 'up' ? 'down' : 'up') + '"]'); }
      }
    } else if (focus.act === 'remove' && rows.length) {
      target = rows[Math.min(focus.index, rows.length - 1)].querySelector('[data-act="remove"]');
    }
    if (!target || target.disabled) { target = sec.querySelector('input[type=search]'); }
    if (target) { target.focus(); }
  }

  function render() {
    var focus = document.activeElement;
    var keep = focus && focus.type === 'search' ? focus.getAttribute('aria-label') : null;
    root.textContent = '';
    data.sets.forEach(function (s) { root.appendChild(setBlock(s)); });
    renderBacklog();
    if (keep) {
      var again = Array.prototype.find.call(root.querySelectorAll('input[type=search]'), function (i) {
        return i.getAttribute('aria-label') === keep;
      });
      if (again) { again.focus(); }
    }
  }

  document.getElementById('set-form').addEventListener('submit', function (e) {
    e.preventDefault();
    var input = document.getElementById('set-name');
    var name = input.value.trim();
    if (!name) { return; }
    CIA.api('POST', '/api/sets', { name: name }).then(function () { input.value = ''; return load(); }, fail);
  });

  load();
})();
