/* Journal: autosave today's page, flip through pages from a cache of 25-day batches, and
   settle the scrolling writing area on a ruled line. The pure helpers (CIAJournal) are
   unit-tested in tests/js/journal.test.mjs; the page wiring below only runs in a browser. */
var CIAJournal = (function () {
  'use strict';

  var LINE = 28;        // px, one ruled line
  var MAX_LINES = 22;   // tallest writing area
  var MIN_LINES = 3;
  var EDGE = 5;         // fetch the next batch this many pages from a cached edge
  var SIDE = 12;
  var INK = 'That page is now in ink.';
  var MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
  var WEEKDAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];

  function pad(n) { return (n < 10 ? '0' : '') + n; }

  /* '2026-12-15' -> a Date at local noon (no DST edge cases), or null. */
  function toDate(day) {
    var m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day);
    if (!m) { return null; }
    var d = new Date(+m[1], +m[2] - 1, +m[3], 12);
    return d.getMonth() === +m[2] - 1 ? d : null;
  }
  function toDay(d) { return d.getFullYear() + '-' + pad(d.getMonth() + 1) + '-' + pad(d.getDate()); }
  function addDays(day, n) {
    var d = toDate(day);
    d.setDate(d.getDate() + n);
    return toDay(d);
  }
  function daysBetween(a, b) { return Math.round((toDate(b) - toDate(a)) / 86400000); }
  function longDate(day) {
    var d = toDate(day);
    return WEEKDAYS[d.getDay()] + ', ' + MONTHS[d.getMonth()] + ' ' + d.getDate();
  }
  function shortDate(day) { return day.slice(5, 7) + '/' + day.slice(8, 10) + '/' + day.slice(2, 4); }

  /* The "Go to" box: MM/DD/YY (month and day of one or two digits). Same rules and words as
     the server, which parses it too when there is no JS. today: 'YYYY-MM-DD'. */
  function parseJump(text, today) {
    var m = /^(\d{1,2})\/(\d{1,2})\/(\d{2})$/.exec(String(text).trim());
    if (!m) { return { error: 'Write it as MM/DD/YY.' }; }
    var y = 2000 + +m[3], mo = +m[1], d = +m[2];
    var date = new Date(y, mo - 1, d, 12);
    if (mo < 1 || mo > 12 || date.getMonth() !== mo - 1 || date.getDate() !== d) { return { error: "That date doesn't exist." }; }
    var day = toDay(date);
    if (day > today) { return { error: "That day hasn't happened yet." }; }
    return { day: day };
  }

  /* The last line a scroll may rest on: a whole number of lines. */
  function maxRest(scrollHeight, clientHeight) {
    return Math.max(0, Math.floor((scrollHeight - clientHeight) / LINE) * LINE);
  }
  /* Where to settle: the next line in the direction of travel (dir > 0 down: ceil; else
     floor; never the nearest), clamped to the last line. */
  function snapTarget(now, dir, max) {
    var t = dir > 0 ? Math.ceil(now / LINE - 0.02) * LINE : Math.floor(now / LINE + 0.02) * LINE;
    return Math.max(0, Math.min(max, t));
  }
  function atRest(now, target) { return Math.abs(target - now) < 0.5; }

  /* Height of the writing area: as many whole lines as fit, at most 22. */
  function areaHeight(available) {
    var n = Math.floor(available / LINE);
    return Math.max(MIN_LINES, Math.min(MAX_LINES, n)) * LINE;
  }

  /* Which batch to fetch in the background: the day is within EDGE pages of the first or
     last cached day. The last cached day is never past today. */
  function edgeNeeds(day, min, max, today) {
    var need = [];
    if (daysBetween(min, day) < EDGE) { need.push('earlier'); }
    if (max < today && daysBetween(day, max) < EDGE) { need.push('later'); }
    return need;
  }
  /* The day to ask `around=` for to extend the cache past an edge. */
  function batchAround(dir, min, max, today) {
    if (dir === 'earlier') { return addDays(min, -SIDE); }
    var a = addDays(max, SIDE);
    return a > today ? today : a;
  }

  return {
    LINE: LINE, MAX_LINES: MAX_LINES, EDGE: EDGE, INK: INK,
    toDate: toDate, toDay: toDay, addDays: addDays, daysBetween: daysBetween,
    longDate: longDate, shortDate: shortDate, parseJump: parseJump,
    maxRest: maxRest, snapTarget: snapTarget, atRest: atRest, areaHeight: areaHeight,
    edgeNeeds: edgeNeeds, batchAround: batchAround
  };
})();
if (typeof module === 'object' && module.exports) { module.exports = CIAJournal; }

