/* Sign-in and setup pages: a copy button for a one-time code. */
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

/* Passkeys (WebAuthn): "Sign in with a passkey" on /signin, and "Add a passkey" on
 * the welcome page and in Settings. The server does every check; this only moves
 * bytes between it and the browser as base64url. */
(function () {
  'use strict';

  function supported() {
    return !!(window.PublicKeyCredential && navigator.credentials && window.isSecureContext);
  }

  function toBuf(s) {
    var b64 = s.replace(/-/g, '+').replace(/_/g, '/');
    while (b64.length % 4) { b64 += '='; }
    var bin = atob(b64);
    var out = new Uint8Array(bin.length);
    for (var i = 0; i < bin.length; i++) { out[i] = bin.charCodeAt(i); }
    return out.buffer;
  }

  function toB64u(buf) {
    var bytes = new Uint8Array(buf);
    var bin = '';
    for (var i = 0; i < bytes.length; i++) { bin += String.fromCharCode(bytes[i]); }
    return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  }

  function say(root, text) {
    var el = root.querySelector('[data-passkey-status]');
    if (el) { el.textContent = text; }
  }

  function browserError(e, fallback) {
    if (e && e.name === 'NotAllowedError') { return 'The passkey request was cancelled or timed out.'; }
    if (e && e.name === 'InvalidStateError') { return 'This device already has a passkey for this site.'; }
    if (e && e.name === 'SecurityError') { return 'Passkeys need this site’s own address over HTTPS.'; }
    return (e && e.message) || fallback;
  }

  async function signIn(root, btn) {
    btn.disabled = true;
    say(root, 'Waiting for your passkey…');
    try {
      var opts = (await CIA.api('POST', '/api/auth/passkeys/signin/start')).publicKey;
      opts.challenge = toBuf(opts.challenge);
      // Empty everywhere but in the Android app once the phone has its passkey: the
      // server then names that one, so the phone offers it straight away.
      opts.allowCredentials = (opts.allowCredentials || []).map(function (c) {
        return { type: c.type, id: toBuf(c.id) };
      });
      var cred = await navigator.credentials.get({ publicKey: opts });
      var r = cred.response;
      var res = await CIA.api('POST', '/api/auth/passkeys/signin/finish', {
        id: toB64u(cred.rawId),
        clientDataJSON: toB64u(r.clientDataJSON),
        authenticatorData: toB64u(r.authenticatorData),
        signature: toB64u(r.signature),
        userHandle: r.userHandle ? toB64u(r.userHandle) : null
      });
      say(root, 'Signed in.');
      window.location.assign(res && res.redirect ? CIA.url(res.redirect) : CIA.url('/'));
    } catch (e) {
      say(root, browserError(e, 'That passkey did not work.'));
      btn.disabled = false;
    }
  }

  async function register(form) {
    var input = form.querySelector('[name="label"]');
    var label = input.value.trim();
    if (!label) { say(form, 'Give the passkey a name.'); input.focus(); return; }
    var btn = form.querySelector('[type="submit"]');
    // The Android app's one passkey (there is at most one; a new one replaces it).
    var phone = form.hasAttribute('data-phone');
    btn.disabled = true;
    say(form, 'Follow your device’s prompt…');
    try {
      var opts = (await CIA.api('POST', '/api/auth/passkeys/register/start' + (phone ? '?phone=1' : ''))).publicKey;
      opts.challenge = toBuf(opts.challenge);
      opts.user.id = toBuf(opts.user.id);
      opts.excludeCredentials = (opts.excludeCredentials || []).map(function (c) {
        return { type: c.type, id: toBuf(c.id) };
      });
      var cred = await navigator.credentials.create({ publicKey: opts });
      await CIA.api('POST', '/api/auth/passkeys/register/finish', {
        label: label,
        phone: phone,
        id: toB64u(cred.rawId),
        clientDataJSON: toB64u(cred.response.clientDataJSON),
        attestationObject: toB64u(cred.response.attestationObject)
      });
      if (form.getAttribute('data-after') === 'reload') {
        window.location.reload();
        return;
      }
      say(form, 'Passkey added. Next time, sign in with it.');
      input.disabled = true;
    } catch (e) {
      say(form, browserError(e, 'That passkey could not be added.'));
      btn.disabled = false;
    }
  }

  function init() {
    var ok = supported();
    document.querySelectorAll('[data-passkey-signin]').forEach(function (root) {
      if (!ok) { return; }
      root.hidden = false;
      var btn = root.querySelector('[data-passkey-signin-btn]');
      btn.addEventListener('click', function () { signIn(root, btn); });
    });
    document.querySelectorAll('form[data-passkey-register]').forEach(function (form) {
      if (!ok) { return; }
      form.hidden = false;
      form.addEventListener('submit', function (e) {
        e.preventDefault();
        register(form);
      });
    });
    if (!ok) {
      document.querySelectorAll('[data-passkey-unsupported]').forEach(function (el) { el.hidden = false; });
    }
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
