/* Archive pages: search, restore, delete forever (confirmed in the page). */
(function () {
  'use strict';
  var $ = function (id) { return document.getElementById(id); };
  var list = $('a-list'), search = $('a-search');
  if (!list) { return; }
  var ui = CIA.ui;

  function msg(t) { $('a-msg').textContent = t; }
  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) { e.className = cls; }
    if (text !== undefined) { e.textContent = text; }
    return e;
  }
  function btn(label, attr) {
    var b = ui(el('button', 'btn sm', label), 'button', 'shared', 'small');
    b.type = 'button';
    if (attr) { b.setAttribute(attr, ''); }
    return b;
  }
  function actions() { return [btn('Restore', 'data-restore'), btn('Delete forever', 'data-delete')]; }

  function checkEmpty() { $('a-empty').hidden = !!list.querySelector('.ar'); }

  function removeRow(row) {
    var g = row.closest('details');
    row.remove();
    var n = g.querySelectorAll('.ar').length;
    if (!n) { g.remove(); } else {
      g.querySelector('summary .meta').textContent = n + (n === 1 ? ' item' : ' items');
    }
    checkEmpty();
  }

  function paint(groups) {
    var open = {};
    list.querySelectorAll('details[open]').forEach(function (d) { open[d.dataset.day] = true; });
    var searching = search.value.trim() !== '';
    list.replaceChildren();
    groups.forEach(function (g) {
      var d = ui(el('details', 'day'), 'day-group', 'shared');
      d.dataset.day = g.day;
      if (open[g.day] || searching) { d.open = true; }
      var s = ui(el('summary'), 'day-group-summary', 'shared');
      s.append(ui(el('span', '', g.label), 'day-group-label', 'shared'), ui(el('span', 'meta', g.count + (g.count === 1 ? ' item' : ' items')), 'day-group-count', 'shared'));
      var body = ui(el('div'), 'day-group-body', 'shared');
      g.entries.forEach(function (e) {
        var row = ui(el('div', 'ar'), 'log-entry', 'shared', 'archive');
        row.dataset.row = '';
        row.dataset.id = e.id;
        row.dataset.kind = e.kind;
        var a = ui(el('button', 'ans', e.text), 'log-entry-text', 'shared');
        a.type = 'button';
        a.dataset.reveal = '';
        a.setAttribute('aria-expanded', 'false');
        var ra = ui(el('div', 'ra'), 'log-entry-actions', 'shared');
        ra.append.apply(ra, actions());
        row.append(a, ui(el('span', 'meta', e.place + (e.kind === 'script' ? ' (script)' : '')), 'meta', 'shared'), ra);
        body.append(row);
      });
      d.append(s, body);
      list.append(d);
    });
    checkEmpty();
  }

  var timer = null, seq = 0;
  search.addEventListener('input', function () {
    clearTimeout(timer);
    timer = setTimeout(function () {
      var n = ++seq;
      CIA.api('GET', '/api/archive?kind=' + search.dataset.kind + '&q=' + encodeURIComponent(search.value.trim()))
        .then(function (r) { if (n === seq) { paint(r.groups); msg(''); } })
        .catch(function (e) { msg(e.message); });
    }, 200);
  });

  function rowPath(row) { return row.dataset.kind + '/' + row.dataset.id; }

  list.addEventListener('click', function (ev) {
    var t = ev.target.closest('button');
    var row = t && t.closest('.ar');
    if (!row) { return; }
    var ra = row.querySelector('.ra');
    if (t.hasAttribute('data-restore')) {
      CIA.api('POST', '/api/archive/' + rowPath(row) + '/restore')
        .then(function () { removeRow(row); msg('Restored.'); })
        .catch(function (e) { msg(e.message); });
    } else if (t.hasAttribute('data-delete')) {
      ra.replaceChildren(ui(el('span', 'confirm', 'Delete this forever? It cannot be undone.'), 'inline-confirm-text', 'shared'),
        btn('Yes, delete', 'data-yes'), btn('Cancel', 'data-no'));
    } else if (t.hasAttribute('data-no')) {
      ra.replaceChildren.apply(ra, actions());
    } else if (t.hasAttribute('data-yes')) {
      CIA.api('DELETE', '/api/archive/' + rowPath(row))
        .then(function () { removeRow(row); msg('Deleted.'); })
        .catch(function (e) { msg(e.message); });
    }
  });
})();
