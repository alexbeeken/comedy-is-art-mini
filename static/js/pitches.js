(function () {
  'use strict';
  var root = document.getElementById('pitch-board');
  if (!root) { return; }
  var form = document.getElementById('pitch-add');
  var input = document.getElementById('pitch-text');
  var err = document.getElementById('pitch-error');
  var max = parseInt(input.dataset.max, 10) || 255;

  function fail(e) {
    err.textContent = e && e.message ? e.message : 'Something went wrong.';
    err.hidden = false;
  }
  function reload() { window.location.reload(); }

  CIA.counter(input, max);
  CIA.board(root, {
    onMove: function (id, col, before) {
      return CIA.api('POST', '/api/pitches/' + id + '/move', { col: col, before_id: before ? parseInt(before, 10) : null })
        .then(reload); // Ready stickies carry extra actions, so refresh after a move.
    }
  });

  form.addEventListener('submit', function (e) {
    e.preventDefault();
    var text = input.value.trim();
    if (!text) { fail(new Error('Write a pitch first.')); return; }
    CIA.api('POST', '/api/pitches', { text: text }).then(reload, fail);
  });

  root.addEventListener('click', function (e) {
    var t = e.target;
    if (!(t instanceof HTMLElement)) { return; }
    var sticky = t.closest('.sticky[data-id]');
    if (!sticky) { return; }
    var id = sticky.dataset.id;
    if (t.matches('[data-archive]')) {
      CIA.api('POST', '/api/pitches/' + id + '/archive').then(reload, fail);
    } else if (t.matches('[data-start]')) {
      CIA.api('POST', '/api/pitches/' + id + '/start-draft').then(reload, fail);
    } else if (t.matches('[data-edit]')) {
      var span = sticky.querySelector('.ptext');
      var field = CIA.ui(document.createElement('input'), 'field', 'shared');
      field.className = 'field pedit';
      field.maxLength = max;
      field.value = span.textContent;
      span.replaceWith(field);
      field.focus();
      var done = false;
      var save = function () {
        if (done) { return; }
        done = true;
        var v = field.value.trim();
        if (!v || v === span.textContent) { field.replaceWith(span); return; }
        CIA.api('PATCH', '/api/pitches/' + id, { text: v }).then(function (r) {
          span.textContent = r.text;
          field.replaceWith(span);
        }, function (er) { field.replaceWith(span); fail(er); });
      };
      field.addEventListener('keydown', function (ev) {
        if (ev.key === 'Enter') { ev.preventDefault(); save(); }
        if (ev.key === 'Escape') { done = true; field.replaceWith(span); }
      });
      field.addEventListener('blur', save);
    }
  });
})();
