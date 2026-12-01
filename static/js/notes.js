/* Notes page: capture box, row actions, folder management. The page reloads after a change. */
(function () {
  'use strict';

  function msg(text) {
    var el = document.getElementById('msg');
    if (el) { el.textContent = text; }
  }

  async function run(fn, to) {
    try {
      await fn();
      if (to) { location.href = to; } else { location.reload(); }
    } catch (err) { msg(err.message); }
  }

  var capture = document.getElementById('capture-body');
  if (capture) {
    var saving = false;
    capture.addEventListener('keydown', function (e) {
      if (e.key !== 'Enter' || e.shiftKey || e.isComposing) { return; }
      e.preventDefault();
      var body = capture.value;
      if (!body.trim() || saving) { return; }
      saving = true;
      CIA.api('POST', '/api/notes', { body: body })
        .then(function () { capture.value = ''; location.reload(); })
        .catch(function (err) {
          saving = false;
          document.getElementById('capture-msg').textContent = err.message;
        });
    });
  }

  document.addEventListener('click', function (e) {
    var btn = e.target.closest('[data-act]');
    if (!btn) { return; }
    var row = btn.closest('.note');
    var form = row.querySelector('.nedit');
    var act = btn.dataset.act;
    if (act === 'cancel') { form.hidden = true; return; }
    if (act === 'delete') {
      CIA.confirmRow(btn, 'Delete this note?', 'Delete', function () {
        run(function () { return CIA.api('DELETE', '/api/notes/' + row.dataset.id); });
      });
      return;
    }
    form.hidden = false;
    var field = { edit: 'body', title: 'title', folder: 'folder_id', tags: 'tags' }[act];
    form.elements[field].focus();
  });

  document.addEventListener('submit', function (e) {
    var form = e.target.closest('.nedit');
    if (!form) { return; }
    e.preventDefault();
    var row = form.closest('.note');
    var f = form.elements;
    var tags = f.tags.value.split(',').map(function (t) { return t.trim(); }).filter(Boolean);
    run(function () {
      return CIA.api('PATCH', '/api/notes/' + row.dataset.id, {
        body: f.body.value,
        title: f.title.value,
        folder_id: f.folder_id.value ? Number(f.folder_id.value) : null,
        tags: tags
      });
    });
  });

  var newFolder = document.getElementById('new-folder');
  if (newFolder) {
    newFolder.addEventListener('click', function () {
      CIA.promptRow(newFolder, { label: 'Folder name', submit: 'Add', max: 255 }, function (name) {
        if (name.trim()) { run(function () { return CIA.api('POST', '/api/notes/folders', { name: name }); }); }
      });
    });
  }
  var rename = document.getElementById('rename-folder');
  if (rename) {
    rename.addEventListener('click', function () {
      CIA.promptRow(rename, { label: 'Folder name', value: rename.dataset.name, submit: 'Rename', max: 255 }, function (name) {
        if (name.trim()) { run(function () { return CIA.api('PATCH', '/api/notes/folders/' + rename.dataset.id, { name: name }); }); }
      });
    });
  }
  var del = document.getElementById('delete-folder');
  if (del) {
    del.addEventListener('click', function () {
      CIA.confirmRow(del, 'Delete this folder? Its notes are kept.', 'Delete folder', function () {
        run(function () { return CIA.api('DELETE', '/api/notes/folders/' + del.dataset.id); }, '/notes');
      });
    });
  }
})();
