/* The sketch board: Ideas, Legs, Drafts hell, Ready (SPEC section 7, "sketch board").
   A card moves one column at a time; a note opens the note modal, a script the editor. */
(function () {
  'use strict';
  var root = document.getElementById('sketch-board');
  if (!root) { return; }
  var err = document.getElementById('board-error');

  function find(id) { return root.querySelector('.sticky[data-id="' + id + '"]'); }

  function fail(e) {
    err.textContent = e && e.message ? e.message : 'Something went wrong.';
    err.hidden = false;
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

  /* Swaps a card for its fresh server rendering (a move can turn a note into a script). */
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
      .catch(function () { /* the stale card stays; a reload fixes it */ });
  }

  function open(s) {
    if (s.dataset.col === 'ideas') {
      CIA.openModal('/sketch/notes/' + s.dataset.id + '/modal').catch(fail);
    } else {
      CIA.openModal('/sketch/scripts/' + s.dataset.id + '/modal').catch(fail);
    }
  }

  var board = CIA.board(root, {
    adjacent: true,
    onMove: function (id, col, beforeId, place) {
      err.hidden = true;
      return CIA.api('POST', '/api/scripts/' + id + '/move', {
        col: col,
        before_id: beforeId ? Number(beforeId) : null,
        after_id: place.after ? Number(place.after) : null,
        top: place.top
      })
        /* a grouped board reloads itself after a move, fresh card included */
        .then(function () { return root.dataset.group === 'bundles' ? null : refresh(id); });
    }
  });

  root.addEventListener('click', function (e) {
    var s = e.target.closest('.sticky[data-id]');
    if (!s) { return; }
    var arch = e.target.closest('[data-archive]');
    if (arch) {
      if (!armed(arch, 'Archive? Press again')) { return; }
      CIA.api('POST', '/api/scripts/' + s.dataset.id + '/archive').then(function () {
        s.remove();
        board.refresh();
      }).catch(fail);
      return;
    }
    if (e.target.closest('a, button, input, label, .moveto')) { return; }
    open(s);
  });

  root.addEventListener('keydown', function (e) {
    if (e.key === 'Enter' && e.target.matches('.sticky[data-id]')) { open(e.target); }
  });

  root.addEventListener('change', function (e) {
    var box = e.target.closest('[data-portfolio]');
    if (!box) { return; }
    var s = box.closest('.sticky[data-id]');
    CIA.api('POST', '/api/scripts/' + s.dataset.id + '/portfolio', { on: box.checked }).catch(function (er) {
      box.checked = !box.checked;
      fail(er);
    });
  });

  /* A script's card is refreshed after its editor closes, only if something was saved
     ('cia:saved' from the editor's autosave; the last save may land after the close). */
  var SCRIPT_MODAL = /^\/sketch\/scripts\/(\d+)\/modal$/;
  var saved = {};
  document.addEventListener('cia:saved', function (e) {
    var m = SCRIPT_MODAL.exec((e.detail && e.detail.url) || '');
    if (!m) { return; }
    var d = document.getElementById('modal');
    if (d && d.open && d.dataset.url === e.detail.url) { saved[m[1]] = true; } else { refresh(m[1]); }
  });
  document.addEventListener('cia:modal-closed', function (e) {
    var m = SCRIPT_MODAL.exec((e.detail && e.detail.url) || '');
    if (m && saved[m[1]]) {
      delete saved[m[1]];
      refresh(m[1]);
    }
  });

  /* ------------------------------------------------ add box (one line; notes are edited in the modal) */

  var form = document.getElementById('note-add');
  var input = document.getElementById('note-new');
  /* The box clears and a provisional sticky shows at once (data-state="pending", no data-id:
     the board cannot drag, open, star or archive it); the POSTs go one at a time, in order,
     and each sticky is swapped for the server's card when it is saved. */
  var sending = CIA.queue(), inflight = 0;
  form.addEventListener('submit', function (e) {
    e.preventDefault();
    var text = input.value.trim();
    /* a second Enter on the box that was just cleared is not a mistake worth a message */
    if (!text) { if (!inflight) { fail(new Error('Write an idea first.')); } return; }
    input.value = '';
    input.dispatchEvent(new Event('input'));
    err.hidden = true;
    var ph = CIA.ui(document.createElement('div'), 'sticky', 'shared', 'pitch');
    ph.className = 'sticky';
    CIA.state(ph, 'pending', true);
    ph.append(CIA.ui(document.createElement('span'), 'sticky-text', 'shared'));
    ph.firstChild.className = 's-title';
    ph.firstChild.textContent = text;
    var col = root.querySelector('.col[data-col="ideas"]');
    col.insertBefore(ph, col.querySelector(':scope > .sticky[data-id], :scope > [data-more]'));
    inflight += 1;
    sending.push(function () { return CIA.api('POST', '/api/sketch/notes', { text: text }); }).then(function (r) {
      inflight -= 1;
      ph.dataset.id = r.id;
      ph.dataset.col = 'ideas';
      CIA.state(ph, 'pending', false);
      return refresh(r.id);
    }, function (er) {
      inflight -= 1;
      ph.remove();
      fail(er);
      /* nothing is lost: the text comes back, unless something new is being typed */
      if (!input.value) {
        input.value = text;
        input.dispatchEvent(new Event('input'));
      }
    });
  });

  /* ------------------------------------------------ note modal */

  document.addEventListener('cia:modal-opened', function (e) {
    var ed = e.detail.dialog.querySelector('#note-editor');
    if (ed) { initNote(ed); }
  });

  function initNote(ed) {
    var id = ed.dataset.id;
    var version = Number(ed.dataset.version);
    var box = ed.querySelector('#note-text');
    var noteErr = ed.querySelector('[data-note-error]');
    var conflict = false;

    function save() {
      if (conflict) { return Promise.resolve(); }
      var text = box.value;
      return CIA.api('PUT', '/api/sketch/notes/' + id, { text: text, base_version: version }).then(function (r) {
        version = r.version;
        noteErr.hidden = true;
      }, function (er) {
        /* a 409 or 422 will not fix itself: stop retrying and say why */
        if (/another tab|script now|at most/.test(er.message)) {
          conflict = true;
          noteErr.textContent = er.message;
          noteErr.hidden = false;
          return;
        }
        throw er;
      });
    }
    var autosave = CIA.autosave(save, 2000);
    box.addEventListener('input', function () { autosave(); });
    box.addEventListener('keydown', function (e) {
      if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        autosave();
        autosave.flush();
      }
    });
    function onClosed(ev) {
      if (!/^\/sketch\/notes\/\d+\/modal$/.test((ev.detail && ev.detail.url) || '')) { return; }
      document.removeEventListener('cia:modal-closed', onClosed);
      Promise.resolve(autosave.pending() ? autosave.flush() : null).then(function () { return refresh(id); });
    }
    document.addEventListener('cia:modal-closed', onClosed);
    box.focus();
    box.setSelectionRange(box.value.length, box.value.length);
  }
})();
