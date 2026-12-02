/* Owner nav (templates/base.html): remembers which mode folders are open, and on phones
 * turns the list into a drawer opened by the Menu button in the top bar.
 * Without JS the folder holding the current page is still open (server-rendered) and the
 * drawer opens and closes through #nav-list:target. */
(function () {
  'use strict';
  var nav = document.getElementById('nav');
  if (!nav) { return; }
  var list = document.getElementById('nav-list');
  var menu = document.getElementById('nav-menu');
  var closeBtn = document.getElementById('nav-close');
  var scrim = nav.querySelector('.navscrim');
  var main = document.getElementById('main');
  var phone = window.matchMedia('(max-width: 700px)');
  var NAV_COOKIE = 'cia_nav';

  /* ------------------------------------------------------------ folders */

  /* Read after the click has toggled the folder. The server renders these open next time. */
  function saveFolders() {
    var open = [];
    nav.querySelectorAll('details.folder').forEach(function (d) {
      if (d.open) { open.push(d.dataset.folder); }
    });
    /* same Path as the server's cookies: the base path when hosted under one */
    document.cookie = NAV_COOKIE + '=' + (open.join('.') || 'none') + '; Path=' + CIA.url('/') + '; Max-Age=157680000; SameSite=Lax';
  }
  nav.querySelectorAll('details.folder > summary').forEach(function (s) {
    s.addEventListener('click', function () { setTimeout(saveFolders, 0); });
  });

  /* ------------------------------------------------------------ phone drawer */

  var behind = [main, nav.querySelector('.navbar'), document.querySelector('.skip')];

  function isOpen() { return nav.classList.contains('open'); }

  function openDrawer() {
    if (isOpen()) { return; }
    nav.classList.add('open');
    CIA.state(nav, 'open', true);
    document.documentElement.classList.add('nav-lock');
    menu.setAttribute('aria-expanded', 'true');
    behind.forEach(function (e) { if (e) { e.inert = true; } });
    var cur = list.querySelector('[aria-current="page"]');
    (cur && cur.offsetParent ? cur : closeBtn).focus();
  }

  function closeDrawer(refocus) {
    if (!isOpen()) { return; }
    nav.classList.remove('open');
    CIA.state(nav, 'open', false);
    document.documentElement.classList.remove('nav-lock');
    menu.setAttribute('aria-expanded', 'false');
    behind.forEach(function (e) { if (e) { e.inert = false; } });
    if (refocus) { menu.focus(); }
  }

  menu.addEventListener('click', function (e) {
    e.preventDefault();
    if (isOpen()) { closeDrawer(true); } else { openDrawer(); }
  });
  [closeBtn, scrim].forEach(function (b) {
    b.addEventListener('click', function (e) { e.preventDefault(); closeDrawer(true); });
  });
  document.addEventListener('keydown', function (e) {
    if (e.key !== 'Escape' || !isOpen()) { return; }
    /* Escape closes the timer panel first when it is open inside the drawer */
    var panel = document.getElementById('timer-panel');
    if (panel && !panel.hidden) { return; }
    closeDrawer(true);
  });
  /* back to desktop width: the drawer is just the side nav again */
  phone.addEventListener('change', function () { if (!phone.matches) { closeDrawer(false); } });
})();
