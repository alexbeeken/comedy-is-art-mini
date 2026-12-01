(function () {
  'use strict';
  var root = document.getElementById('guests');
  if (!root) { return; }
  var form = document.getElementById('g-form');
  var err = document.getElementById('g-error');
  var hint = document.getElementById('g-hint');
  var showSel = document.getElementById('g-show');
  var kind = 'tech';
  var HINTS = {
    tech: 'Reads the finalized scripts of one show and uses tech view. Lasts 30 days.',
    cowriter: 'Reads and comments on the scripts you tick. Lasts 1 day.',
    cast: 'Reads the finalized scripts of one show and memorizes a part. Lasts 30 days.'
  };

  function fail(e) {
    err.textContent = e && e.message ? e.message : 'Something went wrong.';
    err.hidden = false;
  }
  function reload() { window.location.reload(); }

  function sync() {
    form.querySelectorAll('[data-kind]').forEach(function (b) {
      b.setAttribute('aria-pressed', b.dataset.kind === kind ? 'true' : 'false');
    });
    form.querySelectorAll('[data-kindbox]').forEach(function (box) {
      box.hidden = box.dataset.kindbox.split(' ').indexOf(kind) < 0;
    });
    form.querySelectorAll('.castmenu').forEach(function (m) {
      m.hidden = m.dataset.show !== showSel.value;
    });
    hint.textContent = HINTS[kind];
    err.hidden = true;
  }

  form.addEventListener('click', function (e) {
    var b = e.target instanceof HTMLElement ? e.target.closest('[data-kind]') : null;
    if (!b) { return; }
    kind = b.dataset.kind;
    sync();
  });
  showSel.addEventListener('change', sync);

  form.addEventListener('submit', function (e) {
    e.preventDefault();
    var body = { kind: kind };
    if (kind === 'cowriter') {
      body.script_ids = Array.prototype.map.call(
        form.querySelectorAll('#g-scripts input:checked'),
        function (i) { return parseInt(i.value, 10); }
      );
      if (!body.script_ids.length) { fail(new Error('Tick at least one script.')); return; }
    } else {
      if (!showSel.value) { fail(new Error('Choose a show.')); return; }
      body.show_id = parseInt(showSel.value, 10);
      if (kind === 'cast') {
        body.label = document.getElementById('g-label').value.trim();
        body.parts = [];
        form.querySelectorAll('.castmenu[data-show="' + showSel.value + '"] select[data-script]').forEach(function (s) {
          if (s.value) { body.parts.push({ script_id: parseInt(s.dataset.script, 10), part: s.value }); }
        });
      }
    }
    CIA.api('POST', '/api/guests', body).then(function (res) {
      document.getElementById('g-token').textContent = res.code;
      document.getElementById('g-once-meta').textContent = 'Expires ' + res.expires_at.slice(0, 10) + ' (UTC). Reload the page and this code is gone.';
      document.getElementById('g-once').hidden = false;
      form.reset();
      sync();
    }, fail);
  });

  document.getElementById('g-copy').addEventListener('click', function () {
    var text = document.getElementById('g-token').textContent;
    var meta = document.getElementById('g-once-meta');
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(
        function () { meta.textContent = 'Copied.'; },
        function () { meta.textContent = 'Could not copy. Select the code and copy it by hand.'; }
      );
    } else {
      meta.textContent = 'Could not copy. Select the code and copy it by hand.';
    }
  });

  var list = document.getElementById('g-codes');
  if (list) {
    list.addEventListener('click', function (e) {
      var t = e.target;
      if (!(t instanceof HTMLElement)) { return; }
      var row = t.closest('[data-id]');
      if (!row) { return; }
      if (t.matches('[data-revoke]')) {
        if (!t.dataset.armed) {
          var was = t.textContent;
          t.dataset.armed = '1';
          t.textContent = 'Revoke? Signs out anyone using it. Press again';
          var reset = function () { delete t.dataset.armed; t.textContent = was; t.removeEventListener('blur', reset); };
          t.addEventListener('blur', reset);
          setTimeout(reset, 6000);
          return;
        }
        CIA.api('POST', '/api/guests/' + row.dataset.id + '/revoke').then(reload, fail);
      } else if (t.matches('[data-remove]')) {
        CIA.api('DELETE', '/api/guests/' + row.dataset.id).then(reload, fail);
      }
    });
  }

  sync();
})();
