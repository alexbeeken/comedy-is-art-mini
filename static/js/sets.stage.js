/* Stage view. Self-contained: no network requests after load. */
(function () {
  'use strict';

  /* Theme tags (docs/THEMING.md); this page has no core.js. */
  function ui(e, name, kind) { e.setAttribute('data-ui', name); e.setAttribute('data-ui-kind', kind); return e; }
  function setState(e, s) { if (s) { e.setAttribute('data-state', s); } else { e.removeAttribute('data-state'); } }

  var dataEl = document.getElementById('stage-data');
  if (!dataEl) { return; }
  var data = JSON.parse(dataEl.textContent);
  var jokes = data.jokes;
  var n = jokes.length;
  var key = 'cia_stage_' + data.id;

  var clockEl = document.getElementById('clock');
  var countEl = document.getElementById('count');
  var hintEl = document.getElementById('hint');
  var listEl = document.getElementById('list');
  var doneEl = document.getElementById('done');
  var tookEl = document.getElementById('took');
  var logEl = document.getElementById('log');
  var bodyEl = document.getElementById('body');
  var barEl = document.getElementById('bar');
  var resetBtn = document.getElementById('reset');

  /* idx: the current joke. start/end: epoch ms, or null. */
  var st = { idx: 0, start: null, end: null };
  try {
    var saved = JSON.parse(localStorage.getItem(key) || 'null');
    if (saved && typeof saved.idx === 'number' && saved.idx >= 0 && saved.idx <= n) {
      st = { idx: saved.idx, start: saved.start || null, end: saved.end || null };
    }
  } catch (e) { /* storage unavailable */ }

  function save() {
    try { localStorage.setItem(key, JSON.stringify(st)); } catch (e) { /* ignore */ }
  }
  function fmt(secs) {
    secs = Math.max(0, Math.floor(secs));
    var s = secs % 60;
    return Math.floor(secs / 60) + ':' + (s < 10 ? '0' : '') + s;
  }
  function elapsed() {
    if (!st.start) { return 0; }
    return ((st.end || Date.now()) - st.start) / 1000;
  }
  function finished() { return st.idx >= n && n > 0; }

  var rows = jokes.map(function (text, i) {
    var li = ui(document.createElement('li'), 'stage-joke', 'unique');
    li.className = 'j up';
    li.setAttribute('data-state', 'upcoming');
    var num = ui(document.createElement('span'), 'stage-joke-number', 'unique');
    num.className = 'n';
    num.textContent = String(i + 1);
    var t = ui(document.createElement('span'), 'stage-joke-text', 'unique');
    t.className = 't';
    t.textContent = text;
    li.appendChild(num);
    li.appendChild(t);
    listEl.appendChild(li);
    return li;
  });

  function two(x) { return (x < 10 ? '0' : '') + x; }

  function logHref() {
    var d = new Date();
    var day = d.getFullYear() + '-' + two(d.getMonth() + 1) + '-' + two(d.getDate());
    var minutes = Math.max(1, Math.ceil(elapsed() / 60));
    return '/calendar?day=' + day + '&title=' + encodeURIComponent(data.name) +
      '&minutes=' + minutes + '&focus=standup';
  }

  function tickClock() {
    var s = elapsed();
    clockEl.textContent = fmt(s) + (data.slot ? ' of ' + fmt(data.slot) : '');
    clockEl.classList.remove('warn', 'over');
    var cs = '';
    if (data.slot && st.start) {
      if (s > data.slot) { clockEl.classList.add('over'); cs = 'over'; }
      else if (data.slot - s <= 60) { clockEl.classList.add('warn'); cs = 'warn'; }
    }
    setState(clockEl, cs);
  }

  function scrollToCurrent() {
    var cur = rows[st.idx];
    if (!cur || finished()) { return; }
    bodyEl.scrollTop = Math.max(0, cur.offsetTop - bodyEl.clientHeight / 3);
  }

  function render() {
    var done = finished();
    listEl.hidden = done || n === 0;
    doneEl.hidden = !done;
    hintEl.hidden = !(n === 0 || (!st.start && !done));
    hintEl.textContent = n === 0 ? 'This set has no jokes yet.' : 'Tap to start the clock.';
    rows.forEach(function (li, i) {
      var cls = i < st.idx ? (i >= st.idx - 2 ? 'past' : 'gone') : (i === st.idx ? 'now' : 'up');
      li.className = 'j ' + cls;
      setState(li, { past: 'past', gone: 'gone', now: 'current', up: 'upcoming' }[cls]);
      if (cls === 'now') { li.setAttribute('aria-current', 'true'); } else { li.removeAttribute('aria-current'); }
    });
    countEl.textContent = n ? Math.min(st.idx + 1, n) + ' of ' + n : '';
    if (done) {
      tookEl.textContent = 'Time on stage ' + fmt(elapsed());
      logEl.href = logHref();
    }
    tickClock();
    scrollToCurrent();
  }

  var wake = null;
  function wakeLock() {
    try {
      if (!navigator.wakeLock || wake || document.visibilityState !== 'visible') { return; }
      navigator.wakeLock.request('screen').then(function (l) {
        wake = l;
        l.addEventListener('release', function () { wake = null; });
      }, function () { /* ignore */ });
    } catch (e) { /* ignore */ }
  }
  document.addEventListener('visibilitychange', function () {
    if (document.visibilityState === 'visible' && st.start && !st.end) { wakeLock(); }
  });

  function advance() {
    if (n === 0 || finished()) { return; }
    if (!st.start) {
      st.start = Date.now();
      wakeLock();
    } else {
      st.idx += 1;
      if (st.idx >= n) { st.end = Date.now(); }
    }
    save();
    render();
  }

  function back() {
    if (finished()) {
      st.idx = n - 1;
      st.end = null;
    } else if (st.idx > 0) {
      st.idx -= 1;
    } else if (st.start) {
      st.start = null;
    } else {
      return;
    }
    save();
    render();
  }

  var armed = null;
  function disarm() {
    if (armed) { clearTimeout(armed); armed = null; }
    resetBtn.textContent = 'Reset';
    resetBtn.classList.remove('armed');
    setState(resetBtn, '');
  }
  resetBtn.addEventListener('click', function () {
    if (!armed) {
      resetBtn.textContent = 'Press again to reset';
      resetBtn.classList.add('armed');
      setState(resetBtn, 'armed');
      armed = setTimeout(disarm, 3000);
      return;
    }
    disarm();
    st = { idx: 0, start: null, end: null };
    try { localStorage.removeItem(key); } catch (e) { /* ignore */ }
    render();
  });
  document.getElementById('back').addEventListener('click', back);

  /* Taps anywhere advance, except on the bottom bar and the log link. */
  document.addEventListener('click', function (e) {
    if (e.target.closest('#bar') || e.target.closest('a')) { return; }
    advance();
  });
  document.addEventListener('keydown', function (e) {
    if (e.altKey || e.ctrlKey || e.metaKey) { return; }
    var inControl = e.target.closest && e.target.closest('#bar, a');
    if (e.key === 'ArrowLeft') { e.preventDefault(); back(); return; }
    if (e.key === 'ArrowRight') { e.preventDefault(); advance(); return; }
    if ((e.key === ' ' || e.key === 'Enter') && !inControl) { e.preventDefault(); advance(); }
  });
  window.addEventListener('resize', scrollToCurrent);

  setInterval(function () { if (st.start && !st.end) { tickClock(); } }, 250);
  render();
})();
