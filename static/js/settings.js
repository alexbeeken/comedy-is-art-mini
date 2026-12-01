/* Settings: removing a passkey. Adding one is handled by auth.js. */
(function () {
  'use strict';

  document.addEventListener('click', async function (e) {
    var btn = e.target.closest('[data-passkey-remove]');
    if (!btn) { return; }
    var id = btn.getAttribute('data-passkey-remove');
    var label = btn.getAttribute('data-label') || 'this passkey';
    if (!window.confirm('Remove the passkey “' + label + '”? It will no longer sign you in.')) { return; }
    var status = document.querySelector('[data-passkey-list-status]');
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
