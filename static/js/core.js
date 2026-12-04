/* window.CIA: shared helpers (SPEC section 5). Owned by the scaffold.
 *
 * CIA.url(path)                   -> the app path ('/sketch/scripts') as a URL under the base path
 *                                     ('/writing/sketch/scripts' when hosted under /writing; the
 *                                     server puts it in <html data-base>). Every URL a script fetches,
 *                                     navigates to or puts in an href goes through it (or CIA.api /
 *                                     CIA.openModal, which call it). Hrefs read back from server HTML
 *                                     already carry the base; data-* attributes hold app paths.
 * CIA.api(method, path, body?)     -> Promise<parsed JSON | null>; throws Error(message) on non-2xx
 * CIA.openModal(path)              -> Promise<HTMLDialogElement>; HTML fragment into <dialog id="modal">.
 *                                     The dialog shows at once (data-state="loading", "Loading…") and
 *                                     fills when the server answers; 'cia:modal-opened' then fires once.
 *                                     A repeat open of the path still loading is ignored; a stale answer
 *                                     is dropped; on an error the dialog closes and the promise rejects.
 * CIA.closeModal()                 -> closes it; 'cia:modal-closed' fires on document (not when it is
 *                                     closed before anything was shown)
 * CIA.board(root, { onMove, actions, adjacent }) -> (actions: [{label, run(sticky)}] extra menu entries) drag and drop of .sticky[data-id] between .col[data-col],
 *                                     plus a "Move to" menu on each sticky; adjacent: true allows only the
 *                                     neighbouring column(s) as targets (the menu lists only those).
 *                                     onMove(id, col, beforeId, place): beforeId is the next card in the
 *                                     DOM; place = { before, after, top } says where it landed among the
 *                                     cards that are loaded (columns may be partly loaded, see CIA.more):
 *                                     before the next card, else after the previous one, else at the top.
 *                                     "Move to" puts the card at the top of the target column.
 *                                     A column's [data-count] is its true total: the cards in the DOM
 *                                     plus data-unloaded (cards not loaded yet).
 * CIA.more(button)                 -> loads the next page of a paged list (issue #85). Declarative:
 *                                     <button data-more="/x/more?after=…"> (templates/_more.html) fetches
 *                                     that HTML fragment and inserts its elements before the button;
 *                                     a [data-more] button in the fragment replaces this one (none = the
 *                                     end). Elements whose data-id is already in the list are skipped;
 *                                     a details[data-day] that is already there gets the new entries
 *                                     in its body. Fires 'cia:more-loaded' (detail.added) on the list.
 * CIA.moreButton(path, render)     -> the same button for a JSON list: CIA.api('GET', path) must return
 *                                     { items, next }; render(item) makes each element. null when !path.
 * CIA.autosave(fn, ms = 2000, statusEl)      -> debounced saver; call it after each change; .flush() saves now
 *                                     (resolves true when saved, false when it failed); .cancel() stops it.
 *                                     Made while a modal is open, it fires 'cia:saved' (detail.url) per save.
 * CIA.queue()                      -> { push(task) }: runs tasks one at a time in order (add boxes)
 * CIA.counter(input, max)          -> "n / max" near the limit, enforces maxlength
 * CIA.fmtDay('2026-12-01')         -> '12-01-26'
 * CIA.notice(text)                 -> in-page message (role=alert) that fades after a few seconds
 * CIA.confirmRow(anchor, text, yesLabel, onYes)
 *                                  -> inline "are you sure" row after the anchor (no window.confirm)
 * CIA.promptRow(anchor, {label, value, submit, max}, onSubmit(value))
 *                                  -> inline one-field form after the anchor (no window.prompt)
 * CIA.ui(el, name, kind, variant?) -> tags an element for themes: data-ui, data-ui-kind and
 *                                     data-variant (docs/THEMING.md); returns el. Every element
 *                                     a script creates goes through it: ui(document.createElement('p'), 'notice', 'shared')
 * CIA.state(el, token, on)         -> adds or removes one token of el's data-state
 *
 * Declarative helpers wired on every page (no inline JS needed):
 *   <button data-modal="/x/modal">  opens that modal fragment
 *   [data-close] inside the modal   closes it
 *   <i data-w="62">                 sets style.width to 62% (CSP forbids style="" attributes)
 *   [data-reveal] inside [data-row] toggles .open on the row (row actions hidden until clicked)
 *   input/textarea[data-max]        gets CIA.counter(el, data-max)
 *   <button data-star="/api/x/1/star" aria-pressed="false">
 *                                   a favourite star: POSTs {on}, keeps every button of the same
 *                                   note in step, and inside [data-only-starred] removes the
 *                                   .sticky that lost its star (columns count it in data-hidden).
 *                                   S on a focused sticky toggles its star.
 *   <button data-more="/x/more?…">  Show more: CIA.more appends the next page of the list
 */

