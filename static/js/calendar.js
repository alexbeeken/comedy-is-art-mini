/* Calendar: day detail under the grid, event and routine forms. */
(function () {
  'use strict';

  var today = (function () {
    var d = new Date();
    function p(n) { return (n < 10 ? '0' : '') + n; }
    return d.getFullYear() + '-' + p(d.getMonth() + 1) + '-' + p(d.getDate());
  })();

  function val(form, name) {
    var el = form.elements[name];
    return el ? el.value.trim() : '';
  }

  function eventBody(form) {
    var minutes = val(form, 'minutes');
    var isNew = form.dataset.id === '0';
    var body = {
      day: val(form, 'day'),
      kind: form.dataset.kind,
      title: val(form, 'title'),
      focus: val(form, 'focus'),
      notes: val(form, 'notes'),
      planned: form.elements.planned.checked,
      start_time: val(form, 'start_time') || null
    };
    if (minutes) { body.minutes = Number(minutes); } else if (!isNew) { body.minutes = null; }
    return body;
  }

  function routineBody(form) {
    return {
      weekday: Number(val(form, 'weekday')),
      start_time: val(form, 'start_time') || null,
      title: val(form, 'title'),
      focus: val(form, 'focus'),
      minutes: Number(val(form, 'minutes'))
    };
  }

  function showError(form, msg) {
    var e = form.querySelector('.err');
    if (e) { e.textContent = msg || ''; }
  }

  function saved(form) {
    // A saved event on a day other than the one shown should still land in the month.
    window.location.reload();
  }

  document.addEventListener('submit', function (ev) {
    var form = ev.target.closest('[data-event-form], [data-routine-form]');
    if (!form) { return; }
    ev.preventDefault();
    var isEvent = form.hasAttribute('data-event-form');
    var kind = isEvent ? 'events' : 'routine';
    var id = form.dataset.id;
    var body = isEvent ? eventBody(form) : routineBody(form);
    showError(form, '');
    var req = id === '0' ? CIA.api('POST', '/api/calendar/' + kind, body) : CIA.api('PATCH', '/api/calendar/' + kind + '/' + id, body);
    req.then(function () { saved(form); }).catch(function (err) { showError(form, err.message); });
  });

  document.addEventListener('click', function (ev) {
    var del = ev.target.closest('[data-delete]');
    if (del) {
      var form = del.closest('form');
      var kind = form.hasAttribute('data-event-form') ? 'events' : 'routine';
      CIA.confirmRow(del, 'Delete this item?', 'Delete', function () {
        CIA.api('DELETE', '/api/calendar/' + kind + '/' + form.dataset.id).then(function () { saved(form); })
          .catch(function (err) { showError(form, err.message); });
      });
      return;
    }

    // Click a cell: show its day under the grid without reloading.
    var cell = ev.target.closest('#cal .cell');
    if (!cell || ev.metaKey || ev.ctrlKey || ev.shiftKey) { return; }
    var day = cell.dataset.day;
    var box = document.getElementById('day-detail');
    ev.preventDefault();
    fetch(CIA.url('/calendar/day/' + day), { credentials: 'same-origin' }).then(function (res) {
      if (!res.ok) { throw new Error('Could not load that day.'); }
      return res.text();
    }).then(function (html) {
      box.innerHTML = html;
      document.querySelectorAll('#cal .cell.sel').forEach(function (c) { c.classList.remove('sel'); CIA.state(c, 'selected', false); });
      cell.classList.add('sel');
      CIA.state(cell, 'selected', true);
      var url = CIA.url('/calendar?month=' + box.dataset.month + '&day=' + day);
      window.history.replaceState(null, '', url);
      document.querySelectorAll('.logform form[data-id="0"] [name="day"]').forEach(function (i) { i.value = day; });
      syncPlanned();
      /* on a phone the list sits below the whole grid: bring it into view */
      if (window.matchMedia('(max-width: 700px)').matches) { box.scrollIntoView({ block: 'start' }); }
    }).catch(function () { window.location.href = cell.querySelector('a.num').href; });
  });

  // A future day defaults to planned (until the box is touched).
  function syncPlanned(form) {
    var forms = form ? [form] : document.querySelectorAll('form[data-event-form][data-id="0"]');
    forms.forEach(function (f) {
      if (f.dataset.touched) { return; }
      f.elements.planned.checked = val(f, 'day') > today;
    });
  }

  document.addEventListener('change', function (ev) {
    var form = ev.target.closest('form[data-event-form][data-id="0"]');
    if (!form) { return; }
    if (ev.target.name === 'planned') { form.dataset.touched = '1'; }
    if (ev.target.name === 'day') { syncPlanned(form); }
  });
})();