(function () {
  'use strict';
  if (typeof document === 'undefined') { return; }
  var J = CIAJournal;
  var root = document.getElementById('jr');
  if (!root || !window.CIA) { return; }

  var $ = function (id) { return document.getElementById(id); };
  var ta = $('jr-text'), past = $('jr-past'), stamp = $('jr-stamp'), badge = $('jr-badge');
  var longEl = $('jr-long'), shortEl = $('jr-short'), foot = $('jr-foot');
  var earlier = $('jr-earlier'), todayLink = $('jr-today-link'), later = $('jr-later');
  var form = $('jr-jump-form'), jump = $('jr-jump'), jumpErr = $('jr-jump-error'), from = $('jr-from');

  var s = {
    today: root.dataset.today,   // the server's today when the page loaded
    day: root.dataset.day,       // the page showing
    cache: {},                   // day -> body
    min: null, max: null,        // the cached range
    fetching: { earlier: false, later: false },
    typed: false,                // today's page was edited here
    stale: false,                // midnight passed under an open page
    saved: ''                    // "9:41 am" of the last save of today
  };
  var m = /^Saved (.+?)\. /.exec(foot.textContent);
  if (m) { s.saved = m[1]; }

  function isToday(day) { return !s.stale && day === s.today; }

  /* ------------------------------------------------------------ the cache */

  function merge(days) {
    days.forEach(function (d) {
      if (d.day === s.today && s.typed) { return; }   // what was typed is the truth for today
      s.cache[d.day] = d.body;
    });
    if (!days.length) { return; }
    var first = days[0].day, last = days[days.length - 1].day;
    s.min = s.min === null || first < s.min ? first : s.min;
    s.max = s.max === null || last > s.max ? last : s.max;
  }
  function fetchAround(day) {
    return CIA.api('GET', '/api/journal?around=' + day).then(function (r) { merge(r.days); });
  }
  function loaded(day) { return s.min !== null && day >= s.min && day <= s.max; }

  function prefetch() {
    if (s.min === null) { return; }
    J.edgeNeeds(s.day, s.min, s.max, s.today).forEach(function (dir) {
      if (s.fetching[dir]) { return; }
      s.fetching[dir] = true;
      fetchAround(J.batchAround(dir, s.min, s.max, s.today))
        .catch(function () {})
        .then(function () { s.fetching[dir] = false; });
    });
  }

  /* ------------------------------------------------------------ showing a page */

  function setLink(a, href, on) {
    if (on) {
      a.setAttribute('href', href);
      a.removeAttribute('aria-disabled');
      a.removeAttribute('data-state');
    } else {
      a.removeAttribute('href');
      a.setAttribute('aria-disabled', 'true');
      a.setAttribute('data-state', 'disabled');
    }
  }

  function renderFoot() {
    if (!isToday(s.day)) {
      foot.textContent = (s.stale && s.day === s.today)
        ? 'Midnight passed. This page is now in ink.'
        : 'Old pages can be read, not changed.';
      return;
    }
    foot.textContent = (s.saved ? 'Saved ' + s.saved + '. ' : '') + 'This page locks at midnight; after that it\'s in ink.';
  }

  function render() {
    var day = s.day, tod = isToday(day), body = s.cache[day] || '';
    longEl.textContent = J.longDate(day);
    shortEl.textContent = J.shortDate(day);
    badge.hidden = !tod;
    stamp.hidden = tod || !body.trim();
    stamp.textContent = 'INKED · ' + J.shortDate(day);
    ta.hidden = !tod;
    past.hidden = tod;
    if (tod) {
      if (ta.value !== body) { ta.value = body; }
    } else {
      var blank = !body.trim();
      past.textContent = blank ? 'Blank page. Nothing got written down on ' + J.shortDate(day) + '.' : body;
      past.setAttribute('data-state', blank ? 'inked blank' : 'inked');
    }
    setLink(earlier, CIA.url('/journal/' + J.addDays(day, -1)), true);
    setLink(todayLink, CIA.url('/journal'), s.stale || day !== s.today);
    setLink(later, CIA.url('/journal/' + J.addDays(day, 1)), s.stale || day < s.today);
    from.value = day;
    jumpErr.textContent = '';
    renderFoot();
    resetScroll();
    sizeArea();
  }

  function show(day, push) {
    s.day = day;
    render();
    if (push) { history.pushState({ day: day }, '', CIA.url('/journal/' + day)); }
    prefetch();
  }

  function go(day) {
    if (day > s.today) { return; }
    if (loaded(day) && s.cache[day] !== undefined) { show(day, true); return; }
    fetchAround(day).then(function () { show(day, true); })
      .catch(function () { window.location.href = CIA.url('/journal/' + day); });
  }

  /* ------------------------------------------------------------ saving today's page */

  var note = CIA.ui(document.createElement('span'), 'layout', 'shared');   // autosave's own status text, unused
  function put() {
    var text = ta.value;
    return CIA.api('PUT', '/api/journal/' + s.today, { body: text }).then(function (r) {
      s.cache[s.today] = text;
      s.saved = r.saved;
      if (isToday(s.day)) { renderFoot(); }
    }, function (err) {
      if (err.message === J.INK) { lock(text); return; }
      if (isToday(s.day)) { foot.textContent = 'Not saved, retrying…'; }
      throw err;
    });
  }
  var save = CIA.autosave(put, 1000, note);

  /* Midnight passed: the page is in ink. What was typed in the last second or so can be lost. */
  function lock(text) {
    save.cancel();
    s.stale = true;
    s.cache[s.today] = text;
    if (s.day === s.today) { render(); }
  }

  ta.addEventListener('input', function () {
    if (s.stale) { return; }
    s.typed = true;
    s.cache[s.today] = ta.value;
    save();
  });
  function flush() { if (!s.stale) { save.flush(); } }
  document.addEventListener('visibilitychange', function () { if (document.hidden) { flush(); } });
  window.addEventListener('pagehide', flush);

  /* ------------------------------------------------------------ navigation */

  function plainClick(e) { return e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey; }
  function hook(a, target) {
    a.addEventListener('click', function (e) {
      if (!plainClick(e)) { return; }
      if (a.getAttribute('aria-disabled') === 'true') { e.preventDefault(); return; }
      if (s.stale) { return; }   // the day moved on: a real page load knows the new today
      e.preventDefault();
      go(target());
    });
  }
  hook(earlier, function () { return J.addDays(s.day, -1); });
  hook(later, function () { return J.addDays(s.day, 1); });
  hook(todayLink, function () { return s.today; });

  form.addEventListener('submit', function (e) {
    if (s.stale) { return; }
    e.preventDefault();
    var r = J.parseJump(jump.value, s.today);
    if (r.error) { jumpErr.textContent = r.error; return; }
    jump.value = '';
    go(r.day);
  });
  jump.addEventListener('input', function () { jumpErr.textContent = ''; });

  window.addEventListener('popstate', function () {
    var at = /(\d{4}-\d{2}-\d{2})\/?$/.exec(location.pathname);
    var day = at ? at[1] : s.today;
    if (day > s.today) { return; }
    if (loaded(day)) { show(day, false); return; }
    fetchAround(day).then(function () { show(day, false); })
      .catch(function () { window.location.reload(); });
  });

  /* ------------------------------------------------------------ the writing area */

  function area() { return ta.hidden ? past : ta; }

  function sizeArea() {
    var top = area().getBoundingClientRect().top;
    var avail = window.innerHeight - top - 56 - 72;   // the footer and the page's bottom edge
    var h = J.areaHeight(avail) + 'px';
    ta.style.height = h;
    past.style.height = h;
  }
  window.addEventListener('resize', sizeArea);

  // Settle on a line 120ms after the last scroll, in the direction of travel, never while a
  // mouse button or finger is down on the area.
  var held = false, snapping = false, snapTimer = null, dir = 1, lastTop = 0, snapEl = null;

  function resetScroll() {
    clearTimeout(snapTimer);
    snapping = false;
    lastTop = 0;
    ta.scrollTop = 0;
    past.scrollTop = 0;
  }
  function arm() {
    clearTimeout(snapTimer);
    if (held) { return; }
    snapTimer = setTimeout(settle, 120);
  }
  function settle() {
    var el = snapEl || area();
    if (held || el.hidden) { return; }
    var now = el.scrollTop;
    var target = J.snapTarget(now, dir, J.maxRest(el.scrollHeight, el.clientHeight));
    if (J.atRest(now, target)) { return; }
    snapping = true;
    var still = window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    el.scrollTo({ top: target, behavior: still ? 'auto' : 'smooth' });
    setTimeout(function () { snapping = false; lastTop = el.scrollTop; }, 280);
  }
  function onScroll(e) {
    var el = e.currentTarget;
    snapEl = el;
    if (snapping) { return; }   // the glide's own scroll events
    var top = el.scrollTop;
    dir = top >= lastTop ? 1 : -1;
    lastTop = top;
    arm();
  }
  function hold(e) {
    if (e.type === 'pointerdown' && e.pointerType === 'touch') { return; }
    held = true;
    snapEl = e.currentTarget;
    clearTimeout(snapTimer);
  }
  function release(e) {
    if (!held) { return; }
    if (e.type === 'pointermove' && (e.pointerType === 'touch' || e.buttons !== 0)) { return; }
    if ((e.type === 'pointerup' || e.type === 'pointercancel') && e.pointerType === 'touch') { return; }
    held = false;
    arm();
  }
  [ta, past].forEach(function (el) {
    el.addEventListener('scroll', onScroll);
    el.addEventListener('pointerdown', hold);
    el.addEventListener('touchstart', hold, { passive: true });
  });
  ['mouseup', 'pointerup', 'pointercancel', 'pointermove', 'touchend', 'touchcancel', 'blur'].forEach(function (t) {
    window.addEventListener(t, release);
  });

  /* ------------------------------------------------------------ start */

  if (s.day === s.today) { s.cache[s.today] = ta.value; }
  else { s.cache[s.day] = past.getAttribute('data-state') === 'inked blank' ? '' : past.textContent; }
  history.replaceState({ day: s.day }, '');
  sizeArea();
  fetchAround(s.day).then(prefetch).catch(function () {});
})();
