/* Scripts board (SPEC section 7, "scripts"). */
(function () {
  'use strict';
  var root = document.getElementById('scripts-board');
  if (!root) { return; }

  function find(id) { return root.querySelector('.sticky[data-id="' + id + '"]'); }

  var note = CIA.ui(document.createElement('p'), 'form-error', 'shared');
  note.className = 'meta';
  note.setAttribute('role', 'alert');
  note.hidden = true;
  root.parentNode.parentNode.insertBefore(note, root.parentNode);

  function fail(err) {
    note.textContent = err && err.message ? err.message : 'Something went wrong.';
    note.hidden = false;
  }

  /* Two-step button instead of window.confirm: the first press arms it. */
  function armed(btn, label) {
    if (btn.dataset.armed) { return true; }
    var was = btn.textContent;
    btn.dataset.armed = '1';
    btn.textContent = label;
    var reset = function () {
      delete btn.dataset.armed;
      btn.textContent = was;
      btn.removeEventListener('blur', reset);
    };
    btn.addEventListener('blur', reset);
    setTimeout(reset, 5000);
    return false;
  }

  function refresh(id) {
    return fetch(CIA.url('/api/scripts/' + id + '/card'), { credentials: 'same-origin', headers: { 'X-CIA': '1' } })
      .then(function (res) { if (!res.ok) { throw new Error('Could not refresh'); } return res.text(); })
      .then(function (html) {
        var old = find(id);
        if (!old) { return; }
        var t = document.createElement('template');
        t.innerHTML = html.trim();
        old.replaceWith(t.content.firstElementChild);
        board.refresh();
      })
      .catch(function () { /* the stale sticky stays; a reload fixes it */ });
  }

  function openEditor(id) {
    CIA.openModal('/sketch/scripts/' + id + '/modal').catch(fail);
  }

  var board = CIA.board(root, {
    onMove: function (id, col, beforeId) {
      return CIA.api('POST', '/api/scripts/' + id + '/move', { stage: col, before_id: beforeId ? Number(beforeId) : null })
        .then(function () { return refresh(id); });
    }
  });

  root.addEventListener('click', function (e) {
    var s = e.target.closest('.sticky[data-id]');
    if (!s) { return; }
    if (e.target.closest('[data-archive]')) {
      if (!armed(e.target.closest('[data-archive]'), 'Archive? Press again')) { return; }
      CIA.api('POST', '/api/scripts/' + s.dataset.id + '/archive').then(function () {
        s.remove();
        board.refresh();
      }).catch(fail);
      return;
    }
    if (e.target.closest('a, button, input, label, .moveto')) { return; }
    openEditor(s.dataset.id);
  });

  root.addEventListener('keydown', function (e) {
    if (e.key === 'Enter' && e.target.matches('.sticky[data-id]')) { openEditor(e.target.dataset.id); }
  });

  root.addEventListener('change', function (e) {
    var box = e.target.closest('[data-portfolio]');
    if (!box) { return; }
    var s = box.closest('.sticky[data-id]');
    CIA.api('POST', '/api/scripts/' + s.dataset.id + '/portfolio', { on: box.checked }).catch(function (err) {
      box.checked = !box.checked;
      fail(err);
    });
  });

  document.addEventListener('cia:modal-closed', function (e) {
    var m = /^\/sketch\/scripts\/(\d+)\/modal$/.exec((e.detail && e.detail.url) || '');
    if (m) { refresh(m[1]); }
  });

  var form = document.getElementById('new-script');
  form.addEventListener('submit', function (e) {
    e.preventDefault();
    var input = form.elements.title;
    var title = input.value.trim();
    if (!title) { return; }
    CIA.api('POST', '/api/scripts', { title: title }).then(function (r) {
      input.value = '';
      var ph = CIA.ui(document.createElement('div'), 'sticky', 'shared', 'script');
      ph.className = 'sticky';
      ph.dataset.id = r.id;
      root.querySelector('.col[data-col="first"]').appendChild(ph);
      return refresh(r.id);
    }).catch(fail);
  });
})();
