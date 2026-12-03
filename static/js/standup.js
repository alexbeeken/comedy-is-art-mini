/* Stand-up: ideas wall, board, cut/edit modal. Uses window.CIA from core.js. */
(function () {
  'use strict';

  var boardCtl = null;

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

    function addToWall(item) {
      var pitch = item.kind === 'pitch';
      /* the same markup as templates/standup/_wall_item.html */
      var b = ui(el('div', 'sticky'), 'sticky', 'shared', item.kind);
      var text = ui(el(pitch ? 'a' : 'span', 'st', item.text), 'sticky-text', 'shared');
      var star = ui(el('button', 'star'), 'star', 'shared');
      star.type = 'button';
      star.setAttribute('aria-pressed', 'false');
      star.setAttribute('aria-label', 'Star');
      star.title = 'Star (S)';
      if (pitch) {
        text.href = CIA.url('/sketch/board');
        b.dataset.id = 'p' + item.id;
        star.dataset.star = '/api/scripts/' + item.id + '/star';
      } else {
        b.tabIndex = 0;
        b.setAttribute('role', 'button');
        b.dataset.id = item.id;
        b.dataset.modal = '/standup/stickies/' + item.id + '/modal';
        star.dataset.star = '/api/standup/stickies/' + item.id + '/star';
      }
      var label = { joke: 'Joke', pitch: 'Pitch' }[item.kind] || 'Observation';
      b.append(text, ui(el('small', '', label + ' \u00b7 ' + item.time), 'sticky-meta', 'shared'), star);
      wall.insertBefore(b, wall.firstChild);
      bumpWall(1);
    }

    function clock() {
      var d = new Date();
      return ('0' + d.getHours()).slice(-2) + ':' + ('0' + d.getMinutes()).slice(-2);
    }

    form.addEventListener('submit', function (e) {
      e.preventDefault();
      var text = input.value.trim();
      if (!text) { return; }
      err.textContent = '';
      /* A pitch is a note on the sketch board, at the top of its Ideas column. */
      var req = kind === 'pitch'
        ? CIA.api('POST', '/api/sketch/notes', { text: text }).then(function (p) { return { kind: 'pitch', id: p.id, text: p.text, time: clock() }; })
        : CIA.api('POST', '/api/standup/stickies', { kind: kind, text: text });
      req.then(addToWall).then(function () {
        input.value = '';
        input.dispatchEvent(new Event('input'));
        input.focus();
      }).catch(function (ex) { err.textContent = ex.message; });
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

    var autosave = CIA.autosave(function () {
      var t = current().trim();
      if (gone || !t) { return Promise.resolve(); }
      return CIA.api('PUT', '/api/standup/stickies/' + id + '/text', { text: t });
    });

    function finish(extra) {
      return autosave.flush().then(extra || function () {}).then(function () { CIA.closeModal(); });
    }
    $('m-close').addEventListener('click', function () { finish().catch(fail); });
    $('m-archive').addEventListener('click', function () {
      gone = true;
      CIA.api('POST', '/api/standup/stickies/' + id + '/archive').then(function () {
        removeSticky(id);
        CIA.closeModal();
      }).catch(function (e) { gone = false; fail(e); });
    });

    if (plain) {
      var ta = $('plain-text');
      current = function () { return ta.value; };
      ta.addEventListener('input', function () { updateSticky(id, ta.value); autosave(); });
      return;
    }

    /* cut and edit */
    function tokens(s) { return s.trim().split(/\s+/).filter(Boolean).map(function (t) { return { t: t, cut: false }; }); }
    var list = tokens(original), base = list.length, goal = Math.ceil(base / 2);
    var history = [], editing = false;
    var box = $('cut-words'), area = $('cut-text');
    function kept() { return list.filter(function (w) { return !w.cut; }).map(function (w) { return w.t; }).join(' '); }
    current = function () { return editing ? area.value : kept(); };
    function changed() {
      updateSticky(id, current().trim() || original);
      autosave();
    }
    function snap() { history.push(JSON.stringify(list)); }

    function render() {
      box.replaceChildren.apply(box, list.map(function (w, i) {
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
      var n = list.filter(function (w) { return !w.cut; }).length, gonen = Math.max(0, base - n);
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
  }

  document.addEventListener('cia:modal-opened', function (e) {
    var root = e.detail.dialog.querySelector('#sticky-modal');
    if (root) { initModal(root); }
  });

  initIdeas();
  initBoard();
})();
