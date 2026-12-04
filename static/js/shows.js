(function () {
  'use strict';

  /* ---- Pure logic (also loaded by node tests); wording matches templates/shows/_show.html. */
  function plural(n, word) { return n + ' ' + word + (n === 1 ? '' : 's'); }
  /* "3 pages" -> 3 (0 if it is not that) */
  function pagesIn(text) { var m = /^\s*(\d+) pages?\s*$/.exec(text || ''); return m ? parseInt(m[1], 10) : 0; }
  function sumPages(texts) { return texts.reduce(function (n, t) { return n + pagesIn(t); }, 0); }
  /* the run sheet's total row: a page is a minute */
  function totalLabels(pages) {
    return { title: 'Running time, about ' + plural(pages, 'minute'), len: plural(pages, 'page') };
  }
  /* ids that stay after taking one out */
  function without(ids, id) { return ids.filter(function (i) { return i !== id; }); }
  /* a poll runs only while the tab is showing */
  function shouldPoll(hidden) { return !hidden; }

  var ShowsLogic = {
    plural: plural, pagesIn: pagesIn, sumPages: sumPages, totalLabels: totalLabels,
    without: without, shouldPoll: shouldPoll
  };
  if (typeof module === 'object' && module.exports) { module.exports = ShowsLogic; }
  if (typeof document === 'undefined') { return; }

  function pad(n) { return (n < 10 ? '0' : '') + n; }
  function reload() { window.location.reload(); }

  /* ------------------------------------------------------------ shows page */
  var root = document.getElementById('shows');
  if (root) {
    var err = document.getElementById('show-error');
    var fail = function (e) {
      err.textContent = e && e.message ? e.message : 'Something went wrong.';
      err.hidden = false;
    };
    var nameInput = document.getElementById('show-name');
    CIA.counter(nameInput, parseInt(nameInput.dataset.max, 10) || 255);

    document.getElementById('show-add').addEventListener('submit', function (e) {
      e.preventDefault();
      var name = nameInput.value.trim();
      if (!name) { fail(new Error('Give the show a name first.')); return; }
      var day = document.getElementById('show-day').value;
      CIA.api('POST', '/api/shows', { name: name, show_day: day || null }).then(reload, fail);
    });

    var dragging = null;
    root.addEventListener('click', function (e) {
      var show = e.target.closest('.show');
      if (!show) { return; }
      var id = show.dataset.show;
      if (e.target.closest('[data-remove]')) {
        removeLine(show, e.target.closest('.line'));
      } else if (e.target.closest('[data-add]')) {
        var sel = show.querySelector('[data-add-select]');
        if (!sel.value) { return; }
        CIA.api('POST', '/api/shows/' + id + '/scripts', { script_id: parseInt(sel.value, 10) }).then(reload, fail);
      } else if (e.target.closest('[data-up]') || e.target.closest('[data-down]')) {
        var ln = e.target.closest('.line');
        var up = !!e.target.closest('[data-up]');
        var other = up ? ln.previousElementSibling : ln.nextElementSibling;
        if (!other || !other.classList.contains('line')) { return; }
        track(show);
        if (up) { ln.parentNode.insertBefore(ln, other); } else { ln.parentNode.insertBefore(other, ln); }
        renumber(show);
        e.target.closest('button').focus();
        reorder(show);
      } else if (e.target.closest('[data-rename]')) {
        var rf = show.querySelector('[data-rename-form]');
        rf.hidden = false;
        rf.elements.name.focus();
      } else if (e.target.closest('[data-rename-done]')) {
        doneRename(show.querySelector('[data-rename-form]'));
      } else if (e.target.closest('[data-delete]')) {
        var del = e.target.closest('[data-delete]');
        if (!del.dataset.armed) {
          var was = del.textContent;
          del.dataset.armed = '1';
          del.textContent = 'Delete "' + show.dataset.name + '"? Press again (the scripts stay)';
          var reset = function () { delete del.dataset.armed; del.textContent = was; del.removeEventListener('blur', reset); };
          del.addEventListener('blur', reset);
          setTimeout(reset, 6000);
          return;
        }
        CIA.api('DELETE', '/api/shows/' + id).then(reload, fail);
      }
    });

    /* With many scripts the "Add a script" menu is a search: 30 matches at a time
       (CIA.moreButton for the rest), each with its own Add button. */
    var searchTimer = null;
    root.addEventListener('input', function (e) {
      var box = e.target.closest('[data-add-search]');
      if (!box) { return; }
      var show = box.closest('.show');
      var out = show.querySelector('[data-add-results]');
      var render = function (item) {
        var row = CIA.ui(document.createElement('div'), 'record-row', 'shared');
        row.dataset.id = item.id;
        var label = CIA.ui(document.createElement('span'), 'record-title', 'shared');
        label.textContent = item.title;
        var small = CIA.ui(document.createElement('small'), 'record-detail', 'shared');
        small.textContent = item.stage;
        label.appendChild(small);
        var add = CIA.ui(document.createElement('button'), 'button', 'shared', 'small');
        add.type = 'button';
        add.className = 'btn sm';
        add.textContent = 'Add';
        add.setAttribute('aria-label', 'Add ' + item.title);
        add.addEventListener('click', function () {
          CIA.api('POST', '/api/shows/' + show.dataset.show + '/scripts', { script_id: item.id }).then(reload, fail);
        });
        row.append(label, add);
        return row;
      };
      clearTimeout(searchTimer);
      searchTimer = setTimeout(function () {
        var q = box.value.trim();
        if (!q) { out.replaceChildren(); out.hidden = true; return; }
        CIA.api('GET', '/api/shows/' + show.dataset.show + '/candidates?q=' + encodeURIComponent(q)).then(function (r) {
          out.replaceChildren.apply(out, r.items.map(render));
          if (!r.items.length) {
            out.append(CIA.ui(document.createElement('p'), 'empty-state', 'shared'));
            out.lastChild.className = 'meta';
            out.lastChild.textContent = 'No matching scripts.';
          }
          var more = CIA.moreButton(r.next, render);
          if (more) { out.append(more); }
          out.hidden = false;
        }, fail);
      }, 200);
    });

    /* The name and date save by themselves two seconds after the last change; Done (or
       Enter) saves what is pending and shows the show under its new name. */
    function saver(rf) {
      if (!rf.ciaSave) {
        var show = rf.closest('.show');
        rf.ciaSave = CIA.autosave(function () {
          var name = rf.elements.name.value.trim();
          if (!name) { return Promise.reject(new Error('Give the show a name first.')); }
          return CIA.api('PATCH', '/api/shows/' + show.dataset.show, { name: name, show_day: rf.elements.day.value || null });
        }, 2000, rf.querySelector('[data-save-status]'));
      }
      return rf.ciaSave;
    }
    function doneRename(rf) {
      if (!rf.ciaSave) { rf.hidden = true; return; }
      if (!rf.elements.name.value.trim()) { fail(new Error('Give the show a name first.')); return; }
      Promise.resolve(rf.ciaSave.flush()).then(reload);
    }
    root.addEventListener('input', function (e) {
      var rf = e.target.closest('[data-rename-form]');
      if (rf) { saver(rf)(); }
    });
    root.addEventListener('submit', function (e) {
      var rf = e.target.closest('[data-rename-form]');
      if (!rf) { return; }
      e.preventDefault();
      doneRename(rf);
    });

    /* A show's lines are changed on the page first and sent after. `confirmed` is the order
       the server has; if a request fails the page goes back to it and says why. Requests for
       one show go one after another, and once one fails the rest queued behind it are dropped. */
    function track(show) {
      if (!show.ciaTrack) {
        var lines = {};
        var ids = Array.prototype.map.call(show.querySelectorAll('.line'), function (l) {
          lines[l.dataset.script] = l;
          return parseInt(l.dataset.script, 10);
        });
        show.ciaTrack = { confirmed: ids, lines: lines, chain: Promise.resolve(), epoch: 0 };
      }
      return show.ciaTrack;
    }
    function lineIds(show) {
      return Array.prototype.map.call(show.querySelectorAll('.line'), function (l) { return parseInt(l.dataset.script, 10); });
    }
    function renumber(show) {
      var lines = show.querySelectorAll('.line');
      Array.prototype.forEach.call(lines, function (l, i) { l.querySelector('.n').textContent = String(i + 1); });
      var pages = ShowsLogic.sumPages(Array.prototype.map.call(lines, function (l) { return l.querySelector('.len').textContent; }));
      var tot = show.querySelector('.tot');
      var label = ShowsLogic.totalLabels(pages);
      tot.querySelector('.len').textContent = label.len;
      tot.children[1].textContent = label.title;
    }
    function restore(show) {
      var t = show.ciaTrack;
      var tot = show.querySelector('.tot');
      Array.prototype.forEach.call(show.querySelectorAll('.line'), function (l) { l.remove(); });
      t.confirmed.forEach(function (id) { tot.parentNode.insertBefore(t.lines[id], tot); });
      renumber(show);
    }
    function queue(show, request, confirm) {
      var t = track(show);
      var epoch = t.epoch;
      t.chain = t.chain.then(function () {
        if (t.epoch !== epoch) { return; }
        return request().then(function () { t.confirmed = confirm(t.confirmed); }, function (e) {
          t.epoch += 1;
          restore(show);
          fail(e);
        });
      });
    }
    function reorder(show) {
      var ids = lineIds(show);
      queue(show, function () {
        return CIA.api('POST', '/api/shows/' + show.dataset.show + '/reorder', { script_ids: ids });
      }, function () { return ids; });
    }
    function removeLine(show, line) {
      track(show);
      var id = parseInt(line.dataset.script, 10);
      var next = line.nextElementSibling && line.nextElementSibling.classList.contains('line') ? line.nextElementSibling : line.previousElementSibling;
      line.remove();
      renumber(show);
      var focus = next && next.classList.contains('line') ? next.querySelector('[data-remove]') : show.querySelector('[data-add-select], [data-add-search]');
      if (focus) { focus.focus(); }
      queue(show, function () {
        return CIA.api('DELETE', '/api/shows/' + show.dataset.show + '/scripts/' + id);
      }, function (c) { return ShowsLogic.without(c, id); });
    }

    root.addEventListener('dragstart', function (e) {
      var line = e.target.closest && e.target.closest('.line');
      if (!line) { return; }
      dragging = line;
      line.classList.add('drag');
      CIA.state(line, 'dragging', true);
      e.dataTransfer.effectAllowed = 'move';
      e.dataTransfer.setData('text/plain', line.dataset.script);
    });
    root.addEventListener('dragover', function (e) {
      var line = e.target.closest('.line');
      if (!dragging || !line || line.parentNode !== dragging.parentNode) { return; }
      e.preventDefault();
      Array.prototype.forEach.call(line.parentNode.querySelectorAll('.over'), function (l) { l.classList.remove('over'); CIA.state(l, 'over', false); });
      if (line !== dragging) { line.classList.add('over'); CIA.state(line, 'over', true); }
    });
    root.addEventListener('drop', function (e) {
      var line = e.target.closest('.line');
      if (!dragging || !line || line.parentNode !== dragging.parentNode) { return; }
      e.preventDefault();
      if (line === dragging) { return; }
      var dropped = line.closest('.show');
      track(dropped);
      var after = dragging.compareDocumentPosition(line) & Node.DOCUMENT_POSITION_FOLLOWING;
      line.parentNode.insertBefore(dragging, after ? line.nextElementSibling : line);
      renumber(dropped);
      reorder(dropped);
    });
    root.addEventListener('dragend', function () {
      if (dragging) { dragging.classList.remove('drag'); CIA.state(dragging, 'dragging', false); }
      Array.prototype.forEach.call(root.querySelectorAll('.over'), function (l) { l.classList.remove('over'); CIA.state(l, 'over', false); });
      dragging = null;
    });
  }

  /* ------------------------------------------------------------ tech view */
  var tech = document.getElementById('tech');
  if (tech) {
    var pages = Array.prototype.slice.call(tech.querySelectorAll('.page'));
    var total = parseInt(document.getElementById('tech-sketches').dataset.total, 10);
    var cur = 0;
    var prev = document.getElementById('tech-prev');
    var next = document.getElementById('tech-next');
    var pos = document.getElementById('tech-pos');
    var cues = document.getElementById('tech-cues');
    var head = document.getElementById('tech-sketch');

    var showPage = function (i) {
      cur = Math.max(0, Math.min(pages.length - 1, i));
      pages.forEach(function (p, j) { p.hidden = j !== cur; });
      var p = pages[cur];
      head.textContent = 'Sketch ' + p.dataset.sketch + ' of ' + total + ': ' + p.dataset.title;
      pos.textContent = 'Page ' + p.dataset.page + ' of ' + p.dataset.pages;
      cues.textContent = p.dataset.cues ? 'Cues on this page: ' + p.dataset.cues : 'No cues on this page.';
      prev.disabled = cur === 0;
      next.disabled = cur === pages.length - 1;
    };
    /* on a phone the buttons sit in a bar fixed to the bottom: a new page starts at its top */
    var phone = window.matchMedia('(max-width: 700px), (pointer: coarse)');
    function turn(i) {
      showPage(i);
      if (phone.matches) { window.scrollTo(0, 0); }
    }
    prev.addEventListener('click', function () { turn(cur - 1); });
    next.addEventListener('click', function () { turn(cur + 1); });
    document.addEventListener('keydown', function (e) {
      if (e.altKey || e.ctrlKey || e.metaKey) { return; }
      if (e.key === 'ArrowLeft') { showPage(cur - 1); } else if (e.key === 'ArrowRight') { showPage(cur + 1); }
    });
    showPage(0);

    var loaded = {};
    pages.forEach(function (p) { loaded[p.dataset.script] = parseInt(p.dataset.version, 10); });
    var bar = document.getElementById('tech-stale');
    document.getElementById('tech-refresh').addEventListener('click', reload);
    function poll() {
      if (!ShowsLogic.shouldPoll(document.hidden)) { return; }
      CIA.api('GET', '/api/shows/' + tech.dataset.show + '/versions').then(function (v) {
        var changed = Object.keys(loaded).some(function (id) { return v[id] !== undefined && v[id] !== loaded[id]; });
        if (changed && bar.hidden) {
          var now = new Date();
          document.getElementById('tech-stale-msg').textContent =
            'This script was edited at ' + pad(now.getHours()) + ':' + pad(now.getMinutes()) + ', after you opened it.';
          bar.hidden = false;
        }
      }, function () { /* keep the page as it is */ });
    }
    window.setInterval(poll, 30000);
    /* a tab that was hidden checks once as soon as it is shown again */
    document.addEventListener('visibilitychange', poll);
  }
})();
