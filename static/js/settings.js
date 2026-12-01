/* Settings: removing a passkey. Adding one is handled by auth.js. */
(function () {
  'use strict';

  document.addEventListener('click', async function (e) {
    var btn = e.target.closest('[data-passkey-remove]');
    if (!btn) { return; }
    var id = btn.getAttribute('data-passkey-remove');
    var label = btn.getAttribute('data-label') || 'this passkey';
    var status = document.querySelector('[data-passkey-list-status]');
    if (!btn.dataset.armed) {
      var was = btn.textContent;
      btn.dataset.armed = '1';
      btn.textContent = 'Remove? Press again';
      if (status) { status.textContent = 'Press Remove again to delete the passkey “' + label + '”. It will no longer sign you in.'; }
      var reset = function () { delete btn.dataset.armed; btn.textContent = was; btn.removeEventListener('blur', reset); };
      btn.addEventListener('blur', reset);
      setTimeout(reset, 6000);
      return;
    }
    btn.disabled = true;
    try {
      await CIA.api('DELETE', '/api/auth/passkeys/' + encodeURIComponent(id));
      var row = btn.closest('[data-passkey-row]');
      if (row) { row.remove(); }
      if (status) { status.textContent = 'Passkey “' + label + '” removed.'; }
    } catch (err) {
      if (status) { status.textContent = err.message || 'Could not remove the passkey.'; }
      btn.disabled = false;
    }
  });
})();
