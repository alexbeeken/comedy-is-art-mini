/* window.CIA: shared helpers (SPEC section 5). Owned by the scaffold.
 *
 * CIA.api(method, url, body?)      -> Promise<parsed JSON | null>; throws Error(message) on non-2xx
 * CIA.openModal(url)               -> Promise<HTMLDialogElement>; HTML fragment into <dialog id="modal">
 * CIA.closeModal()                 -> closes it; 'cia:modal-closed' fires on document
 * CIA.board(root, { onMove })      -> drag and drop of .sticky[data-id] between .col[data-col],
 *                                     plus a "Move to" menu on each sticky
 * CIA.autosave(fn, ms = 3000)      -> debounced saver; call it after each change; .flush() saves now
 * CIA.counter(input, max)          -> "n / max" near the limit, enforces maxlength
 * CIA.fmtDay('2026-12-01')         -> '12-01-26'
 *
 * Declarative helpers wired on every page (no inline JS needed):
 *   <button data-modal="/x/modal">  opens that modal fragment
 *   [data-close] inside the modal   closes it
 *   <i data-w="62">                 sets style.width to 62% (CSP forbids style="" attributes)
 *   [data-reveal] inside [data-row] toggles .open on the row (row actions hidden until clicked)
 *   input/textarea[data-max]        gets CIA.counter(el, data-max)
 */
