/* Stand-up: ideas wall, board, cut/edit modal. Uses window.CIA from core.js. */
(function () {
  'use strict';

  var boardCtl = null;
  /* { id, text }: unsaved text for the sticky modal that is being reopened */
  var restore = null;

  var ui = CIA.ui;
  function $(id) { return document.getElementById(id); }
  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) { n.className = cls; }
    if (text !== undefined) { n.textContent = text; }
    return n;
  }
  function stickies(id) { return document.querySelectorAll('.sticky[data-id="' + id + '"]'); }
  function words(s) { return s.split(/\s+/).filter(Boolean).length; }
  function fail(err) { CIA.notice(err && err.message ? err.message : 'Something went wrong.'); }

  /* The sticky on the wall and the board follows the modal without a reload. */
  function updateSticky(id, text) {
    stickies(id).forEach(function (s) {
      var st = s.querySelector('.st');
      if (st) { st.textContent = text; }
      var bm = s.querySelector('.bm');
      if (bm) { bm.textContent = bm.dataset.date + ' · ' + words(text) + ' words'; }
    });
  }

  function bumpWall(delta) {
    var n = $('idea-count');
    if (!n) { return; }
    var v = Math.max(0, Number(n.textContent) + delta);
    n.textContent = v;
    var bar = $('idea-bar');
    if (bar) { bar.style.width = Math.min(100, v) + '%'; }
  }

  function removeSticky(id) {
    stickies(id).forEach(function (s) {
      s.remove();
      if ($('wall')) { bumpWall(-1); }
    });
    if (boardCtl) { boardCtl.refresh(); }
  }

  /* ------------------------------------------------------------ ideas wall */

  function initIdeas() {
    var form = $('idea-form');
    if (!form) { return; }
    var input = $('idea-text'), err = $('idea-error'), wall = $('wall');
    var buttons = Array.prototype.slice.call(form.querySelectorAll('[data-kind]'));
    var MAX = { observation: 1000, joke: 1000, pitch: 100000 };
    var kind = 'observation';
    try {
      var saved = localStorage.getItem('cia_standup_kind');
      if (MAX[saved]) { kind = saved; }
    } catch (e) { /* no storage */ }
    function setKind(k) {
      kind = k;
      buttons.forEach(function (b) { b.setAttribute('aria-pressed', String(b.dataset.kind === k)); });
      CIA.counter(input, MAX[k]);
      try { localStorage.setItem('cia_standup_kind', k); } catch (e) { /* no storage */ }
    }
    setKind(kind);
    buttons.forEach(function (b) { b.addEventListener('click', function () { setKind(b.dataset.kind); input.focus(); }); });

    /* The same markup as templates/standup/_wall_item.html. Until the server has it, the
       sticky is provisional (data-state="pending"): no id, so it cannot be opened or starred. */
    function addToWall(k, text) {
      var b = ui(el('div', 'sticky'), 'sticky', 'shared', k);
      CIA.state(b, 'pending', true);
      var t = ui(el(k === 'pitch' ? 'a' : 'span', 'st', text), 'sticky-text', 'shared');
      var star = ui(el('button', 'star'), 'star', 'shared');
      star.type = 'button';
      star.disabled = true;
      star.setAttribute('aria-pressed', 'false');
      star.setAttribute('aria-label', 'Star');
      star.title = 'Star (S)';
      var label = { joke: 'Joke', pitch: 'Pitch' }[k] || 'Observation';
      b.append(t, ui(el('small', '', label + ' \u00b7 ' + clock()), 'sticky-meta', 'shared'), star);
      wall.insertBefore(b, wall.firstChild);
      bumpWall(1);
      return b;
    }

    /* The server has it: the provisional sticky becomes the real one. */
    function settle(b, item) {
      var t = b.querySelector('.st'), star = b.querySelector('.star');
      if (item.text) { t.textContent = item.text; }
      var meta = b.querySelector('small');
      if (item.time) { meta.textContent = meta.textContent.replace(/[^ ]*$/, item.time); }
      if (item.kind === 'pitch') {
        t.href = CIA.url('/sketch/board');
        b.dataset.id = 'p' + item.id;
        star.dataset.star = '/api/scripts/' + item.id + '/star';
      } else {
        b.tabIndex = 0;
        b.setAttribute('role', 'button');
        b.dataset.id = item.id;
        b.dataset.modal = '/standup/stickies/' + item.id + '/modal';
        star.dataset.star = '/api/standup/stickies/' + item.id + '/star';
      }
      star.disabled = false;
      CIA.state(b, 'pending', false);
    }

    function clock() {
      var d = new Date();
      return ('0' + d.getHours()).slice(-2) + ':' + ('0' + d.getMinutes()).slice(-2);
    }

    /* The box clears and the sticky shows at once; the POSTs go one at a time, in order. */
    var sending = CIA.queue();
    form.addEventListener('submit', function (e) {
      e.preventDefault();
      var text = input.value.trim();
      if (!text) { return; }
      var k = kind;
      err.textContent = '';
      input.value = '';
      input.dispatchEvent(new Event('input'));
      input.focus();
      var b = addToWall(k, text);
      sending.push(function () {
        /* A pitch is a note on the sketch board, at the top of its Ideas column. */
        return k === 'pitch'
          ? CIA.api('POST', '/api/sketch/notes', { text: text }).then(function (p) { return { kind: 'pitch', id: p.id, text: p.text }; })
          : CIA.api('POST', '/api/standup/stickies', { kind: k, text: text });
      }).then(function (item) { settle(b, item); }, function (ex) {
        b.remove();
        bumpWall(-1);
        err.textContent = ex.message;
        /* nothing is lost: the text comes back, unless something new is being typed */
        if (!input.value) {
          input.value = text;
          input.dispatchEvent(new Event('input'));
        }
      });
    });
  }

  /* ------------------------------------------------------------ board */

  function initBoard() {
    var root = $('board');
    if (!root) { return; }
    boardCtl = CIA.board(root, {
      actions: [{
        label: 'Archive',
        run: function (s) {
          CIA.api('POST', '/api/standup/stickies/' + s.dataset.id + '/archive').then(function () { removeSticky(s.dataset.id); }).catch(fail);
        }
      }],
      onMove: function (id, col, beforeId, place) {
        return CIA.api('POST', '/api/standup/stickies/' + id + '/move', {
          col: col,
          before_id: beforeId ? Number(beforeId) : null,
          after_id: place.after ? Number(place.after) : null,
          top: place.top
        });
      }
    });
    function open(s) { CIA.openModal('/standup/stickies/' + s.dataset.id + '/modal').catch(fail); }
    root.addEventListener('click', function (e) {
      var s = e.target.closest('.sticky[data-id]');
      if (s && !e.target.closest('.moveto, .star')) { open(s); }
    });
    root.addEventListener('keydown', function (e) {
      if ((e.key === 'Enter' || e.key === ' ') && e.target.matches('.sticky[data-id]')) {
        e.preventDefault();
        open(e.target);
      }
    });
  }

  /* ------------------------------------------------------------ modal */

  function initModal(root) {
    var id = root.dataset.id;
    var original = root.dataset.original;
    var plain = root.dataset.plain === 'true';
    var gone = false;
    var current;

    /* its own status badge: a save that ends after the modal closed must not write on the next one */
    var autosave = CIA.autosave(function () {
      var t = current().trim();
      if (gone || !t) { return Promise.resolve(); }
      return CIA.api('PUT', '/api/standup/stickies/' + id + '/text', { text: t });
    }, 2000, root.querySelector('[data-save-status]'));

    function finish(extra) {
      return autosave.flush().then(extra || function () {}).then(function () { CIA.closeModal(); });
    }
    /* Close does not wait for the save: it saves in the background. If that fails the
       modal opens again with the unsaved text, so nothing typed is lost. */
    $('m-close').addEventListener('click', function () {
      if (!autosave.pending()) { CIA.closeModal(); return; }
      CIA.closeModal();
      autosave.flush().then(function (ok) {
        if (ok) { return; }
        var t = current().trim();
        if (document.querySelector('#modal[open]') || !t) {
          /* another modal is open: leave it alone, this one keeps retrying */
          fail(new Error('Not saved yet, still retrying.'));
          return;
        }
        restore = { id: id, text: t };
        CIA.openModal('/standup/stickies/' + id + '/modal').then(function () {
          /* the reopened modal saves it from here on */
          var applied = !restore;
          restore = null;
          if (applied) { autosave.cancel(); }
          fail(new Error('Could not save it. Your text is back in the sticky.'));
        }, function () {
          /* could not even reopen it: this saver keeps the text and keeps retrying */
          restore = null;
          fail(new Error('Could not save it yet. It will keep trying; stay on this page.'));
        });
      });
    });
    $('m-archive').addEventListener('click', function () {
      gone = true;
      CIA.api('POST', '/api/standup/stickies/' + id + '/archive').then(function () {
        removeSticky(id);
        CIA.closeModal();
      }).catch(function (e) { gone = false; fail(e); });
    });

    /* reopened after a failed background save: the unsaved text, not the server's */
    var back = restore && restore.id === id ? restore.text : null;
    if (back !== null) { restore = null; }

    if (plain) {
      var ta = $('plain-text');
      current = function () { return ta.value; };
      ta.addEventListener('input', function () { updateSticky(id, ta.value); autosave(); });
      if (back !== null) {
        ta.value = back;
        ta.dispatchEvent(new Event('input'));
      }
      return;
    }

    /* cut and edit */
    /* words, plus line breaks between them ({ br: 1 } a new line, { br: 2 } a new paragraph) */
    function tokens(s) {
      var out = [];
      s.trim().split(/(\s+)/).forEach(function (part, i) {
        if (!part) { return; }
        if (i % 2 === 0) { out.push({ t: part, cut: false }); return; }
        var n = (part.match(/\n/g) || []).length;
        if (n) { out.push({ br: Math.min(n, 2) }); }
      });
      return out;
    }
    function words(l) { return l.filter(function (w) { return !w.br && !w.cut; }).length; }
    var list = tokens(original), base = words(list), goal = Math.ceil(base / 2);
    var history = [], editing = false;
    var box = $('cut-words'), area = $('cut-text');
    /* the kept words, with the line breaks between them (a cut paragraph leaves one break, not two) */
    function kept() {
      var out = '', gap = 0;
      list.forEach(function (w) {
        if (w.br) { gap = Math.max(gap, w.br); return; }
        if (w.cut) { return; }
        if (out) { out += gap ? '\n'.repeat(gap) : ' '; }
        out += w.t;
        gap = 0;
      });
      return out;
    }
    current = function () { return editing ? area.value : kept(); };
    function changed() {
      updateSticky(id, current().trim() || original);
      autosave();
    }
    function snap() { history.push(JSON.stringify(list)); }

    function render() {
      box.replaceChildren.apply(box, list.map(function (w, i) {
        if (w.br) {
          var r = ui(el('span', w.br > 1 ? 'para' : ''), 'cut-break', 'unique');
          r.setAttribute('aria-hidden', 'true');
          return r;
        }
        var b = ui(el('button', '', w.t), 'cut-word', 'unique');
        b.type = 'button';
        b.setAttribute('aria-pressed', String(w.cut));
        CIA.state(b, 'struck', w.cut);
        b.addEventListener('click', function () {
          snap();
          w.cut = !w.cut;
          render();
          box.children[i].focus();
          changed();
        });
        return b;
      }));
      var n = words(list), gonen = Math.max(0, base - n);
      $('cut-n').textContent = n;
      $('cut-n').classList.toggle('hit', n <= goal);
      CIA.state($('cut-n'), 'goal', n <= goal);
      $('cut-base').textContent = base;
      $('cut-gone').textContent = gonen;
      $('cut-pct').textContent = base ? Math.round(gonen / base * 100) : 0;
      $('cut-sec').textContent = Math.round(n / 2.5);
      $('cut-goal').textContent = goal;
      $('cut-undo').disabled = !history.length || editing;
    }

    function setEditing(on) {
      if (on === editing) { return; }
      if (on) {
        area.value = kept();
      } else if (area.value.trim() && area.value.trim() !== kept()) {
        snap();
        list = tokens(area.value);
      }
      editing = on;
      area.hidden = !on;
      box.hidden = on;
      $('cut-mode-cut').setAttribute('aria-pressed', String(!on));
      $('cut-mode-edit').setAttribute('aria-pressed', String(on));
      render();
      if (on) { area.focus(); }
    }

    area.addEventListener('input', changed);
    $('cut-mode-cut').addEventListener('click', function () { setEditing(false); });
    $('cut-mode-edit').addEventListener('click', function () { setEditing(true); });
    $('cut-undo').addEventListener('click', function () {
      if (!history.length) { return; }
      list = JSON.parse(history.pop());
      render();
      changed();
    });
    $('cut-reset').addEventListener('click', function () {
      if (editing) { area.value = ''; setEditing(false); }
      snap();
      list = tokens(original);
      render();
      changed();
    });
    /* absent when the joke is already Tightened */
    var mover = $('m-move');
    if (mover) {
      mover.addEventListener('click', function () {
        finish(function () {
          /* to the top of Tightened, like "Move to" (the column may be only partly loaded) */
          return CIA.api('POST', '/api/standup/stickies/' + id + '/move', { col: 'tightened', before_id: null, top: true }).then(function () {
            var col = document.querySelector('.col[data-col="tightened"]');
            stickies(id).forEach(function (s) {
              if (col && s.closest('.col')) { col.insertBefore(s, col.querySelector(':scope > .sticky[data-id], :scope > [data-more]')); }
            });
            if (boardCtl) { boardCtl.refresh(); }
          });
        }).catch(fail);
      });
    }
    render();
    if (back !== null) {
      setEditing(true);
      area.value = back;
      changed();
    }
  }

  document.addEventListener('cia:modal-opened', function (e) {
    var root = e.detail.dialog.querySelector('#sticky-modal');
    if (root) { initModal(root); }
  });

  initIdeas();
  initBoard();
})();
