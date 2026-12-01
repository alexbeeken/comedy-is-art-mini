/* Sign-in and setup pages: the copy button on the one-time long code. */
(function () {
  'use strict';

  function status(btn, text) {
    var el = btn.parentNode.querySelector('[data-copy-status]');
    if (el) { el.textContent = text; }
  }

  function selectText(el) {
    var range = document.createRange();
    range.selectNodeContents(el);
    var sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(range);
  }

  document.addEventListener('click', function (e) {
    var btn = e.target.closest('[data-copy]');
    if (!btn) { return; }
    var src = document.getElementById(btn.getAttribute('data-copy'));
    if (!src) { return; }
    var text = src.textContent.trim();
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(function () {
        status(btn, 'Copied.');
      }, function () {
        selectText(src);
        status(btn, 'Selected. Press Ctrl+C or Cmd+C to copy.');
      });
    } else {
      selectText(src);
      status(btn, 'Selected. Press Ctrl+C or Cmd+C to copy.');
    }
  });
})();