/* Pure helpers (no DOM). Also loaded by node tests (tests/js/core.test.mjs). */
var CIACore = (function () {
  'use strict';

  /* Runs tasks one at a time, in the order they were pushed: an add box that is submitted
     again while the first one is still being sent. push(task) calls task() once the tasks
     before it have settled and returns a promise of its result. A task that fails does not
     stop the ones after it. */
  function queue() {
    var tail = Promise.resolve();
    return {
      push: function (task) {
        var p = tail.then(function () { return task(); });
        tail = p.then(function () {}, function () {});
        return p;
      }
    };
  }

  /* Which open of the shared modal may fill it. begin(path) starts one and returns its
     number, or null when that same path is already loading (a repeat click). live(n) is
     false once a later open started or cancel() ran (the dialog closed), so a stale
     response is dropped. done(n) ends loading. */
  function sequence() {
    var n = 0, loading = null;
    return {
      begin: function (path) {
        if (loading === path) { return null; }
        loading = path;
        n += 1;
        return n;
      },
      live: function (t) { return t === n && loading !== null; },
      done: function (t) { if (t === n) { loading = null; } },
      cancel: function () { n += 1; loading = null; },
      loading: function () { return loading !== null; }
    };
  }

  return { queue: queue, sequence: sequence };
})();
if (typeof module === 'object' && module.exports) { module.exports = CIACore; }

