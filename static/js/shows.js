(function () {
  'use strict';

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
        var line = e.target.closest('.line');
        CIA.api('DELETE', '/api/shows/' + id + '/scripts/' + line.dataset.script).then(reload, fail);
      } else if (e.target.closest('[data-add]')) {
        var sel = show.querySelector('[data-add-select]');
        if (!sel.value) { return; }
        CIA.api('POST', '/api/shows/' + id + '/scripts', { script_id: parseInt(sel.value, 10) }).then(reload, fail);
      } else if (e.target.closest('[data-rename]')) {
        var name = window.prompt('Show name', show.dataset.name);
        if (name === null) { return; }
        var day = window.prompt('Date (YYYY-MM-DD, or leave empty for none)', show.dataset.day);
        if (day === null) { return; }
        CIA.api('PATCH', '/api/shows/' + id, { name: name, show_day: day.trim() || null }).then(reload, fail);
      } else if (e.target.closest('[data-delete]')) {
        if (window.confirm('Delete "' + show.dataset.name + '"? The scripts stay.')) {
          CIA.api('DELETE', '/api/shows/' + id).then(reload, fail);
        }
      }
    });

    root.addEventListener('dragstart', function (e) {
      var line = e.target.closest && e.target.closest('.line');
      if (!line) { return; }
      dragging = line;
      line.classList.add('drag');
      e.dataTransfer.effectAllowed = 'move';
      e.dataTransfer.setData('text/plain', line.dataset.script);
    });
    root.addEventListener('dragover', function (e) {
      var line = e.target.closest('.line');
      if (!dragging || !line || line.parentNode !== dragging.parentNode) { return; }
      e.preventDefault();
      Array.prototype.forEach.call(line.parentNode.querySelectorAll('.over'), function (l) { l.classList.remove('over'); });
      if (line !== dragging) { line.classList.add('over'); }
    });
    root.addEventListener('drop', function (e) {
      var line = e.target.closest('.line');
      if (!dragging || !line || line.parentNode !== dragging.parentNode) { return; }
      e.preventDefault();
      if (line !== dragging) { line.parentNode.insertBefore(dragging, line); }
      var show = line.closest('.show');
      var ids = Array.prototype.map.call(show.querySelectorAll('.line'), function (l) { return parseInt(l.dataset.script, 10); });
      CIA.api('POST', '/api/shows/' + show.dataset.show + '/reorder', { script_ids: ids }).then(reload, fail);
    });
    root.addEventListener('dragend', function () {
      if (dragging) { dragging.classList.remove('drag'); }
      Array.prototype.forEach.call(root.querySelectorAll('.over'), function (l) { l.classList.remove('over'); });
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
    prev.addEventListener('click', function () { showPage(cur - 1); });
    next.addEventListener('click', function () { showPage(cur + 1); });
    document.addEventListener('keydown', function (e) {
      if (e.altKey || e.ctrlKey || e.metaKey) { return; }
      if (e.key === 'ArrowLeft') { showPage(cur - 1); } else if (e.key === 'ArrowRight') { showPage(cur + 1); }
    });
    showPage(0);

    var loaded = {};
    pages.forEach(function (p) { loaded[p.dataset.script] = parseInt(p.dataset.version, 10); });
    var bar = document.getElementById('tech-stale');
    document.getElementById('tech-refresh').addEventListener('click', reload);
    window.setInterval(function () {
      CIA.api('GET', '/api/shows/' + tech.dataset.show + '/versions').then(function (v) {
        var changed = Object.keys(loaded).some(function (id) { return v[id] !== undefined && v[id] !== loaded[id]; });
        if (changed && bar.hidden) {
          var now = new Date();
          document.getElementById('tech-stale-msg').textContent =
            'This script was edited at ' + pad(now.getHours()) + ':' + pad(now.getMinutes()) + ', after you opened it.';
          bar.hidden = false;
        }
      }, function () { /* keep the page as it is */ });
    }, 30000);
  }
})();
