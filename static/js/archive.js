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

  /* The count in a group's summary is the day's true total (more of the day may follow
     behind Show more), so it goes down by one rather than being recounted. */
  function removeRow(row) {
    var g = row.closest('details');
    row.remove();
    var count = g.querySelector('summary .meta');
    var n = Math.max(0, (parseInt(count.textContent, 10) || 1) - 1);
    if (!n || (!g.querySelector('.ar') && !list.querySelector(':scope > [data-more]'))) { g.remove(); } else {
      count.textContent = n + (n === 1 ? ' item' : ' items');
    }
    checkEmpty();
  }

  /* Search runs on the server across everything archived; the results come back as the
     same day groups (open), 50 rows at a time with Show more. */
  var timer = null, seq = 0;
  search.addEventListener('input', function () {
    clearTimeout(timer);
    timer = setTimeout(function () {
      var n = ++seq;
      var q = encodeURIComponent(search.value.trim());
      fetch(CIA.url('/' + search.dataset.kind + '/archive/list?q=' + q), { credentials: 'same-origin', headers: { 'X-CIA': '1', 'Accept': 'text/html' } })
        .then(function (res) {
          if (!res.ok) { throw new Error('Could not search (' + res.status + ')'); }
          return res.text();
        })
        .then(function (html) {
          if (n !== seq) { return; }
          var t = document.createElement('template');
          t.innerHTML = html;
          list.replaceChildren(t.content);
          checkEmpty();
          msg('');
        })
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