(function () {
  'use strict';

  function pad(n) { return (n < 10 ? '0' : '') + n; }

  async function api(method, url, body) {
    var opts = {
      method: method.toUpperCase(),
      credentials: 'same-origin',
      headers: { 'X-CIA': '1', 'Accept': 'application/json' }
    };
    if (body !== undefined) {
      opts.headers['Content-Type'] = 'application/json';
      opts.body = JSON.stringify(body);
    }
    var res = await fetch(url, opts);
    var text = await res.text();
    var data = null;
    if (text) {
      try { data = JSON.parse(text); } catch (e) { data = null; }
    }
    if (!res.ok) {
      throw new Error((data && data.error) || ('Request failed (' + res.status + ')'));
    }
    return data;
  }

  /* ------------------------------------------------------------ modal */

  function dialog() { return document.getElementById('modal'); }

  async function openModal(url) {
    var d = dialog();
    var res = await fetch(url, { credentials: 'same-origin', headers: { 'X-CIA': '1', 'Accept': 'text/html' } });
    if (!res.ok) { throw new Error('Could not open (' + res.status + ')'); }
    d.innerHTML = await res.text();
    d.dataset.url = url;
    if (!d.open) { d.showModal(); }
    var first = d.querySelector('[autofocus], input, textarea, select, button');
    if (first) { first.focus(); }
    document.dispatchEvent(new CustomEvent('cia:modal-opened', { detail: { url: url, dialog: d } }));
    return d;
  }

  function closeModal() {
    var d = dialog();
    if (d && d.open) { d.close(); }
  }

  /* ------------------------------------------------------------ board */

  function board(root, opts) {
    opts = opts || {};
    var cols = function () { return Array.prototype.slice.call(root.querySelectorAll('.col[data-col]')); };
    var colLabel = function (col) {
      if (col.dataset.label) { return col.dataset.label; }
      var h = col.querySelector('h5');
      return h ? (h.firstChild && h.firstChild.nodeType === 3 ? h.firstChild.textContent : h.textContent).trim() : col.dataset.col;
    };

    function updateCounts() {
      cols().forEach(function (c) {
        var n = c.querySelectorAll('.sticky[data-id]').length;
        c.querySelectorAll('[data-count]').forEach(function (el) { el.textContent = n; });
      });
    }

    function commit(sticky, fromCol, fromNext) {
      var col = sticky.closest('.col[data-col]');
      var next = sticky.nextElementSibling;
      while (next && !next.matches('.sticky[data-id]')) { next = next.nextElementSibling; }
      updateCounts();
      if (!opts.onMove) { return; }
      Promise.resolve()
        .then(function () { return opts.onMove(sticky.dataset.id, col.dataset.col, next ? next.dataset.id : null); })
        .catch(function (err) {
          fromCol.insertBefore(sticky, fromNext && fromNext.parentNode === fromCol ? fromNext : null);
          updateCounts();
          window.alert(err && err.message ? err.message : 'Could not move it.');
        });
    }

    function moveTo(sticky, col) {
      var fromCol = sticky.parentNode, fromNext = sticky.nextSibling;
      col.appendChild(sticky);
      commit(sticky, fromCol, fromNext);
      sticky.focus();
    }

    function addMenu(sticky) {
      if (sticky.querySelector(':scope > .moveto')) { return; }
      var wrap = document.createElement('div');
      wrap.className = 'moveto';
      var btn = document.createElement('button');
      btn.type = 'button';
      btn.textContent = 'Move to';
      btn.setAttribute('aria-haspopup', 'true');
      btn.setAttribute('aria-expanded', 'false');
      var menu = document.createElement('div');
      menu.className = 'moveto-menu';
      menu.hidden = true;
      function close() { menu.hidden = true; btn.setAttribute('aria-expanded', 'false'); }
      btn.addEventListener('click', function (e) {
        e.stopPropagation();
        if (!menu.hidden) { close(); return; }
        menu.replaceChildren();
        var here = sticky.closest('.col[data-col]');
        cols().forEach(function (c) {
          if (c === here) { return; }
          var b = document.createElement('button');
          b.type = 'button';
          b.textContent = colLabel(c);
          b.addEventListener('click', function (ev) { ev.stopPropagation(); close(); moveTo(sticky, c); });
          menu.appendChild(b);
        });
        menu.hidden = false;
        btn.setAttribute('aria-expanded', 'true');
        var f = menu.querySelector('button');
        if (f) { f.focus(); }
      });
      menu.addEventListener('keydown', function (e) { if (e.key === 'Escape') { e.stopPropagation(); close(); btn.focus(); } });
      document.addEventListener('click', function (e) { if (!wrap.contains(e.target)) { close(); } });
      wrap.append(btn, menu);
      wrap.addEventListener('pointerdown', function (e) { e.stopPropagation(); });
      sticky.appendChild(wrap);
    }

    function wire() { root.querySelectorAll('.sticky[data-id]').forEach(addMenu); }
    wire();

    /* pointer drag (mouse and pen; touch uses the menu so the page still scrolls) */
    var drag = null;
    root.addEventListener('pointerdown', function (e) {
      if (e.pointerType === 'touch' || e.button !== 0) { return; }
      var sticky = e.target.closest('.sticky[data-id]');
      if (!sticky || !root.contains(sticky) || e.target.closest('input, textarea, select, .moveto')) { return; }
      drag = { sticky: sticky, x: e.clientX, y: e.clientY, started: false, id: e.pointerId };
    });

    function start(e) {
      var s = drag.sticky, r = s.getBoundingClientRect();
      drag.started = true;
      drag.fromCol = s.parentNode;
      drag.fromNext = s.nextSibling;
      drag.dx = e.clientX - r.left;
      drag.dy = e.clientY - r.top;
      drag.ph = document.createElement('div');
      drag.ph.className = 'drop-ph';
      drag.ph.style.height = r.height + 'px';
      s.parentNode.insertBefore(drag.ph, s);
      s.style.width = r.width + 'px';
      s.classList.add('dragging');
    }

    root.ownerDocument.addEventListener('pointermove', function (e) {
      if (!drag || e.pointerId !== drag.id) { return; }
      if (!drag.started) {
        if (Math.abs(e.clientX - drag.x) + Math.abs(e.clientY - drag.y) < 6) { return; }
        start(e);
      }
      e.preventDefault();
      var s = drag.sticky;
      s.style.left = (e.clientX - drag.dx) + 'px';
      s.style.top = (e.clientY - drag.dy) + 'px';
      var under = document.elementFromPoint(e.clientX, e.clientY);
      var col = under && under.closest('.col[data-col]');
      cols().forEach(function (c) { c.classList.toggle('over', c === col); });
      if (!col || !root.contains(col)) { return; }
      var before = null;
      col.querySelectorAll('.sticky[data-id]').forEach(function (o) {
        if (before || o === s) { return; }
        var r = o.getBoundingClientRect();
        if (e.clientY < r.top + r.height / 2) { before = o; }
      });
      col.insertBefore(drag.ph, before);
    });

    function end(e, cancel) {
      if (!drag || e.pointerId !== drag.id) { return; }
      var d = drag;
      drag = null;
      if (!d.started) { return; }
      var s = d.sticky;
      s.classList.remove('dragging');
      s.style.left = s.style.top = s.style.width = '';
      cols().forEach(function (c) { c.classList.remove('over'); });
      if (cancel) {
        d.ph.remove();
        return;
      }
      d.ph.parentNode.insertBefore(s, d.ph);
      d.ph.remove();
      /* swallow the click that follows a drag */
      s.addEventListener('click', function (ev) { ev.stopPropagation(); ev.preventDefault(); }, { capture: true, once: true });
      if (s.parentNode !== d.fromCol || s.nextSibling !== d.fromNext) { commit(s, d.fromCol, d.fromNext); }
    }
    root.ownerDocument.addEventListener('pointerup', function (e) { end(e, false); });
    root.ownerDocument.addEventListener('pointercancel', function (e) { end(e, true); });

    return { refresh: function () { wire(); updateCounts(); } };
  }

  /* ------------------------------------------------------------ autosave */

  function statusEl() {
    var d = dialog();
    return (d && d.open && d.querySelector('[data-save-status]')) || document.querySelector('[data-save-status]');
  }
  function setStatus(text) { var el = statusEl(); if (el) { el.textContent = text; } }

  function autosave(fn, ms) {
    ms = ms || 3000;
    var timer = null, busy = false, again = false;
    async function run() {
      timer = null;
      if (busy) { again = true; return; }
      busy = true;
      try {
        await fn();
        var now = new Date();
        setStatus('Saved ' + pad(now.getHours()) + ':' + pad(now.getMinutes()));
      } catch (e) {
        setStatus('Could not save, retrying');
        again = false;
        busy = false;
        timer = setTimeout(run, ms);
        return;
      }
      busy = false;
      if (again) { again = false; run(); }
    }
    function trigger() {
      setStatus('Editing…');
      clearTimeout(timer);
      timer = setTimeout(run, ms);
    }
    trigger.flush = function () {
      if (!timer) { return Promise.resolve(); }
      clearTimeout(timer);
      return run();
    };
    trigger.pending = function () { return timer !== null || busy; };
    return trigger;
  }

  /* ------------------------------------------------------------ counter */

  function counter(input, max) {
    max = Number(max);
    input.maxLength = max;
    var out = document.createElement('span');
    out.className = 'counter';
    out.setAttribute('aria-live', 'polite');
    input.insertAdjacentElement('afterend', out);
    function update() {
      var n = Array.from(input.value).length;
      out.hidden = n < max * 0.8;
      out.textContent = n + ' / ' + max;
      out.classList.toggle('full', n >= max);
    }
    input.addEventListener('input', update);
    update();
    return out;
  }

  /* ------------------------------------------------------------ dates */

  function fmtDay(day) {
    var m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day || '');
    return m ? m[2] + '-' + m[3] + '-' + m[1].slice(2) : day;
  }

  /* ------------------------------------------------------------ declarative wiring */

  function widths(scope) {
    scope.querySelectorAll('[data-w]').forEach(function (el) {
      el.style.width = Math.max(0, Math.min(100, Number(el.dataset.w) || 0)) + '%';
    });
  }

  function counters(scope) {
    scope.querySelectorAll('input[data-max], textarea[data-max]').forEach(function (el) {
      if (!el.dataset.counted) { el.dataset.counted = '1'; counter(el, el.dataset.max); }
    });
  }

  document.addEventListener('click', function (e) {
    var t = e.target.closest('[data-modal]');
    if (t) {
      e.preventDefault();
      openModal(t.dataset.modal).catch(function (err) { window.alert(err.message); });
      return;
    }
    if (e.target.closest('#modal [data-close]')) { closeModal(); return; }
    var r = e.target.closest('[data-reveal]');
    if (r) {
      var row = r.closest('[data-row]');
      if (row) {
        var open = row.classList.toggle('open');
        r.setAttribute('aria-expanded', String(open));
      }
    }
  });

  document.addEventListener('DOMContentLoaded', function () {
    widths(document);
    counters(document);
    var d = dialog();
    if (d) {
      d.addEventListener('close', function () {
        var url = d.dataset.url;
        d.replaceChildren();
        delete d.dataset.url;
        document.dispatchEvent(new CustomEvent('cia:modal-closed', { detail: { url: url } }));
      });
      /* click on the backdrop closes */
      d.addEventListener('click', function (e) {
        if (e.target !== d) { return; }
        var r = d.getBoundingClientRect();
        if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) { closeModal(); }
      });
    }
  });

  document.addEventListener('cia:modal-opened', function (e) {
    widths(e.detail.dialog);
    counters(e.detail.dialog);
  });

  window.CIA = {
    api: api,
    openModal: openModal,
    closeModal: closeModal,
    board: board,
    autosave: autosave,
    counter: counter,
    fmtDay: fmtDay
  };
})();
