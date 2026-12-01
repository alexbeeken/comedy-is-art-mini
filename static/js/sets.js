/* Stand-up sets page. Uses window.CIA from core.js. */
(function () {
  'use strict';

  var root = document.getElementById('sets');
  if (!root) { return; }
  var data = { sets: [], jokes: [], backlog: [] };
  var queries = {};
  var dragging = null;

  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) { n.className = cls; }
    if (text !== undefined) { n.textContent = text; }
    return n;
  }
  function btn(label, fn) {
    var b = el('button', 'btn', label);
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

  function reorder(set, ids) { call('PUT', '/api/sets/' + set.id + '/order', { ids: ids }); }

  function move(set, id, delta) {
    var ids = set.items.map(function (i) { return i.id; });
    var at = ids.indexOf(id), to = at + delta;
    if (to < 0 || to >= ids.length) { return; }
    ids.splice(to, 0, ids.splice(at, 1)[0]);
    reorder(set, ids);
  }

  function dropOn(set, target) {
    if (!dragging || dragging.set !== set.id || dragging.id === target) { return; }
    var ids = set.items.map(function (i) { return i.id; }).filter(function (i) { return i !== dragging.id; });
    ids.splice(ids.indexOf(target), 0, dragging.id);
    reorder(set, ids);
  }

  function itemRow(set, j, idx) {
    var li = el('li', 'set-item');
    li.draggable = true;
    li.addEventListener('dragstart', function (e) {
      dragging = { set: set.id, id: j.id };
      li.classList.add('dragging');
      if (e.dataTransfer) { e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', String(j.id)); }
    });
    li.addEventListener('dragend', function () { dragging = null; li.classList.remove('dragging'); });
    li.addEventListener('dragover', function (e) { if (dragging && dragging.set === set.id) { e.preventDefault(); } });
    li.addEventListener('drop', function (e) { e.preventDefault(); dropOn(set, j.id); });
    li.appendChild(el('span', 'badge', String(idx + 1)));
    li.appendChild(el('span', 'st', j.text));
    li.appendChild(el('span', 'meta', meta(j)));
    var up = btn('Up', function () { move(set, j.id, -1); });
    up.setAttribute('aria-label', 'Move up');
    up.disabled = idx === 0;
    var down = btn('Down', function () { move(set, j.id, 1); });
    down.setAttribute('aria-label', 'Move down');
    down.disabled = idx === set.items.length - 1;
    var rm = btn('Remove', function () { call('DELETE', '/api/sets/' + set.id + '/items/' + j.id); });
    li.appendChild(up); li.appendChild(down); li.appendChild(rm);
    return li;
  }

  function picker(set) {
    var wrap = el('div', 'set-add');
    var input = el('input', 'field');
    input.type = 'search';
    input.placeholder = 'Search jokes to add';
    input.setAttribute('aria-label', 'Search jokes to add to ' + set.name);
    input.value = queries[set.id] || '';
    var list = el('ul', 'set-list set-pick');
    function fill() {
      var q = input.value.trim().toLowerCase();
      queries[set.id] = input.value;
      list.textContent = '';
      var shown = 0;
      data.jokes.forEach(function (j) {
        if (j.sets.indexOf(set.id) !== -1) { return; }
        if (q && j.text.toLowerCase().indexOf(q) === -1) { return; }
        shown += 1;
        var li = el('li', 'set-item');
        li.appendChild(el('span', 'st', j.text));
        li.appendChild(el('span', 'meta', meta(j)));
        li.appendChild(btn('Add', function () { call('POST', '/api/sets/' + set.id + '/items', { sticky_id: j.id }); }));
        list.appendChild(li);
      });
      if (!shown) { list.appendChild(el('li', 'meta', 'No matching jokes.')); }
    }
    input.addEventListener('input', fill);
    fill();
    wrap.appendChild(input);
    return [wrap, list];
  }

  function setBlock(set) {
    var sec = el('section', 'set');
    var head = el('div', 'set-head');
    head.appendChild(el('h2', 'sec', set.name));
    head.appendChild(el('span', 'set-total', set.time));
    head.appendChild(el('span', 'meta', set.items.length + ' jokes · ' + set.words + ' words'));
    var rename = btn('Rename', function () {
      CIA.promptRow(rename, { label: 'Set name', value: set.name, submit: 'Rename', max: 255 }, function (n) {
        if (n.trim()) { call('PUT', '/api/sets/' + set.id, { name: n }); }
      });
    });
    head.appendChild(rename);
    var del = btn('Delete', function () {
      CIA.confirmRow(del, 'Delete "' + set.name + '"? The jokes stay.', 'Delete set', function () {
        call('DELETE', '/api/sets/' + set.id);
      });
    });
    head.appendChild(del);
    sec.appendChild(head);
    var list = el('ul', 'set-list');
    if (!set.items.length) { list.appendChild(el('li', 'meta', 'No jokes yet.')); }
    set.items.forEach(function (j, i) { list.appendChild(itemRow(set, j, i)); });
    sec.appendChild(list);
    picker(set).forEach(function (n) { sec.appendChild(n); });
    return sec;
  }

  function render() {
    var focus = document.activeElement;
    var keep = focus && focus.type === 'search' ? focus.getAttribute('aria-label') : null;
    root.textContent = '';
    data.sets.forEach(function (s) { root.appendChild(setBlock(s)); });
    var bl = document.getElementById('backlog-list');
    bl.textContent = '';
    if (!data.backlog.length) { bl.appendChild(el('li', 'meta', 'Nothing in the backlog.')); }
    data.backlog.forEach(function (j) {
      var li = el('li', 'set-item');
      li.appendChild(el('span', 'st', j.text));
      li.appendChild(el('span', 'meta', meta(j)));
      bl.appendChild(li);
    });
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