(function () {
  'use strict';
  if (typeof document === 'undefined') { return; }


  /* ------------------------------------------------------------ theme tags (docs/THEMING.md) */

  function ui(e, name, kind, variant) {
    e.setAttribute('data-ui', name);
    e.setAttribute('data-ui-kind', kind);
    if (variant) { e.setAttribute('data-variant', variant); }
    return e;
  }

  function state(e, token, on) {
    var list = (e.getAttribute('data-state') || '').split(' ').filter(Boolean);
    var i = list.indexOf(token);
    if (on && i < 0) { list.push(token); }
    if (!on && i >= 0) { list.splice(i, 1); }
    if (list.length) { e.setAttribute('data-state', list.join(' ')); } else { e.removeAttribute('data-state'); }
    return e;
  }

  /* ------------------------------------------------------------ base path (the one URL helper) */

  var BASE = document.documentElement.getAttribute('data-base') || '';

  function url(path) {
    path = String(path);
    return path.charAt(0) === '/' && path.charAt(1) !== '/' && path.charAt(1) !== '\\' ? BASE + path : path;
  }

  async function api(method, path, body) {
    var opts = {
      method: method.toUpperCase(),
      credentials: 'same-origin',
      headers: { 'X-CIA': '1', 'Accept': 'application/json' }
    };
    if (body !== undefined) {
      opts.headers['Content-Type'] = 'application/json';
      opts.body = JSON.stringify(body);
    }
    var res = await fetch(url(path), opts);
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

  /* The dialog shows at once with data-state="loading" and fills when the server answers.
     Only the latest open may fill it (a stale answer is dropped); a repeat open of the path
     that is loading is ignored; closing it while loading (Escape) discards the answer.
     'cia:modal-opened' fires once, after the real content is in. */
  var opening = CIACore.sequence();
  var shownAt = 0;
  var filled = null;

  function setLoading(d, on) {
    state(d, 'loading', on);
    if (on) { d.setAttribute('aria-busy', 'true'); } else { d.removeAttribute('aria-busy'); }
  }

  async function openModal(path) {
    var d = dialog();
    var turn = opening.begin(path);
    if (turn === null) { return d; }
    d.dataset.url = path;
    setLoading(d, true);
    var wait = ui(document.createElement('p'), 'meta', 'shared');
    wait.className = 'meta';
    wait.setAttribute('role', 'status');
    wait.textContent = 'Loading…';
    d.replaceChildren(wait);
    if (!d.open) { d.showModal(); shownAt = Date.now(); }
    var html;
    try {
      var res = await fetch(url(path), { credentials: 'same-origin', headers: { 'X-CIA': '1', 'Accept': 'text/html' } });
      if (!res.ok) { throw new Error('Could not open (' + res.status + ')'); }
      html = await res.text();
    } catch (err) {
      if (!opening.live(turn)) { return d; }
      closeModal();
      throw err;
    }
    if (!opening.live(turn)) { return d; }
    opening.done(turn);
    setLoading(d, false);
    d.innerHTML = html;
    filled = path;
    var first = d.querySelector('[autofocus], input, textarea, select, button');
    if (first) { first.focus(); }
    document.dispatchEvent(new CustomEvent('cia:modal-opened', { detail: { url: path, dialog: d } }));
    return d;
  }

  function closeModal() {
    var d = dialog();
    if (d && d.open) { d.close(); }
  }

  /* ------------------------------------------------------------ notices and inline prompts (no browser dialogs) */

  function notice(text) {
    var host = document.getElementById('cia-notices');
    if (!host) {
      host = ui(document.createElement('div'), 'notice-stack', 'shared');
      host.id = 'cia-notices';
      host.setAttribute('role', 'alert');
      document.body.appendChild(host);
    }
    var n = ui(document.createElement('p'), 'notice', 'shared');
    n.className = 'cia-notice';
    n.textContent = text;
    host.appendChild(n);
    setTimeout(function () { n.remove(); }, 6000);
  }

  function inlineRow(anchor, tag, name, kind) {
    var old = document.querySelector('.inrow[data-for="' + (anchor.id || '') + '"]');
    document.querySelectorAll('.inrow').forEach(function (r) { r.remove(); });
    if (old && anchor.id) { return null; }
    var row = ui(document.createElement(tag), name, kind);
    row.className = 'inrow';
    if (anchor.id) { row.dataset.for = anchor.id; }
    anchor.insertAdjacentElement('afterend', row);
    row.addEventListener('keydown', function (e) {
      if (e.key === 'Escape') { e.stopPropagation(); row.remove(); anchor.focus(); }
    });
    return row;
  }

  function confirmRow(anchor, text, yesLabel, onYes) {
    var row = inlineRow(anchor, 'div', 'inline-confirm', 'shared');
    if (!row) { return; }
    row.setAttribute('role', 'group');
    var msg = ui(document.createElement('span'), 'inline-confirm-text', 'shared');
    msg.textContent = text;
    var yes = ui(document.createElement('button'), 'button', 'shared', 'small danger');
    yes.type = 'button';
    yes.className = 'btn sm danger';
    yes.textContent = yesLabel || 'Yes';
    var no = ui(document.createElement('button'), 'button', 'shared', 'small');
    no.type = 'button';
    no.className = 'btn sm';
    no.textContent = 'Cancel';
    yes.addEventListener('click', function () { row.remove(); onYes(); });
    no.addEventListener('click', function () { row.remove(); anchor.focus(); });
    row.append(msg, yes, no);
    no.focus();
  }

  function promptRow(anchor, o, onSubmit) {
    var row = inlineRow(anchor, 'form', 'inline-prompt', 'shared');
    if (!row) { return; }
    var label = ui(document.createElement('label'), 'field-label', 'shared');
    label.textContent = o.label || '';
    var input = ui(document.createElement('input'), 'field', 'shared');
    input.className = 'field';
    input.type = 'text';
    input.value = o.value || '';
    if (o.max) { input.maxLength = o.max; }
    label.append(' ', input);
    var ok = ui(document.createElement('button'), 'button', 'shared', 'small primary');
    ok.type = 'submit';
    ok.className = 'btn sm primary';
    ok.textContent = o.submit || 'Save';
    var no = ui(document.createElement('button'), 'button', 'shared', 'small');
    no.type = 'button';
    no.className = 'btn sm';
    no.textContent = 'Cancel';
    no.addEventListener('click', function () { row.remove(); anchor.focus(); });
    row.addEventListener('submit', function (e) {
      e.preventDefault();
      row.remove();
      onSubmit(input.value);
    });
    row.append(label, ok, no);
    input.focus();
    input.select();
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

    /* Bundles (core::bundles): a bundled column shows today's cards, then piles. A pile is a
       button that fetches its contents when opened: a month opens into day piles, a day
       into cards. What a pile holds sits right after it in the column, each node tagged
       data-in="<the keys of the piles it is inside>", so closing it removes exactly those. */
    var grouped = root.dataset.group === 'bundles';
    function isCard(n) { return n.matches('.sticky[data-id]'); }
    function tagIn(nodes, value) {
      var nested = value.split(' ').some(function (k) { return k.length === 7; });
      nodes.forEach(function (n) { n.dataset.in = value; n.classList.toggle('nested', nested); });
    }
    function inside(btn) {
      var key = btn.dataset.bundleKey, out = [], n = btn.nextElementSibling;
      while (n && n.dataset.in && n.dataset.in.split(' ').indexOf(key) >= 0) { out.push(n); n = n.nextElementSibling; }
      return out;
    }
    function unloaded(col, delta) {
      var left = Math.max(0, (Number(col.dataset.unloaded) || 0) + delta);
      if (left) { col.dataset.unloaded = left; } else { delete col.dataset.unloaded; }
    }
    async function openBundle(btn) {
      if (btn.dataset.busy) { return; }
      btn.dataset.busy = '1';
      state(btn, 'loading', true);
      try {
        var res = await fetch(url(btn.dataset.bundle), { credentials: 'same-origin', headers: { 'X-CIA': '1', 'Accept': 'text/html' } });
        if (!res.ok) { throw new Error('Could not open it (' + res.status + ')'); }
        var t = document.createElement('template');
        t.innerHTML = await res.text();
        var nodes = Array.prototype.slice.call(t.content.children);
        tagIn(nodes, (btn.dataset.in ? btn.dataset.in + ' ' : '') + btn.dataset.bundleKey);
        var col = btn.parentNode, anchor = btn.nextSibling;
        nodes.forEach(function (n) { col.insertBefore(n, anchor); });
        btn.setAttribute('aria-expanded', 'true');
        state(btn, 'open', true);
        unloaded(col, -nodes.filter(isCard).length);
        nodes.forEach(function (n) { widths(n); counters(n); });
        wire();
        updateCounts();
      } catch (err) {
        notice(err && err.message ? err.message : 'Could not open it.');
      } finally {
        delete btn.dataset.busy;
        state(btn, 'loading', false);
      }
    }
    function closeBundle(btn) {
      var gone = inside(btn);
      gone.forEach(function (n) { n.remove(); });
      unloaded(btn.parentNode, gone.filter(isCard).length);
      btn.setAttribute('aria-expanded', 'false');
      state(btn, 'open', false);
      updateCounts();
    }
    root.addEventListener('click', function (e) {
      var b = e.target.closest('.bundle[data-bundle]');
      if (!b || !root.contains(b)) { return; }
      if (b.getAttribute('aria-expanded') === 'true') { closeBundle(b); } else { openBundle(b); }
    });
    /* A card that moved belongs under another date group or inside a pile: fetch the board
       again and reopen the piles that were open. */
    function reload() {
      var open = Array.prototype.map.call(root.querySelectorAll('.bundle[aria-expanded="true"]'), function (b) {
        return [b.closest('.col[data-col]').dataset.col, b.dataset.bundleKey];
      });
      return fetch(location.href, { credentials: 'same-origin', headers: { 'Accept': 'text/html' } }).then(function (res) {
        if (!res.ok) { throw new Error('reload'); }
        return res.text();
      }).then(function (html) {
        var fresh = new DOMParser().parseFromString(html, 'text/html').getElementById(root.id);
        if (!fresh) { throw new Error('reload'); }
        root.replaceChildren.apply(root, Array.prototype.slice.call(fresh.children).map(function (n) { return document.importNode(n, true); }));
        widths(root);
        counters(root);
        wire();
        updateCounts();
        return open.reduce(function (p, o) {
          return p.then(function () {
            var b = root.querySelector('.col[data-col="' + o[0] + '"] > .bundle[data-bundle-key="' + o[1] + '"]');
            return b ? openBundle(b) : null;
          });
        }, Promise.resolve());
      }).catch(function () { location.reload(); });
    }

    /* The true total: the cards in the DOM plus the ones not loaded yet. */
    function updateCounts() {
      cols().forEach(function (c) {
        var n = c.querySelectorAll('.sticky[data-id]').length + (Number(c.dataset.unloaded) || 0);
        /* with the Starred filter on, data-hidden is what it holds back: "3 of 12" */
        var text = c.dataset.hidden === undefined ? n : n + ' of ' + (n + Number(c.dataset.hidden));
        c.querySelectorAll('[data-count]').forEach(function (el) { el.textContent = text; });
      });
    }

    /* The nearest card before or after `sticky` in its column. */
    function neighbour(sticky, dir) {
      var n = sticky[dir];
      while (n && !n.matches('.sticky[data-id]')) { n = n[dir]; }
      return n;
    }

    /* With opts.adjacent a sticky may only land in its own column or a neighbouring one. */
    function allowed(from, to) {
      if (!opts.adjacent || from === to) { return true; }
      var list = cols();
      return Math.abs(list.indexOf(from) - list.indexOf(to)) === 1;
    }

    function commit(sticky, fromCol, fromNext) {
      var col = sticky.closest('.col[data-col]');
      var next = neighbour(sticky, 'nextElementSibling');
      var prev = neighbour(sticky, 'previousElementSibling');
      /* before the next loaded card; else right after the previous one (more may follow
         unloaded); else the column shows no other card: the top */
      var place = {
        before: next ? next.dataset.id : null,
        after: !next && prev ? prev.dataset.id : null,
        top: !next && !prev
      };
      updateCounts();
      if (!opts.onMove) { return; }
      Promise.resolve()
        .then(function () { return opts.onMove(sticky.dataset.id, col.dataset.col, place.before, place); })
        .then(function () { if (grouped) { reload(); } })
        .catch(function (err) {
          fromCol.insertBefore(sticky, fromNext && fromNext.parentNode === fromCol ? fromNext : null);
          updateCounts();
          notice(err && err.message ? err.message : 'Could not move it.');
        });
    }

    /* "Move to" lands at the top of the target column (the rest of it may not be loaded). */
    function moveTo(sticky, col) {
      var fromCol = sticky.parentNode, fromNext = sticky.nextSibling;
      col.insertBefore(sticky, col.querySelector(':scope > .sticky[data-id], :scope > [data-more]'));
      commit(sticky, fromCol, fromNext);
      sticky.focus();
    }

    /* Each sticky gets only its "Move to" button up front; the list is built when it is
       opened. The handlers are delegated: one set per board, none per sticky. */
    function addMenu(sticky) {
      if (sticky.querySelector(':scope > .moveto')) { return; }
      var wrap = ui(document.createElement('div'), 'move-menu', 'shared');
      wrap.className = 'moveto';
      var btn = ui(document.createElement('button'), 'move-menu-toggle', 'shared');
      btn.type = 'button';
      btn.className = 'moveto-toggle';
      btn.textContent = 'Move to';
      btn.setAttribute('aria-haspopup', 'true');
      btn.setAttribute('aria-expanded', 'false');
      wrap.appendChild(btn);
      sticky.appendChild(wrap);
    }

    function closeMenu(wrap) {
      var menu = wrap.querySelector(':scope > .moveto-menu');
      if (menu) { menu.hidden = true; }
      wrap.querySelector(':scope > .moveto-toggle').setAttribute('aria-expanded', 'false');
    }

    function openMenu(wrap) {
      var sticky = wrap.parentNode, btn = wrap.querySelector(':scope > .moveto-toggle');
      var menu = wrap.querySelector(':scope > .moveto-menu');
      if (!menu) {
        menu = ui(document.createElement('div'), 'move-menu-list', 'shared');
        menu.className = 'moveto-menu';
        wrap.appendChild(menu);
      }
      menu.replaceChildren();
      var here = sticky.closest('.col[data-col]');
      cols().forEach(function (c) {
        if (c === here || !allowed(here, c)) { return; }
        var b = ui(document.createElement('button'), 'move-menu-item', 'shared');
        b.type = 'button';
        b.textContent = colLabel(c);
        b.ciaRun = function () { moveTo(sticky, c); };
        menu.appendChild(b);
      });
      (opts.actions || []).forEach(function (a) {
        var b = ui(document.createElement('button'), 'move-menu-item', 'shared', 'extra');
        b.type = 'button';
        b.className = 'extra';
        b.textContent = a.label;
        b.ciaRun = function () { a.run(sticky); };
        menu.appendChild(b);
      });
      menu.hidden = false;
      btn.setAttribute('aria-expanded', 'true');
      var f = menu.querySelector('button');
      if (f) { f.focus(); }
    }

    function closeMenusOutside(target) {
      root.querySelectorAll('.moveto-menu:not([hidden])').forEach(function (m) {
        if (!m.parentNode.contains(target)) { closeMenu(m.parentNode); }
      });
    }
    root.addEventListener('click', function (e) {
      var wrap = e.target.closest('.moveto');
      if (!wrap || !root.contains(wrap)) { return; }
      /* the sticky under it must not open, nor a [data-modal] handler on the document run */
      e.stopPropagation();
      closeMenusOutside(e.target);
      var item = e.target.closest('.moveto-menu > button');
      if (item) {
        closeMenu(wrap);
        if (item.ciaRun) { item.ciaRun(); }
        return;
      }
      if (!e.target.closest('.moveto-toggle')) { return; }
      var menu = wrap.querySelector(':scope > .moveto-menu');
      if (menu && !menu.hidden) { closeMenu(wrap); } else { openMenu(wrap); }
    });
    root.addEventListener('keydown', function (e) {
      if (e.key !== 'Escape' || !e.target.closest('.moveto-menu')) { return; }
      var wrap = e.target.closest('.moveto');
      e.stopPropagation();
      closeMenu(wrap);
      wrap.querySelector(':scope > .moveto-toggle').focus();
    });
    /* a click anywhere else closes an open menu (clicks inside one stop at the root) */
    document.addEventListener('click', function (e) { closeMenusOutside(e.target); });

    function wire() { root.querySelectorAll('.sticky[data-id]').forEach(addMenu); }
    wire();
    /* a card lost its star while only starred cards are shown */
    root.addEventListener('cia:star-removed', updateCounts);
    /* a page of cards came in through Show more: fewer are left to load */
    root.addEventListener('cia:more-loaded', function (e) {
      var col = e.target.closest && e.target.closest('.col[data-col]');
      if (col) {
        var got = e.detail.added.filter(function (n) { return n.matches('.sticky[data-id]'); }).length;
        /* a bundled column still has its piles to load after the last page of a group */
        var left = e.detail.next || col.hasAttribute('data-bundled') ? Math.max(0, (Number(col.dataset.unloaded) || 0) - got) : 0;
        if (left) { col.dataset.unloaded = left; } else { delete col.dataset.unloaded; }
        /* more cards of an opened pile belong to that pile too */
        var fresh = e.detail.added.concat(e.detail.next ? [e.detail.next] : []);
        var prev = fresh[0] && fresh[0].previousElementSibling;
        if (prev && prev.dataset.in && !prev.matches('.bundle')) { tagIn(fresh, prev.dataset.in); }
      }
      wire();
      updateCounts();
    });

    /* pointer drag (mouse and pen; touch uses the menu so the page still scrolls) */
    var drag = null;
    root.addEventListener('pointerdown', function (e) {
      if (e.pointerType === 'touch' || e.button !== 0) { return; }
      var sticky = e.target.closest('.sticky[data-id]');
      if (!sticky || !root.contains(sticky) || e.target.closest('input, textarea, select, .moveto, .star')) { return; }
      drag = { sticky: sticky, x: e.clientX, y: e.clientY, started: false, id: e.pointerId };
    });

    function start(e) {
      var s = drag.sticky, r = s.getBoundingClientRect();
      drag.started = true;
      drag.fromCol = s.parentNode;
      drag.fromNext = s.nextSibling;
      drag.x0 = e.clientX;
      drag.y0 = e.clientY;
      drag.ph = ui(document.createElement('div'), 'drop-placeholder', 'shared');
      drag.ph.className = 'drop-ph';
      drag.ph.style.height = r.height + 'px';
      s.parentNode.insertBefore(drag.ph, s);
      /* fixed where it was; frame() then only moves it with a transform */
      s.style.left = r.left + 'px';
      s.style.top = r.top + 'px';
      s.style.width = r.width + 'px';
      s.classList.add('dragging');
      state(s, 'dragging', true);
      drag.over = null;
    }

    /* Puts the gap at `ref` in `parent`, unless it is already there. */
    function placeGap(parent, ref) {
      if (drag.ph.parentNode !== parent || drag.ph.nextSibling !== ref) { parent.insertBefore(drag.ph, ref); }
    }

    /* One update per animation frame for the latest pointer position: reads first
       (what is under the pointer, the cards' boxes), then writes. */
    function frame() {
      var d = drag;
      if (!d || !d.started) { return; }
      d.raf = 0;
      var x = d.cx, y = d.cy, s = d.sticky;
      var under = document.elementFromPoint(x, y);
      var col = under && under.closest('.col[data-col]');
      var home = false;
      if (col && !allowed(d.fromCol, col)) {
        /* not a target: the gap goes back where the sticky came from, so a drop here moves nothing */
        col = null;
        home = true;
      }
      var target = col && root.contains(col) ? col : null;
      var before = null;
      if (target) {
        var cards = target.querySelectorAll('.sticky[data-id]');
        for (var i = 0; i < cards.length && !before; i++) {
          if (cards[i] === s) { continue; }
          var r = cards[i].getBoundingClientRect();
          if (y < r.top + r.height / 2) { before = cards[i]; }
        }
      }
      s.style.transform = 'translate(' + (x - d.x0) + 'px, ' + (y - d.y0) + 'px)';
      if (home) { placeGap(s.parentNode, s); }
      if (col !== d.over) {
        if (d.over) { d.over.classList.remove('over'); state(d.over, 'over', false); }
        if (col && cols().indexOf(col) >= 0) { col.classList.add('over'); state(col, 'over', true); }
        d.over = col;
      }
      /* below the last loaded card the gap stays above Show more */
      if (target) { placeGap(target, before || target.querySelector(':scope > [data-more]')); }
    }

    root.ownerDocument.addEventListener('pointermove', function (e) {
      if (!drag || e.pointerId !== drag.id) { return; }
      if (!drag.started) {
        if (Math.abs(e.clientX - drag.x) + Math.abs(e.clientY - drag.y) < 6) { return; }
        start(e);
      }
      e.preventDefault();
      drag.cx = e.clientX;
      drag.cy = e.clientY;
      if (!drag.raf) { drag.raf = requestAnimationFrame(frame); }
    });

    function end(e, cancel) {
      if (!drag || e.pointerId !== drag.id) { return; }
      var d = drag;
      if (d.started && d.raf) {
        /* the drop lands where the last move pointed */
        cancelAnimationFrame(d.raf);
        if (!cancel) { frame(); }
      }
      drag = null;
      if (!d.started) { return; }
      var s = d.sticky;
      s.classList.remove('dragging');
      state(s, 'dragging', false);
      s.style.left = s.style.top = s.style.width = s.style.transform = '';
      if (d.over) { d.over.classList.remove('over'); state(d.over, 'over', false); }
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

    return { refresh: function () { if (grouped) { reload(); } else { wire(); updateCounts(); } } };
  }

  /* ------------------------------------------------------------ Show more (issue #85) */

  function moreButton(path, render) {
    if (!path) { return null; }
    var b = ui(document.createElement('button'), 'show-more', 'shared');
    b.type = 'button';
    b.className = 'btn more';
    b.textContent = 'Show more';
    b.dataset.more = path;
    if (render) { b.ciaRender = render; }
    return b;
  }

  /* Puts `node` into `host` before `anchor`, unless the list already has it (a card moved
     in while paging, a row added on this page). A day group split across pages is joined. */
  function addPaged(host, node, anchor, added) {
    var key = node.getAttribute('data-id');
    if (key !== null && host.querySelector(':scope > [data-id="' + CSS.escape(key) + '"]')) { return; }
    var day = node.matches('details[data-day]') ? node.getAttribute('data-day') : null;
    var same = day && host.querySelector(':scope > details[data-day="' + CSS.escape(day) + '"]');
    if (same) {
      var into = same.querySelector('[data-ui="day-group-body"]');
      var from = node.querySelector('[data-ui="day-group-body"]');
      if (into && from) {
        var tail = into.querySelector(':scope > [data-more]');
        Array.prototype.slice.call(from.children).forEach(function (c) { addPaged(into, c, tail, added); });
      }
      return;
    }
    host.insertBefore(node, anchor);
    added.push(node);
  }

  async function more(btn) {
    if (btn.dataset.busy) { return; }
    btn.dataset.busy = '1';
    btn.disabled = true;
    state(btn, 'loading', true);
    var host = btn.parentNode, render = btn.ciaRender;
    try {
      var nodes, next = null;
      if (render) {
        var r = await api('GET', btn.dataset.more);
        nodes = (r.items || []).map(render);
        next = moreButton(r.next, render);
      } else {
        var res = await fetch(url(btn.dataset.more), { credentials: 'same-origin', headers: { 'X-CIA': '1', 'Accept': 'text/html' } });
        if (!res.ok) { throw new Error('Could not load more (' + res.status + ')'); }
        var t = document.createElement('template');
        t.innerHTML = await res.text();
        nodes = Array.prototype.slice.call(t.content.children).filter(function (n) {
          if (n.matches('[data-more]')) { next = n; return false; }
          return true;
        });
      }
      var added = [];
      nodes.forEach(function (n) { addPaged(host, n, btn, added); });
      if (next) { btn.replaceWith(next); } else { btn.remove(); }
      added.forEach(function (n) { widths(n); counters(n); });
      host.dispatchEvent(new CustomEvent('cia:more-loaded', { bubbles: true, detail: { added: added, next: next } }));
      /* keyboard users keep their place: focus moves to the new button (or the first new row) */
      if (document.activeElement === document.body || !document.activeElement) {
        var f = next || added[0];
        if (f && f.focus) { f.focus({ preventScroll: true }); }
      }
    } catch (err) {
      delete btn.dataset.busy;
      btn.disabled = false;
      state(btn, 'loading', false);
      notice(err && err.message ? err.message : 'Could not load more.');
    }
  }

  /* ------------------------------------------------------------ autosave */

  function statusEl() {
    var d = dialog();
    return (d && d.open && d.querySelector('[data-save-status]')) || document.querySelector('[data-save-status]');
  }
  /* kind: 'saved' (green check), 'saving' (yellow dots) or 'error' (red cross); the badge is
     drawn by CSS from data-state, the text is what a screen reader hears. */
  function setStatus(kind, text, own) {
    var el = own || statusEl();
    if (!el) { return; }
    /* called on every keystroke: write only when it changes */
    var now = (el.getAttribute('data-state') || '').split(' ');
    if (el.textContent === text && now.indexOf(kind) >= 0) { return; }
    el.textContent = text;
    ['saved', 'saving', 'error'].forEach(function (k) { state(el, k, k === kind); });
  }

  /* `own`: the status element to update, for a page with several savers (else the open
     modal's, else the page's first). flush() saves now (or waits for the save in flight)
     and resolves to true when it saved, false when it failed (it retries on its own).
     cancel() stops it for good. A saver made for an open modal fires 'cia:saved'
     (detail.url: that modal's path) on document after each save. */
  function autosave(fn, ms, own) {
    ms = ms || 2000;
    var d = dialog();
    var where = d && d.open ? d.dataset.url : null;
    var timer = null, running = null, again = false, stopped = false;
    function run() {
      timer = null;
      if (running) { again = true; return running; }
      running = Promise.resolve().then(fn).then(function () { return true; }, function () { return false; }).then(function (ok) {
        running = null;
        if (stopped) { return ok; }
        if (!ok) {
          setStatus('error', 'Not saved, retrying', own);
          again = false;
          timer = setTimeout(run, ms);
          return false;
        }
        if (where) { document.dispatchEvent(new CustomEvent('cia:saved', { detail: { url: where } })); }
        if (again) { again = false; return run(); }
        /* typed again while it was saving: still not all saved */
        if (!timer) { setStatus('saved', 'Saved', own); }
        return true;
      });
      return running;
    }
    function trigger() {
      if (stopped) { return; }
      setStatus('saving', 'Saving…', own);
      clearTimeout(timer);
      timer = setTimeout(run, ms);
    }
    trigger.flush = function () {
      if (timer) {
        clearTimeout(timer);
        return run();
      }
      return running || Promise.resolve(true);
    };
    trigger.pending = function () { return timer !== null || running !== null; };
    trigger.cancel = function () {
      stopped = true;
      clearTimeout(timer);
      timer = null;
    };
    return trigger;
  }

  /* ------------------------------------------------------------ counter */

  function counter(input, max) {
    /* Calling it again on the same input only changes the limit. */
    if (input.ciaSetMax) {
      input.ciaSetMax(Number(max));
      return input.ciaCounter;
    }
    max = Number(max);
    var out = ui(document.createElement('span'), 'counter', 'shared');
    out.className = 'counter';
    out.setAttribute('aria-live', 'polite');
    input.insertAdjacentElement('afterend', out);
    function update() {
      var n = Array.from(input.value).length;
      out.hidden = n < max * 0.8;
      out.textContent = n + ' / ' + max;
      out.classList.toggle('full', n >= max);
      state(out, 'full', n >= max);
    }
    input.ciaCounter = out;
    input.ciaSetMax = function (m) { max = m; input.maxLength = m; update(); };
    input.addEventListener('input', update);
    input.ciaSetMax(max);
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

  /* ------------------------------------------------------------ stars */

  /* Every star button of one note (its sticky, its modal) shows the same state. */
  function markStar(url, on) {
    document.querySelectorAll('button[data-star="' + url + '"]').forEach(function (b) {
      b.setAttribute('aria-pressed', String(on));
    });
  }

  /* Where only starred notes are shown, a note that lost its star leaves the view. */
  function sweepStar(url) {
    document.querySelectorAll('[data-only-starred] .sticky > button[data-star="' + url + '"]').forEach(function (b) {
      var card = b.parentNode, host = card.parentNode;
      var col = card.closest('.col[data-col]');
      var next = card.nextElementSibling;
      if (col && col.dataset.hidden !== undefined) { col.dataset.hidden = Number(col.dataset.hidden) + 1; }
      card.remove();
      host.dispatchEvent(new CustomEvent('cia:star-removed', { bubbles: true }));
      if (next && next.matches('.sticky') && !document.querySelector('#modal[open]')) { next.focus(); }
    });
  }

  function toggleStar(btn) {
    var url = btn.dataset.star;
    var on = btn.getAttribute('aria-pressed') !== 'true';
    markStar(url, on);
    return api('POST', url, { on: on }).then(function () {
      if (!on) { sweepStar(url); }
    }, function (err) {
      markStar(url, !on);
      notice(err && err.message ? err.message : 'Could not change the star.');
    });
  }

  document.addEventListener('keydown', function (e) {
    if (e.metaKey || e.ctrlKey || e.altKey || !e.target.matches) { return; }
    var t = e.target;
    var card = t.matches('.sticky') ? t : (t.matches('.sticky > a') ? t.parentNode : null);
    if (!card) { return; }
    if (e.key === 's' || e.key === 'S') {
      var b = card.querySelector(':scope > button[data-star]');
      if (b) { e.preventDefault(); toggleStar(b); }
    } else if ((e.key === 'Enter' || e.key === ' ') && t.matches('[role="button"][data-modal]')) {
      /* a sticky on the wall is a div that acts as a button (it holds the star button) */
      e.preventDefault();
      openModal(t.dataset.modal).catch(function (err) { notice(err.message); });
    }
  });

  document.addEventListener('click', function (e) {
    var star = e.target.closest('button[data-star]');
    if (star) {
      e.preventDefault();
      toggleStar(star);
      return;
    }
    var m = e.target.closest('button[data-more]');
    if (m) {
      e.preventDefault();
      more(m);
      return;
    }
    var t = e.target.closest('[data-modal]');
    if (t) {
      e.preventDefault();
      openModal(t.dataset.modal).catch(function (err) { notice(err.message); });
      return;
    }
    if (e.target.closest('#modal [data-close]')) { closeModal(); return; }
    var r = e.target.closest('[data-reveal]');
    if (r) {
      var row = r.closest('[data-row]');
      if (row) {
        var open = row.classList.toggle('open');
        state(row, 'open', open);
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
        /* 'cia:modal-closed' names what was shown; closed while still loading, nothing was */
        var was = filled;
        filled = null;
        /* already opened again (the close event comes a moment after close()) */
        if (!d.open) {
          opening.cancel();
          setLoading(d, false);
          d.replaceChildren();
          delete d.dataset.url;
        }
        if (was) { document.dispatchEvent(new CustomEvent('cia:modal-closed', { detail: { url: was } })); }
      });
      /* click on the backdrop closes (not the second click of the double click that opened it) */
      d.addEventListener('click', function (e) {
        if (e.target !== d || Date.now() - shownAt < 500) { return; }
        var r = d.getBoundingClientRect();
        if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) { closeModal(); }
      });
    }
  });

  document.addEventListener('cia:modal-opened', function (e) {
    widths(e.detail.dialog);
    counters(e.detail.dialog);
  });

  /* a select that is its form's only control (the board's Group menu) submits on change */
  document.addEventListener('change', function (e) {
    var s = e.target.closest && e.target.closest('select[data-autosubmit]');
    if (s && s.form) { s.form.submit(); }
  });

  window.CIA = {
    url: url,
    api: api,
    openModal: openModal,
    closeModal: closeModal,
    board: board,
    more: more,
    moreButton: moreButton,
    autosave: autosave,
    counter: counter,
    fmtDay: fmtDay,
    notice: notice,
    confirmRow: confirmRow,
    promptRow: promptRow,
    ui: ui,
    state: state,
    queue: CIACore.queue
  };
})();
